//! Actual encrypted temporary stores and native broker workers. Choosers and
//! existing-key callbacks are synthetic; no GUI, Keychain, provider or mount runs.
use super::*;
use codeswitch_storage::{BlobRef, BlobStore, NewEvent, OfflineBackupSource, Store};
use fs2::FileExt;
use serde_json::{json, Value};
use std::{
    fs as disk,
    fs::{File, OpenOptions},
    io::Write,
    os::unix::fs::{symlink, MetadataExt, PermissionsExt},
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
};

const KEY: [u8; 32] = [208; 32];
const PROJECT: &str = "00000000-0000-4000-8000-000000000208";
const PAYLOAD: &[u8] = b"original unindexed encrypted blob\n";

#[test]
fn cold_recovery_initializes_matching_broker_and_reentry_preserves_receipt() {
    let broker = Arc::new(OfflineBackupBroker::default());
    let startup = crate::application_profile::startup_for_launch::<()>(true, &broker).unwrap();
    let session = startup.status().unwrap().maintenance_id.unwrap();
    assert!(!session.is_nil());
    let empty = broker.status(session, None).unwrap();
    assert_eq!(empty, Session::new(session).view(None).unwrap());
    assert!(broker.status(Uuid::new_v4(), None).is_err());
    let request = Request {
        session_id: session,
        request_id: Uuid::new_v4(),
        operation: Operation::ChoosePackage {},
    };
    broker
        .start(&startup, request.clone(), |_, _| {
            Ok(Outcome::result(ResultView::Cancelled))
        })
        .unwrap();
    let receipt = finished(&broker, session, request.request_id);
    assert_eq!(
        broker.enter_maintenance(&startup).unwrap().maintenance_id,
        Some(session)
    );
    assert_eq!(broker.status(session, None).unwrap(), receipt);
}

#[test]
fn ordinary_launch_does_not_create_a_backup_session() {
    let broker = OfflineBackupBroker::default();
    let startup = crate::application_profile::startup_for_launch::<()>(false, &broker).unwrap();
    assert_eq!(
        startup.status().unwrap().phase,
        crate::startup::StartupPhase::Choice
    );
    assert!(broker.inner.lock().unwrap().is_none());
}

struct Fixture {
    _temporary: tempfile::TempDir,
    base: PathBuf,
    app: PathBuf,
    blob: BlobRef,
    saved: Value,
    startup: Arc<Startup<()>>,
    broker: Arc<OfflineBackupBroker>,
    session: Uuid,
}
fn private(path: &Path) {
    disk::create_dir(path).unwrap();
    disk::set_permissions(path, disk::Permissions::from_mode(0o700)).unwrap();
}
fn saved_state(root: &Path) -> Value {
    let store = Store::open(root.join("projects.db"), &KEY).unwrap();
    let original = store
        .load_command_evidence("saved", "original")
        .unwrap()
        .unwrap();
    json!({
        "projection":store.load_projection("saved").unwrap(),
        "original":{"projection":original.projection,"result":original.result,"events":original.events},
        "search":store.search(PROJECT,"retained",20).unwrap(),
        "outbox":store.pending_outbox(20).unwrap(),
    })
}
impl Fixture {
    fn new() -> Self {
        let temporary = tempfile::Builder::new()
            .permissions(disk::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let base = temporary.path().canonicalize().unwrap();
        let app = base.join("application");
        private(&app);
        let store = Store::open(app.join("projects.db"), &KEY).unwrap();
        store
            .commit(
                "saved",
                0,
                "original",
                &json!({"savedStatus":"unknown","released":false}),
                &[NewEvent::new(
                    PROJECT,
                    "checkpoint",
                    json!({"text":"retained original history"}),
                )],
            )
            .unwrap();
        let blob = BlobStore::open(app.join("blobs"), &KEY)
            .unwrap()
            .put(PAYLOAD)
            .unwrap();
        drop(store);
        let saved = saved_state(&app);
        assert!(!saved["search"].as_array().unwrap().is_empty());
        assert!(!saved["outbox"].as_array().unwrap().is_empty());
        let startup = Arc::new(Startup::new());
        let session = startup.enter_maintenance().unwrap().maintenance_id.unwrap();
        let broker = Arc::new(OfflineBackupBroker::default());
        broker.enter(session).unwrap();
        Self {
            _temporary: temporary,
            base,
            app,
            blob,
            saved,
            startup,
            broker,
            session,
        }
    }
    fn request(&self, operation: Operation) -> Request {
        Request {
            session_id: self.session,
            request_id: Uuid::new_v4(),
            operation,
        }
    }
    fn submit(&self, request: Request, chosen: Option<PathBuf>) -> Status {
        let original = request.clone();
        let app = self.app.clone();
        self.broker
            .start(&self.startup, request, move |work, stop| {
                execute_work(
                    &original,
                    work,
                    stop,
                    &app,
                    move |_| Ok(chosen),
                    || Ok(Zeroizing::new(KEY)),
                )
            })
            .unwrap()
    }
    fn run(&self, operation: Operation, chosen: Option<PathBuf>) -> Status {
        let request = self.request(operation);
        self.submit(request.clone(), chosen);
        finished(&self.broker, self.session, request.request_id)
    }
    fn choose(&self, kind: SelectionKind, path: PathBuf) -> (Uuid, Status) {
        let operation = match kind {
            SelectionKind::Destination => Operation::ChooseDestination {},
            SelectionKind::Package => Operation::ChoosePackage {},
            SelectionKind::Attempt => Operation::ChooseAttempt {},
        };
        let status = self.run(operation, Some(path));
        let ResultView::Selection { selection } = succeeded(&status) else {
            panic!("expected actual selection");
        };
        assert_eq!(selection.kind, kind);
        assert_eq!(selection.session_id, self.session);
        (selection.selection_id, status)
    }
    fn backup(&self, name: &str) -> (PathBuf, Status) {
        let container = self.base.join(name);
        let (destination_id, _) = self.choose(SelectionKind::Destination, container.clone());
        assert!(!container.exists());
        let status = self.run(Operation::Backup { destination_id }, None);
        let ResultView::Backup { summary, .. } = succeeded(&status) else {
            panic!("expected actual backup");
        };
        scope(summary);
        assert_eq!(summary.blob_count, 1);
        (container.join("backup"), status)
    }
    fn inspect(&self, package: &Path) -> (Uuid, Uuid, Status) {
        let (package_id, _) = self.choose(SelectionKind::Package, package.to_path_buf());
        let status = self.run(Operation::Inspect { package_id }, None);
        let ResultView::Inspection { inspection } = succeeded(&status) else {
            panic!("expected actual inspection");
        };
        assert_eq!(inspection.package_id, package_id);
        scope(&inspection.summary);
        (package_id, inspection.inspection_id, status)
    }
    fn assert_restored(&self, directory: &Path) {
        assert_eq!(
            disk::read(
                directory
                    .join("blobs")
                    .join(format!("{}.blob", self.blob.hash))
            )
            .unwrap(),
            disk::read(
                self.app
                    .join("blobs")
                    .join(format!("{}.blob", self.blob.hash))
            )
            .unwrap()
        );
        assert_eq!(
            BlobStore::open(directory.join("blobs"), &KEY)
                .unwrap()
                .get(&self.blob)
                .unwrap(),
            PAYLOAD
        );
        assert_eq!(saved_state(directory), self.saved);
    }
}
fn scope(summary: &BackupSummary) {
    assert!(!summary.managed_workspace_contents_included);
    assert!(!summary.key_recovery_included);
    assert!(!summary.execution_available);
    assert!(summary.database_bytes > 0);
    assert_eq!(summary.database_sha256.len(), 64);
}
fn finished(broker: &OfflineBackupBroker, session: Uuid, request: Uuid) -> Status {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let status = broker.status(session, Some(request)).unwrap();
        if !status.in_flight {
            assert_ne!(
                status.operation.as_ref().unwrap().state,
                OperationState::Running
            );
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "original native worker did not finish"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn succeeded(status: &Status) -> &ResultView {
    assert!(!status.in_flight);
    let operation = status.operation.as_ref().unwrap();
    assert_eq!(
        operation.state,
        OperationState::Succeeded,
        "{:?}",
        operation.error
    );
    assert_eq!(operation.error, None);
    operation.result.as_ref().unwrap()
}
fn failed(status: &Status) -> &str {
    assert!(!status.in_flight);
    failed_operation(status)
}
fn failed_operation(status: &Status) -> &str {
    let operation = status.operation.as_ref().unwrap();
    assert_eq!(operation.state, OperationState::Failed);
    assert_eq!(operation.result, None);
    operation.error.as_deref().unwrap()
}
fn anchor(container: &Path, request: Uuid) -> PathBuf {
    let prefix = format!(".codeswitch-backup-{request}-");
    let paths: Vec<_> = disk::read_dir(container)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with(&prefix)
        })
        .collect();
    assert_eq!(paths.len(), 1);
    paths[0].clone()
}
fn lock_file(app: &Path) -> File {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(app.join("application.lock"))
        .unwrap()
}

/// Captures actual running/cancel-requested/terminal statuses while a synthetic
/// key callback is blocked under the real flock. Dropping the start reply has no effect.
fn blocked_key_statuses(
    f: &Fixture,
    package_id: Uuid,
    historical: Uuid,
) -> Vec<(&'static str, Status)> {
    let request = f.request(Operation::Inspect { package_id });
    let original = request.clone();
    let app = f.app.clone();
    let lock_root = f.app.clone();
    let (entered, observed) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let calls = Arc::new(AtomicUsize::new(0));
    let called = Arc::clone(&calls);
    let reply = f
        .broker
        .start(&f.startup, request.clone(), move |work, stop| {
            execute_work(
                &original,
                work,
                stop,
                &app,
                |_| panic!("inspection has no chooser"),
                move || {
                    called.fetch_add(1, Ordering::SeqCst);
                    assert!(lock_file(&lock_root).try_lock_exclusive().is_err());
                    entered.send(()).unwrap();
                    wait.recv_timeout(Duration::from_secs(10)).unwrap();
                    Ok(Zeroizing::new(KEY))
                },
            )
        })
        .unwrap();
    drop(reply);
    observed.recv_timeout(Duration::from_secs(3)).unwrap();
    let running = f
        .broker
        .status(f.session, Some(request.request_id))
        .unwrap();
    assert!(running.in_flight);
    assert_eq!(
        running.operation.as_ref().unwrap().state,
        OperationState::Running
    );
    assert!(f.startup.status().unwrap().maintenance_busy);
    assert!(f.startup.leave_maintenance(f.session).is_err());
    assert!(f
        .startup
        .start(|| panic!("actual maintenance worker excludes normal startup"))
        .is_err());
    let rejected_request = f.request(Operation::ChoosePackage {});
    // A lost busy-rejection reply is recoverable, but does not release the
    // original worker or make the globally busy status appear terminal.
    drop(
        f.broker
            .start(&f.startup, rejected_request.clone(), |_, _| {
                panic!("no second worker")
            })
            .unwrap(),
    );
    let rejected = f
        .broker
        .status(f.session, Some(rejected_request.request_id))
        .unwrap();
    assert!(rejected.in_flight);
    assert!(failed_operation(&rejected).contains("running"));
    assert_eq!(
        rejected.operation.as_ref().unwrap().request,
        rejected_request
    );
    assert!(!rejected.operation.as_ref().unwrap().stop_requested);
    let recovered_rejection = f
        .broker
        .start(&f.startup, rejected_request.clone(), |_, _| {
            panic!("exact rejected request must not dispatch later")
        })
        .unwrap();
    assert_eq!(recovered_rejection.operation, rejected.operation);
    let default_status = f.broker.status(f.session, None).unwrap();
    assert!(default_status.in_flight);
    assert_eq!(default_status.operation, running.operation);
    let explicit_rejection = f
        .broker
        .status(f.session, Some(rejected_request.request_id))
        .unwrap();
    assert_eq!(explicit_rejection, rejected);
    assert!(f.startup.status().unwrap().maintenance_busy);
    assert!(lock_file(&f.app).try_lock_exclusive().is_err());
    let duplicate = f
        .broker
        .start(&f.startup, request.clone(), |_, _| {
            panic!("exact replay must not call key twice")
        })
        .unwrap();
    assert_eq!(duplicate.operation, running.operation);
    let history = f.broker.status(f.session, Some(historical)).unwrap();
    assert!(history.in_flight);
    assert_eq!(
        history.operation.as_ref().unwrap().state,
        OperationState::Succeeded
    );
    assert_eq!(
        history.operation.as_ref().unwrap().request.request_id,
        historical
    );
    let stopped = f
        .broker
        .stop(StopRequest {
            session_id: f.session,
            request_id: request.request_id,
        })
        .unwrap();
    assert!(stopped.in_flight);
    assert!(stopped.operation.as_ref().unwrap().stop_requested);
    assert_eq!(
        stopped.operation.as_ref().unwrap().state,
        OperationState::Running
    );
    let repeated = f
        .broker
        .stop(StopRequest {
            session_id: f.session,
            request_id: request.request_id,
        })
        .unwrap();
    assert_eq!(repeated, stopped);
    assert!(lock_file(&f.app).try_lock_exclusive().is_err());
    release.send(()).unwrap();
    let terminal = finished(&f.broker, f.session, request.request_id);
    assert!(failed(&terminal).contains("stopped"));
    assert!(terminal.operation.as_ref().unwrap().stop_requested);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(!f.startup.status().unwrap().maintenance_busy);
    let after_worker = f
        .broker
        .start(&f.startup, rejected_request, |_, _| {
            panic!("a rejected request stays rejected after the worker ends")
        })
        .unwrap();
    assert!(!after_worker.in_flight);
    assert_eq!(after_worker.operation, rejected.operation);
    let lock = lock_file(&f.app);
    lock.try_lock_exclusive().unwrap();
    drop(lock);
    vec![
        ("running", running),
        ("historicalWhileRunning", history),
        ("stopped", stopped),
        ("failed", terminal),
    ]
}

#[test]
fn encrypted_backup_inspect_restore_and_original_lookup_export_actual_wire() {
    let f = Fixture::new();
    let pristine = f.broker.status(f.session, None).unwrap();
    assert_eq!(pristine.revision, 0);
    assert_eq!(pristine.operation, None);
    let container = f.base.join("saved-backup");
    let (destination_id, selected) = f.choose(SelectionKind::Destination, container.clone());
    assert!(!container.exists());
    let backup = f.run(Operation::Backup { destination_id }, None);
    let ResultView::Backup { summary, .. } = succeeded(&backup) else {
        panic!("backup result");
    };
    scope(summary);
    assert_eq!(summary.blob_count, 1);
    let backup_request = backup.operation.as_ref().unwrap().request.request_id;
    assert_eq!(summary.request_id, backup_request);
    assert_eq!(disk::metadata(&container).unwrap().mode() & 0o777, 0o700);
    let package = container.join("backup");
    let (package_id, inspection_id, inspected) = f.inspect(&package);
    let ResultView::Inspection { inspection } = succeeded(&inspected) else {
        panic!("inspection result");
    };
    assert_eq!(&inspection.summary, summary);
    let restore_container = f.base.join("recovered");
    let (destination_id, _) = f.choose(SelectionKind::Destination, restore_container.clone());
    let restored = f.run(
        Operation::Restore {
            inspection_id,
            destination_id,
        },
        None,
    );
    let ResultView::Restored {
        request_id,
        backup: restored_summary,
        ..
    } = succeeded(&restored)
    else {
        panic!("restore result");
    };
    assert_eq!(
        *request_id,
        restored.operation.as_ref().unwrap().request.request_id
    );
    assert_eq!(restored_summary, summary);
    // Inspect exact initial restored bytes before opening them as a Store.
    let restore_attempt = f.run(
        Operation::LookupAttempt {
            original_request_id: *request_id,
        },
        None,
    );
    assert!(
        matches!(succeeded(&restore_attempt),ResultView::Attempt{request_id: id,restoration:true,published:true,backup:Some(b),..} if id==request_id && b==summary)
    );
    let attempt = f.run(
        Operation::LookupAttempt {
            original_request_id: backup_request,
        },
        None,
    );
    assert!(
        matches!(succeeded(&attempt),ResultView::Attempt{request_id,restoration:false,published:true,backup:Some(b),..} if *request_id==backup_request && b==summary)
    );
    f.assert_restored(&restore_container.join("restored-data"));
    assert_eq!(saved_state(&f.app), f.saved);
    assert_eq!(
        disk::read(package.join("blobs").join(format!("{}.blob", f.blob.hash))).unwrap(),
        disk::read(f.app.join("blobs").join(format!("{}.blob", f.blob.hash))).unwrap()
    );
    let mut cases = vec![
        ("pristine", pristine),
        ("selected", selected),
        ("backup", backup),
        ("inspected", inspected),
        ("restored", restored),
        ("attempt", attempt),
        ("restoreAttempt", restore_attempt),
    ];
    cases.extend(blocked_key_statuses(&f, package_id, backup_request));
    let cancelled = f.run(Operation::ChoosePackage {}, None);
    assert_eq!(succeeded(&cancelled), &ResultView::Cancelled);
    cases.push(("cancelled", cancelled));
    // A valid original request rejected before dispatch is still an exact
    // recoverable failed status. This destination token is not a package.
    let rejected = f.run(
        Operation::Inspect {
            package_id: destination_id,
        },
        None,
    );
    assert!(failed(&rejected).contains("Choose the required directory"));
    cases.push(("rejected", rejected));
    let envelope = json!({"schemaVersion":1,
        "sourceTest":"offline_backup::tests::encrypted_backup_inspect_restore_and_original_lookup_export_actual_wire",
        "provenance":{"kind":"synthetic-encrypted-offline-maintenance","productionQualified":false,"keychainAccessed":false,"guiInvoked":false},
        "cases":cases.into_iter().map(|(name,status)|json!({"name":name,"status":status})).collect::<Vec<_>>()});
    if let Some(path) = std::env::var_os("CODESWITCH_OFFLINE_WIRE_OUTPUT") {
        let mut output = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(path)
            .unwrap();
        serde_json::to_writer_pretty(&mut output, &envelope).unwrap();
        output.write_all(b"\n").unwrap();
        output.sync_all().unwrap();
    }
}

#[test]
fn missing_live_database_still_allows_inspection_and_restore_without_recreating_source() {
    let f = Fixture::new();
    let (package, _) = f.backup("saved");
    disk::remove_file(f.app.join("projects.db")).unwrap();
    let (_, inspection_id, _) = f.inspect(&package);
    assert!(!f.app.join("projects.db").exists());
    let container = f.base.join("missing-db-recovery");
    let (destination_id, _) = f.choose(SelectionKind::Destination, container.clone());
    let restored = f.run(
        Operation::Restore {
            inspection_id,
            destination_id,
        },
        None,
    );
    assert!(matches!(succeeded(&restored), ResultView::Restored { .. }));
    f.assert_restored(&container.join("restored-data"));
    assert!(!f.app.join("projects.db").exists());
}

#[test]
fn sealed_package_replacement_is_refused_before_creating_restore_container() {
    let f = Fixture::new();
    let (package, _) = f.backup("saved");
    let (_, inspection_id, _) = f.inspect(&package);
    let displaced = package.with_file_name("original-package");
    disk::rename(&package, &displaced).unwrap();
    // A genuine second package replaces the pathname, not fabricated metadata.
    let replacement = OfflineBackupSource::open_existing(&f.app, &KEY, BackupOptions::default())
        .unwrap()
        .write_package(Uuid::new_v4(), &package)
        .unwrap();
    assert!(replacement.database_bytes > 0);
    let container = f.base.join("must-not-create");
    let (destination_id, _) = f.choose(SelectionKind::Destination, container.clone());
    let status = f.run(
        Operation::Restore {
            inspection_id,
            destination_id,
        },
        None,
    );
    assert!(failed(&status).contains("changed"));
    assert!(!container.exists());
    assert!(displaced.join("manifest.enc").is_file());
}

#[test]
fn lost_backup_reply_recovers_exact_original_without_reusing_destination() {
    let f = Fixture::new();
    let container = f.base.join("original-request");
    let (destination_id, _) = f.choose(SelectionKind::Destination, container.clone());
    let request = f.request(Operation::Backup { destination_id });
    drop(f.submit(request.clone(), None));
    let original = finished(&f.broker, f.session, request.request_id);
    assert!(matches!(succeeded(&original), ResultView::Backup { .. }));
    let manifest = disk::read(container.join("backup/manifest.enc")).unwrap();
    let recovered = f
        .broker
        .start(&f.startup, request.clone(), |_, _| {
            panic!("never replay original work")
        })
        .unwrap();
    assert_eq!(recovered.operation, original.operation);
    let lookup = f.run(
        Operation::LookupAttempt {
            original_request_id: request.request_id,
        },
        None,
    );
    assert!(
        matches!(succeeded(&lookup),ResultView::Attempt{request_id,published:true,restoration:false,..} if *request_id==request.request_id)
    );
    let reused = f.run(Operation::Backup { destination_id }, None);
    assert!(failed(&reused).contains("earlier request"));
    assert_eq!(
        disk::read(container.join("backup/manifest.enc")).unwrap(),
        manifest
    );
}

#[test]
fn restart_chooses_original_hidden_attempt_and_authenticates_published_data_only() {
    let f = Fixture::new();
    let (package, backup) = f.backup("restart-backup");
    let request = backup.operation.as_ref().unwrap().request.request_id;
    let original_anchor = anchor(package.parent().unwrap(), request);
    f.startup.leave_maintenance(f.session).unwrap();
    f.broker.leave(f.session).unwrap();
    let new_session = f
        .startup
        .enter_maintenance()
        .unwrap()
        .maintenance_id
        .unwrap();
    let broker = Arc::new(OfflineBackupBroker::default());
    broker.enter(new_session).unwrap();
    let choose = Request {
        session_id: new_session,
        request_id: Uuid::new_v4(),
        operation: Operation::ChooseAttempt {},
    };
    let original = choose.clone();
    let app = f.app.clone();
    broker
        .start(&f.startup, choose.clone(), move |work, stop| {
            execute_work(
                &original,
                work,
                stop,
                &app,
                move |_| Ok(Some(original_anchor)),
                || panic!("chooser never requests key"),
            )
        })
        .unwrap();
    let chosen = finished(&broker, new_session, choose.request_id);
    let ResultView::Selection { selection } = succeeded(&chosen) else {
        panic!("attempt selection");
    };
    let inspect = Request {
        session_id: new_session,
        request_id: Uuid::new_v4(),
        operation: Operation::InspectAttempt {
            attempt_id: selection.selection_id,
        },
    };
    let original = inspect.clone();
    let app = f.app.clone();
    broker
        .start(&f.startup, inspect.clone(), move |work, stop| {
            execute_work(
                &original,
                work,
                stop,
                &app,
                |_| panic!("inspection has no chooser"),
                || Ok(Zeroizing::new(KEY)),
            )
        })
        .unwrap();
    let result = finished(&broker, new_session, inspect.request_id);
    let ResultView::Attempt {
        request_id,
        published,
        backup: Some(summary),
        restoration,
        ..
    } = succeeded(&result)
    else {
        panic!("original attempt");
    };
    assert_eq!(*request_id, request);
    assert!(*published);
    assert!(!*restoration);
    scope(summary);
    assert!(broker.status(f.session, None).is_err());
    let missing_original = broker
        .start(
            &f.startup,
            Request {
                session_id: new_session,
                request_id: Uuid::new_v4(),
                operation: Operation::LookupAttempt {
                    original_request_id: request,
                },
            },
            |_, _| panic!("old process request is not retained"),
        )
        .unwrap();
    assert!(failed(&missing_original).contains("original retained backup or restore"));
}

#[test]
fn chooser_cancel_preserves_selections_and_inspections_without_key_access() {
    let f = Fixture::new();
    let (package, _) = f.backup("cancel-backup");
    f.inspect(&package);
    let before = f.broker.status(f.session, None).unwrap();
    let request = f.request(Operation::ChooseDestination {});
    let original = request.clone();
    let app = f.app.clone();
    f.broker
        .start(&f.startup, request.clone(), move |work, stop| {
            execute_work(
                &original,
                work,
                stop,
                &app,
                |kind| {
                    assert_eq!(kind, SelectionKind::Destination);
                    Ok(None)
                },
                || panic!("cancelled chooser cannot access key"),
            )
        })
        .unwrap();
    let after = finished(&f.broker, f.session, request.request_id);
    assert_eq!(succeeded(&after), &ResultView::Cancelled);
    assert_eq!(after.selections, before.selections);
    assert_eq!(after.inspections, before.inspections);
}

#[test]
fn changed_requests_stale_sessions_and_wrong_selection_kinds_never_dispatch() {
    let f = Fixture::new();
    let (destination_id, selected) = f.choose(SelectionKind::Destination, f.base.join("selected"));
    let mut changed = selected.operation.as_ref().unwrap().request.clone();
    changed.operation = Operation::ChoosePackage {};
    assert!(f
        .broker
        .start(&f.startup, changed, |_, _| panic!("changed request"))
        .is_err());
    let mut stale = f.request(Operation::ChoosePackage {});
    stale.session_id = Uuid::new_v4();
    assert!(f
        .broker
        .start(&f.startup, stale, |_, _| panic!("stale session"))
        .is_err());
    assert!(f
        .broker
        .stop(StopRequest {
            session_id: Uuid::new_v4(),
            request_id: selected.operation.as_ref().unwrap().request.request_id
        })
        .is_err());
    assert_eq!(f.broker.status(f.session, None).unwrap(), selected);
    for operation in [
        Operation::Backup {
            destination_id: Uuid::nil(),
        },
        Operation::Inspect {
            package_id: Uuid::nil(),
        },
        Operation::Restore {
            inspection_id: Uuid::nil(),
            destination_id,
        },
        Operation::InspectAttempt {
            attempt_id: Uuid::nil(),
        },
        Operation::LookupAttempt {
            original_request_id: Uuid::nil(),
        },
    ] {
        assert!(f
            .broker
            .start(&f.startup, f.request(operation), |_, _| panic!(
                "nil operation identity"
            ))
            .is_err());
    }
    assert_eq!(f.broker.status(f.session, None).unwrap(), selected);
    for operation in [
        Operation::Inspect {
            package_id: destination_id,
        },
        Operation::Restore {
            inspection_id: Uuid::new_v4(),
            destination_id,
        },
    ] {
        let request = f.request(operation);
        let rejection = f
            .broker
            .start(&f.startup, request.clone(), |_, _| {
                panic!("wrong kind or uninspected package must not dispatch")
            })
            .unwrap();
        assert!(!failed(&rejection).is_empty());
        assert_eq!(rejection.operation.as_ref().unwrap().request, request);
        assert_eq!(
            f.broker
                .status(f.session, Some(request.request_id))
                .unwrap(),
            rejection
        );
        let replay = f
            .broker
            .start(&f.startup, request, |_, _| {
                panic!("rejected request cannot retry")
            })
            .unwrap();
        assert_eq!(replay.operation, rejection.operation);
        assert_eq!(rejection.selections, selected.selections);
    }
    assert_eq!(
        f.broker
            .status(
                f.session,
                Some(selected.operation.as_ref().unwrap().request.request_id)
            )
            .unwrap()
            .operation,
        selected.operation
    );
    assert!(!f.startup.status().unwrap().maintenance_busy);
    assert!(!f.base.join("selected").exists());
}

#[test]
fn selection_limit_rejection_is_retained_without_dispatch_and_exactly_recovers_lost_reply() {
    let f = Fixture::new();
    assert_eq!(MAX_SELECTIONS, 16);
    for index in 0..MAX_SELECTIONS {
        let container = f.base.join(format!("selection-{index}"));
        f.choose(SelectionKind::Destination, container.clone());
        assert!(!container.exists());
    }
    let before = f.broker.status(f.session, None).unwrap();
    assert_eq!(before.selections.len(), 16);
    let request = f.request(Operation::ChooseDestination {});
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&calls);
    // Simulate losing the rejection response; recover only through the retained
    // original record. No chooser/key callback or filesystem work is dispatched.
    drop(
        f.broker
            .start(&f.startup, request.clone(), move |_, _| {
                observed.fetch_add(1, Ordering::SeqCst);
                panic!("selection capacity must refuse before dispatch");
            })
            .unwrap(),
    );
    let rejected = f
        .broker
        .status(f.session, Some(request.request_id))
        .unwrap();
    assert!(failed(&rejected).contains("selection limit"));
    assert_eq!(rejected.operation.as_ref().unwrap().request, request);
    assert!(!rejected.operation.as_ref().unwrap().stop_requested);
    assert_eq!(rejected.selections, before.selections);
    assert!(rejected.revision > before.revision);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(!f.startup.status().unwrap().maintenance_busy);
    let replay = f
        .broker
        .start(&f.startup, request.clone(), |_, _| {
            panic!("original rejection cannot be retried")
        })
        .unwrap();
    assert_eq!(replay, rejected);
    let mut changed = request;
    changed.operation = Operation::ChoosePackage {};
    assert!(f
        .broker
        .start(&f.startup, changed, |_, _| panic!(
            "changed rejection identity"
        ))
        .is_err());
    assert_eq!(f.broker.status(f.session, None).unwrap(), rejected);
    for index in 0..MAX_SELECTIONS {
        assert!(!f.base.join(format!("selection-{index}")).exists());
    }
    assert_eq!(saved_state(&f.app), f.saved);
    // A known terminal rejection does not retain an actual worker or block cold exit.
    let _mode = f.broker.mode.lock().unwrap();
    assert_eq!(
        f.startup.leave_maintenance(f.session).unwrap().phase,
        crate::startup::StartupPhase::Choice
    );
    f.broker.leave(f.session).unwrap();
}

#[test]
fn blocked_chooser_stop_keeps_worker_owner_and_discards_late_selection() {
    let f = Fixture::new();
    let destination = f.base.join("late-choice");
    let request = f.request(Operation::ChooseDestination {});
    let original = request.clone();
    let app = f.app.clone();
    let (entered, observed) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    drop(
        f.broker
            .start(&f.startup, request.clone(), move |work, stop| {
                execute_work(
                    &original,
                    work,
                    stop,
                    &app,
                    move |_| {
                        entered.send(()).unwrap();
                        wait.recv_timeout(Duration::from_secs(10)).unwrap();
                        Ok(Some(destination))
                    },
                    || panic!("chooser cannot access key"),
                )
            })
            .unwrap(),
    );
    observed.recv_timeout(Duration::from_secs(3)).unwrap();
    let stopped = f
        .broker
        .stop(StopRequest {
            session_id: f.session,
            request_id: request.request_id,
        })
        .unwrap();
    assert!(stopped.in_flight);
    assert!(stopped.operation.as_ref().unwrap().stop_requested);
    assert!(f.startup.leave_maintenance(f.session).is_err());
    assert!(f
        .startup
        .start(|| panic!("pending native panel excludes startup"))
        .is_err());
    release.send(()).unwrap();
    let done = finished(&f.broker, f.session, request.request_id);
    assert!(failed(&done).contains("stopped"));
    assert!(done.selections.is_empty());
    assert!(!f.base.join("late-choice").exists());
    assert!(!f.startup.status().unwrap().maintenance_busy);
}

#[test]
fn callback_error_and_panic_release_real_lock_only_after_worker_teardown() {
    let f = Fixture::new();
    let (package, _) = f.backup("errors");
    let (package_id, _) = f.choose(SelectionKind::Package, package);
    for panic_after_lock in [false, true] {
        let request = f.request(Operation::Inspect { package_id });
        let original = request.clone();
        let app = f.app.clone();
        let lock_root = f.app.clone();
        let (entered, observed) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        f.broker
            .start(&f.startup, request.clone(), move |work, stop| {
                execute_work(
                    &original,
                    work,
                    stop,
                    &app,
                    |_| panic!("no chooser"),
                    move || {
                        assert!(lock_file(&lock_root).try_lock_exclusive().is_err());
                        entered.send(()).unwrap();
                        wait.recv_timeout(Duration::from_secs(10)).unwrap();
                        assert!(!panic_after_lock, "synthetic private callback detail");
                        Err(BackupError::Storage(codeswitch_storage::Error::KeyMissing))
                    },
                )
            })
            .unwrap();
        observed.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(
            f.broker
                .status(f.session, Some(request.request_id))
                .unwrap()
                .in_flight
        );
        assert!(lock_file(&f.app).try_lock_exclusive().is_err());
        release.send(()).unwrap();
        let done = finished(&f.broker, f.session, request.request_id);
        let error = failed(&done);
        assert!(!error.contains("private callback detail"));
        if panic_after_lock {
            assert!(error.contains("worker was interrupted"));
        } else {
            assert!(error.contains("could not be verified"));
        }
        assert!(!f.startup.status().unwrap().maintenance_busy);
        let lock = lock_file(&f.app);
        lock.try_lock_exclusive().unwrap();
        drop(lock);
    }
}

#[test]
fn another_real_application_lock_refuses_key_callback_and_destination_creation() {
    let f = Fixture::new();
    let container = f.base.join("busy");
    let (destination_id, _) = f.choose(SelectionKind::Destination, container.clone());
    let locked = lock_file(&f.app);
    locked.try_lock_exclusive().unwrap();
    let request = f.request(Operation::Backup { destination_id });
    let original = request.clone();
    let app = f.app.clone();
    f.broker
        .start(&f.startup, request.clone(), move |work, stop| {
            execute_work(
                &original,
                work,
                stop,
                &app,
                |_| panic!("no chooser"),
                || panic!("busy lock must prevent key callback"),
            )
        })
        .unwrap();
    let done = finished(&f.broker, f.session, request.request_id);
    assert!(failed(&done).contains("data lock"));
    assert!(!container.exists());
    assert!(!f.startup.status().unwrap().maintenance_busy);
    drop(locked);
}

#[test]
fn destination_selection_is_read_only_and_protects_existing_source_and_private_parents() {
    let f = Fixture::new();
    assert!(fs::NewDestination::select(PathBuf::from("relative/new")).is_err());
    assert!(fs::NewDestination::select(PathBuf::from("/")).is_err());
    assert!(fs::NewDestination::select(f.app.clone()).is_err());
    let protected = f.app.join("inside-application");
    let mut selected = fs::NewDestination::select(protected.clone()).unwrap();
    assert!(selected.prepare("backup", &[&f.app]).is_err());
    assert!(!protected.exists());
    let public = f.base.join("shared");
    private(&public);
    disk::set_permissions(&public, disk::Permissions::from_mode(0o777)).unwrap();
    assert!(fs::NewDestination::select(public.join("new")).is_err());
    assert_eq!(disk::metadata(&public).unwrap().mode() & 0o777, 0o777);
    let alias = f.base.join("alias");
    symlink(&f.app, &alias).unwrap();
    assert!(fs::NewDestination::select(alias.join("new")).is_err());
    let container = f.base.join("new-private-container");
    let mut selected = fs::NewDestination::select(container.clone()).unwrap();
    assert!(!container.exists());
    let target = selected.prepare("backup", &[&f.app]).unwrap();
    assert_eq!(target.path(), container.join("backup"));
    assert_eq!(disk::metadata(&container).unwrap().mode() & 0o777, 0o700);
    assert!(!target.path().exists());
    assert!(Arc::ptr_eq(&target, &selected.original().unwrap()));
    assert!(selected.prepare("restored-data", &[&f.app]).is_err());
    assert_eq!(saved_state(&f.app), f.saved);
}

#[test]
fn destination_parent_replacement_and_permission_drift_refuse_before_creation() {
    let f = Fixture::new();
    let parent = f.base.join("selected-parent");
    private(&parent);
    let mut selected = fs::NewDestination::select(parent.join("new")).unwrap();
    let old = f.base.join("original-parent");
    disk::rename(&parent, &old).unwrap();
    private(&parent);
    assert!(selected.prepare("backup", &[&f.app]).is_err());
    assert!(!parent.join("new").exists());
    assert!(!old.join("new").exists());
    let mut changed = fs::NewDestination::select(parent.join("mode-drift")).unwrap();
    disk::set_permissions(&parent, disk::Permissions::from_mode(0o777)).unwrap();
    assert!(changed.prepare("backup", &[&f.app]).is_err());
    assert!(!parent.join("mode-drift").exists());
    assert_eq!(disk::metadata(&parent).unwrap().mode() & 0o777, 0o777);
}

#[test]
fn normal_startup_and_fresh_maintenance_session_reject_old_native_work() {
    let f = Fixture::new();
    let old_request = f.request(Operation::ChoosePackage {});
    f.startup.leave_maintenance(f.session).unwrap();
    f.broker.leave(f.session).unwrap();
    let next = f
        .startup
        .enter_maintenance()
        .unwrap()
        .maintenance_id
        .unwrap();
    f.broker.enter(next).unwrap();
    assert_ne!(next, f.session);
    assert!(f
        .broker
        .start(&f.startup, old_request, |_, _| panic!(
            "old session cannot dispatch"
        ))
        .is_err());
    f.startup.leave_maintenance(next).unwrap();
    f.broker.leave(next).unwrap();
    let (entered, observed) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    f.startup
        .start(move || {
            entered.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            Ok(())
        })
        .unwrap();
    observed.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(f.startup.enter_maintenance().is_err());
    assert!(f
        .broker
        .start(
            &f.startup,
            Request {
                session_id: next,
                request_id: Uuid::new_v4(),
                operation: Operation::ChoosePackage {}
            },
            |_, _| panic!("normal startup excludes offline work")
        )
        .is_err());
    release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while f.startup.status().unwrap().phase == crate::startup::StartupPhase::Starting {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        f.startup.status().unwrap().phase,
        crate::startup::StartupPhase::Ready
    );
    assert!(f.startup.enter_maintenance().is_err());
}

#[test]
fn renderer_requests_cannot_supply_paths_keys_or_unknown_operation_fields() {
    let session = Uuid::new_v4();
    let request = Uuid::new_v4();
    for value in [
        json!({"sessionId":session,"requestId":request,"operation":{"kind":"choosePackage"},"path":"/private/source"}),
        json!({"sessionId":session,"requestId":request,"operation":{"kind":"chooseDestination","path":"/private/destination"}}),
        json!({"sessionId":session,"requestId":request,"operation":{"kind":"inspect","packageId":Uuid::new_v4(),"key":[1,2]}}),
        json!({"sessionId":session,"requestId":request,"operation":{"kind":"restore","inspectionId":Uuid::new_v4(),"destinationId":Uuid::new_v4(),"replace":true}}),
    ] {
        assert!(serde_json::from_value::<Request>(value).is_err());
    }
    assert_eq!(fs::display_name(Path::new("   ")), "Selected directory");
    assert_eq!(safe_error(" \n "), UNAVAILABLE);
    let text = format!("sk-{}\n{}", "x".repeat(48), "雪".repeat(1024));
    let display = fs::display_name(Path::new(&text));
    assert!(display.len() <= 256);
    assert!(!display.contains("sk-"));
    assert!(!display.chars().any(char::is_control));
    let error = safe_error(&text);
    assert!(error.len() <= 1024);
    assert!(!error.contains("sk-"));
    assert!(!error.chars().any(char::is_control));
}
