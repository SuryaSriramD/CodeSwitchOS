use super::*;
use uuid::Uuid;
fn request() -> PrepareSupervisorRequest {
    serde_json::from_value(serde_json::json!({"commandId":"supervisor-original","selection":{"expectedProjectId":"00000000-0000-0000-0000-000000000001","expectedSelectionRevision":1,"expectedTeamId":"00000000-0000-0000-0000-000000000002"},"expectedTeamRevision":1,"purpose":{"type":"planning","expectedObjectiveRevision":1,"expectedDraftRevision":0}})).unwrap()
}
fn entry(request: PrepareSupervisorRequest, stop: Arc<AtomicBool>) -> Entry {
    Entry {
        view: SupervisorDispatchView {
            request_id: request.request_id().unwrap(),
            request,
            phase: RequestPhase::Queued,
            stop_requested: false,
            live: true,
            error: None,
        },
        stop,
    }
}
#[test]
fn queued_stop_sets_original_token_before_any_worker_can_be_scheduled() {
    let broker = SupervisorDispatch::default();
    let request = request();
    let stop = Arc::new(AtomicBool::new(false));
    broker.inner.lock().unwrap().requests.insert(
        request.command_id.clone(),
        entry(request.clone(), stop.clone()),
    );
    broker.stop(&request.command_id).unwrap();
    assert!(stop.load(Ordering::Acquire));
    broker.update(&request.command_id, RequestPhase::Preparing, true, None);
    let view = broker.views().unwrap().remove(0);
    assert_eq!(view.phase, RequestPhase::ReconciliationRequired);
    assert!(view.stop_requested);
}
#[test]
fn dropping_actual_ticket_retains_receipt_without_recreating_authority() {
    let fixture = crate::native_activity::resources::tests::Fixture::new();
    let activity = crate::native_activity::NativeActivity::new();
    let broker = Arc::new(SupervisorDispatch::with_activity(Arc::clone(&activity)));
    let request = request();
    broker.inner.lock().unwrap().requests.insert(
        request.command_id.clone(),
        entry(request.clone(), Arc::new(AtomicBool::new(false))),
    );
    let mut activity_ticket = activity
        .admit(crate::native_activity::Family::Supervisor, Uuid::new_v4())
        .unwrap();
    let resources = activity_ticket
        .bind_original(
            &fixture.service,
            &fixture.session,
            &fixture.blobs,
            &fixture.lease,
            crate::native_activity::resources::Scope::supervisor(&request).unwrap(),
        )
        .unwrap();
    activity_ticket.begin().unwrap();
    let stop = broker.inner.lock().unwrap().requests[&request.command_id]
        .stop
        .clone();
    let admission = activity_ticket
        .supervisor_task(&resources, &request, &broker.turns, &stop, &broker.shutdown)
        .unwrap();
    let ticket = Ticket {
        broker: Arc::downgrade(&broker),
        command: request.command_id.clone(),
    };
    let callback = move || {
        drop(ticket);
        drop(admission);
    };
    drop(callback);
    let collection = activity.collect().unwrap();
    let observation = collection.observe().unwrap();
    assert_eq!(
        observation.entries()[0].state,
        crate::native_activity::State::LostRecoveryRequired
    );
    let view = broker.views().unwrap().remove(0);
    assert_eq!(view.phase, RequestPhase::ReconciliationRequired);
    assert!(!view.live);
    assert!(same(&view.request, &request));
    assert!(broker.inner.lock().unwrap().registrations.is_empty());
}
#[test]
fn shutdown_reaches_every_original_pending_request() {
    let broker = SupervisorDispatch::default();
    let request = request();
    let stop = Arc::new(AtomicBool::new(false));
    broker
        .inner
        .lock()
        .unwrap()
        .requests
        .insert(request.command_id.clone(), entry(request, stop.clone()));
    broker.shutdown();
    assert!(stop.load(Ordering::Acquire));
    assert!(broker.shutdown.load(Ordering::Acquire));
}
#[test]
fn duplicate_comparison_binds_selection_phase_and_current_revisions() {
    let a = request();
    let mut b = a.clone();
    assert!(same(&a, &b));
    b.expected_team_revision += 1;
    assert!(!same(&a, &b));
    b = a.clone();
    b.selection.expected_team_id = uuid::Uuid::new_v4();
    assert!(!same(&a, &b));
}

fn runtime_fixture() -> (tempfile::TempDir, Arc<Mutex<DesktopRuntime>>) {
    let directory = tempfile::tempdir().unwrap();
    let service = Arc::new(codeswitch_orchestrator::service::CoordinatorService::new(
        codeswitch_storage::Store::open(directory.path().join("db"), &[153; 32]).unwrap(),
    ));
    let session = Arc::new(service.begin_execution_lifecycle().unwrap());
    let runtime = DesktopRuntime {
        service,
        execution_session: session,
        blobs: Arc::new(
            codeswitch_storage::BlobStore::open(directory.path().join("blobs"), &[153; 32])
                .unwrap(),
        ),
        capture_busy: Arc::new(AtomicBool::new(false)),
        capture_state: Arc::new(Mutex::new(crate::project_capture::CaptureState::default())),
        recovery: crate::recovery::RecoveryJob::new(),
        _inbox_owner: None,
        application_directory: directory.path().to_owned(),
        workspace_root: directory.path().join("workspaces"),
        _application_ownership: None,
        _application_lock: std::fs::File::create(directory.path().join("lock"))
            .unwrap()
            .into(),
    };
    (directory, Arc::new(Mutex::new(runtime)))
}
#[test]
fn eligibility_blocked_requests_reject_oversized_review_before_retention_or_equality() {
    use codeswitch_orchestrator::supervisor_request::SupervisorPurpose;
    let (directory, runtime) = runtime_fixture();
    let broker = Arc::new(SupervisorDispatch::default());
    let mut oversized = request();
    oversized.purpose = SupervisorPurpose::Review {
        trigger_id: "x".repeat(257),
        expected_decision_revision: 0,
    };
    assert!(broker.prepare(runtime.clone(), oversized.clone()).is_err());
    assert!(broker.views().unwrap().is_empty());
    let mut bounded = oversized.clone();
    bounded.purpose = SupervisorPurpose::Review {
        trigger_id: "x".repeat(256),
        expected_decision_revision: 0,
    };
    let blocked = broker.prepare(runtime.clone(), bounded.clone()).unwrap();
    assert_eq!(blocked.phase, RequestPhase::EligibilityBlocked);
    assert!(!blocked.live);
    assert!(broker.prepare(runtime.clone(), oversized).is_err());
    let retained = broker.views().unwrap();
    assert_eq!(retained.len(), 1);
    assert!(same(&retained[0].request, &bounded));
    let reopened =
        codeswitch_storage::Store::open(directory.path().join("db"), &[153; 32]).unwrap();
    assert!(
        codeswitch_orchestrator::execution::ExecutionAuthority::new(&reopened)
            .snapshot()
            .unwrap()
            .supervisor_runs
            .is_empty()
    );
}
#[test]
fn full_request_shape_is_checked_before_runtime_lock_access() {
    let (_directory, runtime) = runtime_fixture();
    let poisoned = runtime.clone();
    assert!(std::thread::spawn(move || {
        let _guard = poisoned.lock().unwrap();
        panic!("fixture runtime lock poison");
    })
    .join()
    .is_err());
    let broker = Arc::new(SupervisorDispatch::default());
    let mut invalid = request();
    invalid.selection.expected_team_id = uuid::Uuid::nil();
    let error = broker.prepare(runtime, invalid).unwrap_err();
    assert_eq!(
        error,
        "A bounded stable supervisor request with valid identifiers is required."
    );
    assert!(broker.views().unwrap().is_empty());
    assert!(broker
        .activity
        .collect()
        .unwrap()
        .observe()
        .unwrap()
        .entries()
        .is_empty());
}

#[test]
fn never_owned_blocked_history_allows_later_registration_but_owned_phases_do_not() {
    // Eligibility predicate only: no qualifying token is fabricated or installed.
    let broker = SupervisorDispatch::default();
    let request = request();
    let project = request.selection.expected_project_id;
    let mut state = broker.inner.lock().unwrap();
    let mut blocked = entry(request.clone(), Arc::new(AtomicBool::new(false)));
    blocked.view.phase = RequestPhase::EligibilityBlocked;
    blocked.view.live = false;
    state.requests.insert(request.command_id.clone(), blocked);
    assert!(!has_owned_project_request(&state, project));
    for phase in [
        RequestPhase::Queued,
        RequestPhase::Preparing,
        RequestPhase::Retained,
        RequestPhase::ReconciliationRequired,
    ] {
        state
            .requests
            .get_mut(&request.command_id)
            .unwrap()
            .view
            .phase = phase;
        assert!(has_owned_project_request(&state, project));
        assert!(!has_owned_project_request(&state, uuid::Uuid::new_v4()));
    }
    let view = &mut state.requests.get_mut(&request.command_id).unwrap().view;
    view.phase = RequestPhase::EligibilityBlocked;
    view.live = true;
    assert!(has_owned_project_request(&state, project));
}
#[test]
fn blocked_stop_and_exact_retry_create_no_reconciliation_or_execution_authority() {
    let (directory, runtime) = runtime_fixture();
    let broker = Arc::new(SupervisorDispatch::default());
    let request = request();
    let initial = broker.prepare(runtime.clone(), request.clone()).unwrap();
    assert_eq!(initial.phase, RequestPhase::EligibilityBlocked);
    let stopped = broker.stop(&request.command_id).unwrap();
    assert_eq!(stopped.phase, RequestPhase::EligibilityBlocked);
    assert!(stopped.stop_requested);
    assert!(!stopped.live);
    let retry = broker.prepare(runtime, request.clone()).unwrap();
    assert_eq!(initial.request_id, request.request_id().unwrap());
    assert_eq!(stopped.request_id, initial.request_id);
    assert_eq!(retry.request_id, initial.request_id);
    assert_eq!(
        serde_json::to_value(&stopped).unwrap(),
        serde_json::to_value(&retry).unwrap()
    );
    assert!(broker.turns.views().unwrap().is_empty());
    let state = broker.inner.lock().unwrap();
    assert!(!has_owned_project_request(
        &state,
        request.selection.expected_project_id
    ));
    assert!(state.requests[&request.command_id]
        .stop
        .load(Ordering::Acquire));
    drop(state);
    let store = codeswitch_storage::Store::open(directory.path().join("db"), &[153; 32]).unwrap();
    assert!(
        codeswitch_orchestrator::execution::ExecutionAuthority::new(&store)
            .snapshot()
            .unwrap()
            .supervisor_runs
            .is_empty()
    );
    if let Some(prefix) = std::env::var_os("CODESWITCH_SUPERVISOR_UI_WIRE") {
        let mut path = prefix;
        path.push(".broker.json");
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        serde_json::to_writer(file, &serde_json::json!({
            "provenance":"actual-empty-registration-broker",
            "prepareRequest":request,"blocked":initial,"blockedAfterStop":stopped,
            "blockedExactRetry":retry,"requests":broker.views().unwrap(),"turns":broker.turns.views().unwrap()
        })).unwrap();
    }
}

#[test]
fn closed_activity_refuses_new_supervisor_but_exact_original_history_remains() {
    let fixture = crate::native_activity::resources::tests::Fixture::new();
    let activity = crate::native_activity::NativeActivity::new();
    let broker = SupervisorDispatch::with_activity(Arc::clone(&activity));
    let runtime = fixture.runtime();
    let request = request();
    let collection = activity.collect().unwrap();
    let before = collection.observe().unwrap();
    assert!(broker.original(&runtime, request.clone()).is_err());
    assert!(broker.views().unwrap().is_empty());
    broker.inner.lock().unwrap().requests.insert(
        request.command_id.clone(),
        entry(request.clone(), Arc::new(AtomicBool::new(false))),
    );
    assert!(matches!(
        broker.original(&runtime, request.clone()).unwrap(),
        Preparation::Existing(_)
    ));
    let mut foreign = request;
    foreign.expected_team_revision += 1;
    assert!(broker.original(&runtime, foreign).is_err());
    collection.revalidate(&before).unwrap();
    assert!(before.entries().is_empty());
}

#[test]
fn lost_supervisor_outer_handoff_retains_native_activity() {
    let fixture = crate::native_activity::resources::tests::Fixture::new();
    let activity = crate::native_activity::NativeActivity::new();
    let broker = SupervisorDispatch::with_activity(Arc::clone(&activity));
    let Preparation::Original(original) = broker.original(&fixture.runtime(), request()).unwrap()
    else {
        panic!("fresh native original required")
    };
    let callback = move || {
        let _whole_original = original;
    };
    drop(callback);
    let collection = activity.collect().unwrap();
    assert_eq!(
        collection.observe().unwrap().entries()[0].state,
        crate::native_activity::State::LostRecoveryRequired
    );
    assert!(broker.views().unwrap().is_empty());
}
