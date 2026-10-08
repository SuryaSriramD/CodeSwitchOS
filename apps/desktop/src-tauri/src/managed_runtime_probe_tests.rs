use super::*;
use std::{
    cell::Cell,
    fs,
    os::unix::fs::{symlink, PermissionsExt},
};

fn request() -> StartManagedRuntimeProbeRequest {
    StartManagedRuntimeProbeRequest {
        command_id: Uuid::new_v4(),
        probe_id: Uuid::new_v4(),
        job_id: Uuid::new_v4(),
        expected_job_revision: 9,
    }
}
fn broker() -> (
    Arc<ManagedRuntimeProbeBroker>,
    StartManagedRuntimeProbeRequest,
) {
    let broker = Arc::new(ManagedRuntimeProbeBroker::default());
    let request = request();
    broker.entries.lock().unwrap().insert(
        request.probe_id,
        Entry {
            view: ManagedRuntimeProbeView {
                request: request.clone(),
                control_revision: 1,
                phase: ManagedProbePhase::Queued,
                live: true,
                stop_requested: false,
                persistence_pending: false,
                history: None,
                issue: None,
                execution_available: false,
                retryable_before_intent: false,
            },
            stop: Arc::new(AtomicBool::new(false)),
            helper: None,
            stops: BTreeMap::new(),
            stop_pending: false,
            owner_pending: false,
        },
    );
    (broker, request)
}
#[test]
fn dropping_an_uninvoked_queued_task_preserves_uncertainty_and_pending_stop() {
    let (broker, request) = broker();
    broker
        .entries
        .lock()
        .unwrap()
        .get_mut(&request.probe_id)
        .unwrap()
        .stop_pending = true;
    let ticket = QueuedProbe {
        broker: broker.clone(),
        probe_id: request.probe_id,
        finished: false,
    };
    let callback = move || {
        let _ticket = ticket;
        panic!("must not execute discarded task")
    };
    drop(callback);
    let view = broker.view(request.probe_id).unwrap();
    assert_eq!(view.phase, ManagedProbePhase::Interrupted);
    assert!(!view.live && view.persistence_pending && !view.execution_available);
}
#[test]
fn shutdown_signals_both_native_preflight_and_turn_controls_without_joining() {
    let (broker, request) = broker();
    let helper = VolumeCancellation::default();
    let turn = {
        let mut entries = broker.entries.lock().unwrap();
        let entry = entries.get_mut(&request.probe_id).unwrap();
        entry.helper = Some(helper.clone());
        entry.stop.clone()
    };
    broker.shutdown();
    assert!(helper.is_cancelled());
    assert!(turn.load(Ordering::Acquire));
    assert!(broker.shutdown.load(Ordering::Acquire));
}
struct Scripted<'a> {
    polls: usize,
    stops: usize,
    dropped: &'a Cell<bool>,
    restart: Option<(&'a CoordinatorService, usize)>,
    broker: Arc<ManagedRuntimeProbeBroker>,
    id: Uuid,
}
impl Drop for Scripted<'_> {
    fn drop(&mut self) {
        self.dropped.set(true);
    }
}
impl RetainedProbe for Scripted<'_> {
    fn stop(&mut self) -> codeswitch_orchestrator::Result<()> {
        self.stops += 1;
        Ok(())
    }
    fn poll(&mut self) -> codeswitch_orchestrator::Result<()> {
        self.polls += 1;
        if let Some((service, at)) = self.restart {
            if self.polls == at {
                service.begin_execution_lifecycle()?;
            }
        }
        if self.polls <= 2 {
            if self.polls == 2 {
                let view = self.broker.view(self.id).unwrap();
                assert!(view.live && view.persistence_pending);
                assert_eq!(view.phase, ManagedProbePhase::PersistencePending);
            }
            Err(codeswitch_orchestrator::Error::Persistence(
                "synthetic unavailable acknowledgment".into(),
            ))
        } else {
            Ok(())
        }
    }
    fn has_pending_persistence(&self) -> bool {
        self.polls <= 2
    }
    fn terminal_observed(&self) -> bool {
        self.polls >= 3
    }
}
#[test]
fn transient_commit_failure_retains_same_owner_until_its_exact_completion() {
    let dir = tempfile::tempdir().unwrap();
    let service = CoordinatorService::new(
        codeswitch_storage::Store::open(dir.path().join("db"), &[44; 32]).unwrap(),
    );
    let session = service.begin_execution_lifecycle().unwrap();
    let (broker, request) = broker();
    let dropped = Cell::new(false);
    let mut owner = Scripted {
        polls: 0,
        stops: 0,
        dropped: &dropped,
        restart: None,
        broker: broker.clone(),
        id: request.probe_id,
    };
    let (phase, pending) = broker.drive(
        &service,
        &session,
        &mut owner,
        request.probe_id,
        request.job_id,
        &AtomicBool::new(false),
        &AtomicBool::new(false),
        true,
    );
    assert_eq!(owner.polls, 3);
    assert!(!dropped.get());
    assert_eq!(phase, ManagedProbePhase::Ended);
    assert!(!pending);
    assert!(broker.view(request.probe_id).unwrap().live);
    drop(owner);
    assert!(dropped.get());
    broker.update(request.probe_id, phase, false, pending, None);
    assert!(!broker.view(request.probe_id).unwrap().live);
}
#[test]
fn new_core_stops_retained_owner_without_reconstructing_or_claiming_its_result() {
    let dir = tempfile::tempdir().unwrap();
    let service = CoordinatorService::new(
        codeswitch_storage::Store::open(dir.path().join("db"), &[45; 32]).unwrap(),
    );
    let session = service.begin_execution_lifecycle().unwrap();
    let (broker, request) = broker();
    let dropped = Cell::new(false);
    let mut owner = Scripted {
        polls: 0,
        stops: 0,
        dropped: &dropped,
        restart: Some((&service, 1)),
        broker: broker.clone(),
        id: request.probe_id,
    };
    let (phase, pending) = broker.drive(
        &service,
        &session,
        &mut owner,
        request.probe_id,
        request.job_id,
        &AtomicBool::new(false),
        &AtomicBool::new(false),
        true,
    );
    assert_eq!(owner.polls, 1);
    assert_eq!(owner.stops, 1);
    assert_eq!(phase, ManagedProbePhase::Interrupted);
    assert!(pending);
    drop(owner);
    broker.update(request.probe_id, phase, false, pending, None);
    let view = broker.view(request.probe_id).unwrap();
    assert!(!view.live && view.persistence_pending && view.history.is_none());
}
#[test]
fn helper_resolution_has_one_bundle_path_and_rejects_missing_aliases_and_foreign_locations() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("Fixture.app/Contents/MacOS");
    fs::create_dir_all(&bin).unwrap();
    let executable = bin.join("CodeSwitchOS");
    fs::write(&executable, b"fixture").unwrap();
    let helper = bin.join("codeswitch-runner-sidecar");
    assert!(packaged_helper(&executable, false).is_err());
    fs::write(&helper, b"fixture helper").unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(packaged_helper(&executable, false).is_err());
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        packaged_helper(&executable, false).unwrap(),
        helper.canonicalize().unwrap()
    );
    fs::remove_file(&helper).unwrap();
    symlink(&executable, &helper).unwrap();
    assert!(packaged_helper(&executable, true).is_err());
    fs::remove_file(&helper).unwrap();
    fs::create_dir(&helper).unwrap();
    assert!(packaged_helper(&executable, true).is_err());
    let other = dir.path().join("unbundled");
    fs::create_dir(&other).unwrap();
    let executable = other.join("CodeSwitchOS");
    fs::write(&executable, b"fixture").unwrap();
    let helper = other.join("codeswitch-runner-sidecar");
    fs::write(&helper, b"fixture helper").unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(packaged_helper(&executable, false).is_err());
    assert!(packaged_helper(&executable, true).is_ok());
}
#[test]
fn control_schema_has_no_renderer_launch_or_actor_fields() {
    for field in ["path", "actor", "frames", "environment"] {
        let mut request = serde_json::json!({"jobId":Uuid::new_v4()});
        request[field] = serde_json::json!("forbidden");
        assert!(serde_json::from_value::<ManagedProbeReadRequest>(request).is_err());
    }
}

fn history(request: &StartManagedRuntimeProbeRequest) -> ManagedRuntimeProbeHistory {
    ManagedRuntimeProbeHistory {
        request: request.clone(),
        binding: codeswitch_orchestrator::qualification_desktop::WorkerQualificationBinding {
            job_id: request.job_id,
            job_revision: request.expected_job_revision,
            project_id: Uuid::new_v4(),
            team_id: Uuid::new_v4(),
            team_revision: 2,
            selection_revision: 3,
            workspace_id: Uuid::new_v4(),
            assignment_id: Uuid::new_v4(),
            assignment_generation: 1,
            approved_plan_revision: 1,
            approved_plan_hash: "a".repeat(64),
            provider: codeswitch_providers::ProviderKind::Codex,
        },
        authorization_revision: 1,
        originating_core: Uuid::new_v4(),
        originating_generation: 1,
        stop_requested: false,
        stop_command_id: None,
        record: Some(
            codeswitch_orchestrator::managed_runtime_probe::ManagedProbeObservation {
                revision: 1,
                probe_id: request.probe_id,
                phase: codeswitch_orchestrator::runtime_probe::RuntimeProbePhase::Intent,
                lifecycle_id: None,
                process_id: None,
                frame_count: 0,
                written_frames: 0,
                response_count: 0,
                stdout_bytes: 0,
                stderr_bytes: 0,
                facts: None,
                files_remeasured_equal: false,
                terminal: None,
                fault: None,
                execution_available: false,
            },
        ),
        execution_available: false,
        history_only: true,
    }
}
#[test]
fn delayed_history_cannot_erase_a_concurrent_original_stop_or_newer_observation() {
    let (broker, request) = broker();
    let old = history(&request);
    let mut stopped = old.clone();
    let stop_id = Uuid::new_v4();
    stopped.authorization_revision = 2;
    stopped.stop_requested = true;
    stopped.stop_command_id = Some(stop_id);
    stopped.record.as_mut().unwrap().revision = 3;
    stopped.record.as_mut().unwrap().phase =
        codeswitch_orchestrator::runtime_probe::RuntimeProbePhase::Stopping;
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let writer = {
        let broker = broker.clone();
        let barrier = barrier.clone();
        let id = request.probe_id;
        thread::spawn(move || {
            broker.update(id, ManagedProbePhase::Stopping, true, false, Some(stopped));
            barrier.wait();
        })
    };
    // This read occurred before Stop, but only reaches the cache after Stop's
    // receipt has been authenticated and published under the same cache lock.
    barrier.wait();
    let after_stop = broker.view(request.probe_id).unwrap();
    broker.update(
        request.probe_id,
        ManagedProbePhase::Running,
        true,
        false,
        Some(old.clone()),
    );
    writer.join().unwrap();
    let view = broker.view(request.probe_id).unwrap();
    assert!(view.control_revision > after_stop.control_revision);
    assert!(view.stop_requested);
    assert_eq!(view.phase, ManagedProbePhase::Stopping);
    let saved = view.history.unwrap();
    assert_eq!(saved.authorization_revision, 2);
    assert_eq!(saved.stop_command_id, Some(stop_id));
    assert_eq!(saved.record.unwrap().revision, 3);
    // get() reads storage before taking the cache lock. Its cloned view uses
    // this identical merge, so the delayed saved read also cannot downgrade it.
    let mut read_view = after_stop;
    merge_history(&mut read_view, old).unwrap();
    assert_eq!(
        read_view.history.as_ref().unwrap().stop_command_id,
        Some(stop_id)
    );
    assert_eq!(read_view.history.unwrap().record.unwrap().revision, 3);
}
#[test]
fn receipt_revisions_merge_independently_but_never_cross_original_identity() {
    let (broker, request) = broker();
    let old = history(&request);
    let mut view = broker.view(request.probe_id).unwrap();
    let mut stopped = old.clone();
    stopped.authorization_revision = 2;
    stopped.stop_requested = true;
    stopped.stop_command_id = Some(Uuid::new_v4());
    merge_history(&mut view, stopped.clone()).unwrap();
    let mut observed_later = old.clone();
    observed_later.record.as_mut().unwrap().revision = 4;
    merge_history(&mut view, observed_later.clone()).unwrap();
    assert_eq!(view.history.as_ref().unwrap().authorization_revision, 2);
    assert_eq!(
        view.history
            .as_ref()
            .unwrap()
            .record
            .as_ref()
            .unwrap()
            .revision,
        4
    );
    for changed in 0..3 {
        let mut foreign = observed_later.clone();
        match changed {
            0 => foreign.binding.assignment_id = Uuid::new_v4(),
            1 => foreign.originating_core = Uuid::new_v4(),
            _ => foreign.record.as_mut().unwrap().process_id = Some(72),
        }
        assert!(merge_history(&mut view, foreign).is_err());
    }
    assert_eq!(
        view.history.unwrap().stop_command_id,
        stopped.stop_command_id
    );
}

fn runtime_fixture() -> (tempfile::TempDir, Arc<Mutex<DesktopRuntime>>) {
    let directory = tempfile::tempdir().unwrap();
    let service = Arc::new(CoordinatorService::new(
        codeswitch_storage::Store::open(directory.path().join("db"), &[61; 32]).unwrap(),
    ));
    let session = Arc::new(service.begin_execution_lifecycle().unwrap());
    let runtime = DesktopRuntime {
        service,
        execution_session: session,
        blobs: Arc::new(
            codeswitch_storage::BlobStore::open(directory.path().join("blobs"), &[61; 32]).unwrap(),
        ),
        capture_busy: Arc::new(AtomicBool::new(false)),
        capture_state: Arc::new(Mutex::new(crate::project_capture::CaptureState::default())),
        recovery: crate::recovery::RecoveryJob::new(),
        _inbox_owner: None,
        application_directory: directory.path().to_owned(),
        workspace_root: directory.path().join("workspaces"),
        _application_ownership: None,
        _application_lock: fs::File::create(directory.path().join("lock"))
            .unwrap()
            .into(),
    };
    (directory, Arc::new(Mutex::new(runtime)))
}
#[test]
fn observed_preparing_failure_requires_fresh_absence_read_before_explicit_same_id_retry() {
    let (_directory, runtime) = runtime_fixture();
    let (broker, request) = broker();
    broker.update(
        request.probe_id,
        ManagedProbePhase::Preparing,
        true,
        false,
        None,
    );
    let preparing = broker
        .get(runtime.clone(), request.job_id)
        .unwrap()
        .unwrap();
    assert!(preparing.live && !preparing.retryable_before_intent);
    drop(QueuedProbe {
        broker: broker.clone(),
        probe_id: request.probe_id,
        finished: false,
    });
    // Cached state alone never authorizes the special retry presentation.
    assert!(
        !broker
            .view(request.probe_id)
            .unwrap()
            .retryable_before_intent
    );
    let failed = broker
        .get(runtime.clone(), request.job_id)
        .unwrap()
        .unwrap();
    assert!(!failed.live && failed.history.is_none() && failed.retryable_before_intent);
    assert_eq!(failed.request, request);
    // An explicit retry re-enters preparation and reruns current Ready guards;
    // this empty executor must fail that guard, rather than return cached success.
    assert!(broker
        .start(
            runtime.clone(),
            &WorkspaceExecutor::new(),
            request.clone(),
            PathBuf::from("/unused-helper")
        )
        .is_err());
    let retried = broker.view(request.probe_id).unwrap();
    assert!(retried.control_revision > failed.control_revision);
    assert!(!retried.live && retried.history.is_none());
    let (service, session) = inputs(&runtime).unwrap();
    assert!(service
        .managed_runtime_probe_absent(&session, &request)
        .unwrap());
    service.begin_execution_lifecycle().unwrap();
    assert!(broker.get(runtime, request.job_id).is_err());
}
#[test]
fn same_id_retry_reservation_has_one_winner_and_never_reopens_uncertain_lanes() {
    let (broker, request) = broker();
    broker.update(
        request.probe_id,
        ManagedProbePhase::Interrupted,
        false,
        false,
        None,
    );
    let revision = broker.view(request.probe_id).unwrap().control_revision;
    let barrier = Arc::new(std::sync::Barrier::new(3));
    let mut handles = vec![];
    for _ in 0..2 {
        let broker = broker.clone();
        let barrier = barrier.clone();
        let id = request.probe_id;
        handles.push(thread::spawn(move || {
            barrier.wait();
            let mut entries = broker.entries.lock().unwrap();
            reopen_before_intent(entries.get_mut(&id).unwrap(), Some(revision), true)
        }));
    }
    barrier.wait();
    assert_eq!(
        handles
            .into_iter()
            .map(|h| usize::from(h.join().unwrap()))
            .sum::<usize>(),
        1
    );
    assert!(broker.view(request.probe_id).unwrap().live);
}
#[test]
fn retry_rejects_history_stop_pending_commit_stale_revision_and_missing_absence_proof() {
    for case in 0..10 {
        let (broker, request) = broker();
        broker.update(
            request.probe_id,
            ManagedProbePhase::Interrupted,
            false,
            false,
            None,
        );
        let mut entries = broker.entries.lock().unwrap();
        let entry = entries.get_mut(&request.probe_id).unwrap();
        let mut revision = entry.view.control_revision;
        let mut absent = true;
        match case {
            0 => absent = false,
            1 => revision += 1,
            2 => entry.view.history = Some(history(&request)),
            3 => entry.stop_pending = true,
            4 => entry.owner_pending = true,
            5 => entry.stop.store(true, Ordering::Release),
            6 => entry.view.stop_requested = true,
            7 => entry.view.phase = ManagedProbePhase::Ended,
            8 => entry.helper = Some(VolumeCancellation::default()),
            _ => entry.view.persistence_pending = true,
        }
        assert!(
            !reopen_before_intent(entry, Some(revision), absent),
            "case {case}"
        );
        assert!(!entry.view.live);
    }
}
