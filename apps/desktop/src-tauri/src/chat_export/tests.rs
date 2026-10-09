use super::*;
use codeswitch_orchestrator::{Actor, Command, Operation};
use codeswitch_storage::Store;
use std::{sync::mpsc, sync::TryLockError, thread, time::Duration};

struct Fixture {
    _dir: tempfile::TempDir,
    context: Context,
    project: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let service = Arc::new(CoordinatorService::new(
            Store::open(dir.path().join("store.db"), &[81; 32]).unwrap(),
        ));
        let session = Arc::new(service.begin_execution_lifecycle().unwrap());
        let state = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Export ownership fixture".into(),
                    root_path: root.to_string_lossy().into(),
                },
            })
            .unwrap();
        let project = state.project.unwrap().id.parse().unwrap();
        let blobs = Arc::new(BlobStore::open(dir.path().join("blobs"), &[81; 32]).unwrap());
        let application_lock = Arc::new(
            crate::application_lock::ApplicationLockLease::LegacyFixture(
                std::fs::File::create(dir.path().join("legacy-fixture-lock")).unwrap(),
            ),
        );
        Self {
            _dir: dir,
            context: Context {
                service,
                session,
                blobs,
                _application_lock: application_lock,
            },
            project,
        }
    }
    fn preview(&self) -> Request {
        Request::Preview(ArchiveExportPreviewRequest {
            request_id: Uuid::new_v4(),
            expected_revision: 0,
            project_id: self.project,
            expected_lifecycle_generation: 0,
        })
    }
    fn save(&self) -> Request {
        let preview = self.preview().prepare(&self.context).unwrap();
        let work = preview.work.unwrap();
        run_preview(&self.context, &work).unwrap();
        let ready = read(&self.context, self.project, work.operation_id()).unwrap();
        let ArchiveExportPhase::Ready { seal } = ready.state else {
            panic!("The fixture preview did not finish");
        };
        Request::Save(ArchiveExportSaveRequest {
            request_id: Uuid::new_v4(),
            expected_revision: 0,
            project_id: self.project,
            expected_lifecycle_generation: 0,
            preview_operation_id: ready.operation_id,
            expected_preview_revision: ready.control_revision,
            preview_digest: seal.preview_digest,
        })
    }
}
#[derive(Clone)]
enum Request {
    Preview(ArchiveExportPreviewRequest),
    Save(ArchiveExportSaveRequest),
}
impl Request {
    fn id(&self) -> Uuid {
        match self {
            Self::Preview(request) => request.request_id,
            Self::Save(request) => request.request_id,
        }
    }
    fn prepare(&self, c: &Context) -> Result<ArchiveExportPrepared> {
        match self {
            Self::Preview(request) => c.service.prepare_chat_export_preview(&c.session, request),
            Self::Save(request) => c.service.prepare_chat_export_save(&c.session, request),
        }
        .map_err(failure)
    }
    fn phase(&self) -> ArchiveExportPhase {
        match self {
            Self::Preview(_) => ArchiveExportPhase::Preparing,
            Self::Save(_) => ArchiveExportPhase::ChoosingDestination,
        }
    }
}
fn read(c: &Context, project: Uuid, id: Uuid) -> Option<ArchiveExportOperation> {
    c.service
        .inspect_chat_export(
            &c.session,
            &ArchiveExportInspectRequest {
                project_id: project,
                operation_id: id,
            },
        )
        .unwrap()
}
fn recv<T>(receiver: &mpsc::Receiver<T>) -> T {
    receiver
        .recv_timeout(Duration::from_secs(30))
        .expect("The fixture interleaving did not advance")
}

#[test]
fn committed_intent_cannot_be_observed_before_its_worker_reservation() {
    for saving in [false, true] {
        let f = Fixture::new();
        let broker = ChatExportBroker::default();
        let request = if saving { f.save() } else { f.preview() };
        let id = request.id();
        let project = f.project;
        let (committed, committed_rx) = mpsc::channel();
        let (reserve, reserve_rx) = mpsc::channel();
        let creating = {
            let broker = broker.clone();
            let c = f.context.clone();
            let request = request.clone();
            thread::spawn(move || {
                broker
                    .prepare(&c, || {
                        let prepared = request.prepare(&c)?;
                        committed.send(()).unwrap();
                        recv(&reserve_rx);
                        Ok(prepared)
                    })
                    .unwrap()
            })
        };
        recv(&committed_rx);
        // The Store commit has happened, but all broker operations must remain
        // outside this gap until the once-issued worker has been reserved.
        assert_eq!(
            read(&f.context, project, id).unwrap().state,
            request.phase()
        );
        assert!(matches!(
            broker.active.try_lock(),
            Err(TryLockError::WouldBlock)
        ));
        let (started, started_rx) = mpsc::channel();
        let inspecting = {
            let broker = broker.clone();
            let c = f.context.clone();
            let started = started.clone();
            thread::spawn(move || {
                started.send(()).unwrap();
                broker
                    .inspect(|| Ok(read(&c, project, id)))
                    .unwrap()
                    .unwrap()
            })
        };
        let listing = {
            let broker = broker.clone();
            let c = f.context.clone();
            let started = started.clone();
            thread::spawn(move || {
                started.send(()).unwrap();
                broker
                    .list(|| {
                        c.service
                            .list_chat_exports(
                                &c.session,
                                &ArchiveExportListRequest {
                                    project_id: project,
                                    after_operation_id: None,
                                    through_operation_id: None,
                                    limit: 16,
                                },
                            )
                            .map_err(failure)
                    })
                    .unwrap()
            })
        };
        let retrying = {
            let broker = broker.clone();
            let c = f.context.clone();
            let request = request.clone();
            thread::spawn(move || {
                started.send(()).unwrap();
                broker.prepare(&c, || request.prepare(&c)).unwrap()
            })
        };
        for _ in 0..3 {
            recv(&started_rx);
        }
        reserve.send(()).unwrap();
        let original = creating.join().unwrap();
        assert!(original.worker.is_some());
        assert_eq!(inspecting.join().unwrap().state, request.phase());
        assert_eq!(
            listing
                .join()
                .unwrap()
                .operations
                .into_iter()
                .find(|op| op.operation_id == id)
                .unwrap()
                .state,
            request.phase()
        );
        let duplicate = retrying.join().unwrap();
        assert!(
            duplicate.worker.is_none(),
            "A retry must never issue another worker"
        );
        assert_eq!(duplicate.operation.state, request.phase());
        drop(original);
    }
}

#[test]
fn terminal_commit_cannot_reclassify_a_previous_active_snapshot_as_interrupted() {
    for saving in [false, true] {
        let f = Fixture::new();
        let broker = ChatExportBroker::default();
        let request = if saving { f.save() } else { f.preview() };
        let id = request.id();
        let project = f.project;
        let prepared = broker
            .prepare(&f.context, || request.prepare(&f.context))
            .unwrap();
        let (work, owner) = prepared.worker.unwrap();
        let (snapshot, snapshot_rx) = mpsc::channel();
        let (finished, finished_rx) = mpsc::channel();
        let inspecting = {
            let broker = broker.clone();
            let c = f.context.clone();
            thread::spawn(move || {
                broker.inspect(|| {
                let operation = read(&c, project, id);
                snapshot.send(()).unwrap();
                assert!(recv(&finished_rx), "Observation must retain the registry lock while the Store snapshot is pending");
                Ok(operation)
            }).unwrap().unwrap()
            })
        };
        recv(&snapshot_rx);
        let finishing = {
            let broker = broker.clone();
            let c = f.context.clone();
            thread::spawn(move || {
                let terminal = c
                    .service
                    .finish_chat_export_work(
                        &c.session,
                        &work,
                        ArchiveExportEnd::Failed("Fixture terminal outcome".into()),
                        false,
                        ArchiveExportWriteProgress::default(),
                    )
                    .unwrap();
                // The Store gate has been released. Cleanup must wait for the
                // older read to finish observing its still-active owner.
                finished
                    .send(matches!(
                        broker.active.try_lock(),
                        Err(TryLockError::WouldBlock)
                    ))
                    .unwrap();
                drop(owner);
                terminal
            })
        };
        assert_eq!(inspecting.join().unwrap().state, request.phase());
        let terminal = finishing.join().unwrap();
        assert!(matches!(terminal.state, ArchiveExportPhase::Failed { .. }));
        let fresh = broker
            .inspect(|| Ok(read(&f.context, project, id)))
            .unwrap()
            .unwrap();
        assert_eq!(fresh.state, terminal.state);
        assert_eq!(fresh.control_revision, terminal.control_revision);
        assert!(broker.active.lock().unwrap().is_empty());
    }
}

#[test]
fn capacity_failure_and_lost_worker_remain_durable_and_do_not_replay() {
    let f = Fixture::new();
    let broker = ChatExportBroker::default();
    let mut owners = vec![];
    for _ in 0..4 {
        let request = f.preview();
        owners.push(
            broker
                .prepare(&f.context, || request.prepare(&f.context))
                .unwrap(),
        );
    }
    let excess = f.preview();
    let rejected = broker
        .prepare(&f.context, || excess.prepare(&f.context))
        .unwrap();
    assert!(rejected.worker.is_none());
    assert!(matches!(
        rejected.operation.state,
        ArchiveExportPhase::Failed { .. }
    ));
    let retry = broker
        .prepare(&f.context, || excess.prepare(&f.context))
        .unwrap();
    assert!(retry.worker.is_none());
    assert_eq!(retry.operation.state, rejected.operation.state);
    let original_id = owners[0].operation.operation_id;
    drop(owners);
    let orphan = broker
        .inspect(|| Ok(read(&f.context, f.project, original_id)))
        .unwrap()
        .unwrap();
    assert!(matches!(
        orphan.state,
        ArchiveExportPhase::Interrupted { .. }
    ));
    assert!(!orphan.execution_available);
}
