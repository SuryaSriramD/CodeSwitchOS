use super::*;
use crate::native_activity::resources::tests::Fixture;
use crate::native_activity::{NativeActivity, State as ActivityState};

fn request() -> TerminalStart {
    TerminalStart {
        request_id: Uuid::new_v4(),
        scope: Scope {
            expected_project_id: Uuid::new_v4(),
            expected_project_revision: 1,
            working_copy: None,
        },
        rows: 24,
        cols: 80,
    }
}

#[test]
fn original_start_registration_precedes_backend_and_duplicate_is_read_only_when_closed() {
    let ledger = NativeActivity::new();
    let broker = IdeWorkspaceBroker::with_activity(Arc::clone(&ledger));
    let request = request();
    let (original, fresh) = broker.register_start(&request, None).unwrap();
    assert!(fresh);
    assert!(original.activity.as_ref().unwrap().resources().is_err());
    let capture = ledger.collect().unwrap();
    let view = capture.observe().unwrap();
    assert_eq!(view.entries().len(), 1);
    assert!(!view.entries()[0].attempted);
    let (same, fresh) = broker.register_start(&request, None).unwrap();
    assert!(!fresh);
    assert!(Arc::ptr_eq(&original, &same));
    let mut other = request.clone();
    other.request_id = Uuid::new_v4();
    assert!(broker.register_start(&other, None).is_err());
    other = request.clone();
    other.cols += 1;
    assert!(broker.register_start(&other, None).is_err());
    capture.revalidate(&view).unwrap();
}

#[test]
fn original_stop_and_resource_recovery_remain_available_without_new_admission() {
    let fixture = Fixture::new();
    let ledger = NativeActivity::new();
    let broker = IdeWorkspaceBroker::with_activity(Arc::clone(&ledger));
    let request = request();
    let (original, _) = broker.register_start(&request, None).unwrap();
    let retained = original.activity.as_ref().unwrap();
    let resources = retained.bind_runtime(&fixture.runtime()).unwrap();
    let capture = ledger.collect().unwrap();
    let before = capture.observe().unwrap();
    original.request_stop();
    assert!(original.stop.load(Ordering::SeqCst));
    let recovered = broker
        .retained_activity(request.scope.expected_project_id, request.request_id)
        .unwrap();
    assert!(Arc::ptr_eq(&resources, &recovered.resources().unwrap()));
    assert!(broker
        .input_activity(request.scope.expected_project_id, &"new input")
        .is_err());
    assert_eq!(
        capture.observe().unwrap().entries()[0].state,
        ActivityState::Held
    );
    capture.revalidate(&before).unwrap();
}

#[test]
fn dropped_start_owner_keeps_lost_custody_and_cannot_be_reconstructed_by_same_uuid() {
    let fixture = Fixture::new();
    let ledger = NativeActivity::new();
    let request = request();
    {
        let broker = IdeWorkspaceBroker::with_activity(Arc::clone(&ledger));
        let (original, _) = broker.register_start(&request, None).unwrap();
        original
            .activity
            .as_ref()
            .unwrap()
            .bind_runtime(&fixture.runtime())
            .unwrap();
    }
    let broker = IdeWorkspaceBroker::with_activity(Arc::clone(&ledger));
    assert!(broker.register_start(&request, None).is_err());
    let view = ledger.collect().unwrap().observe().unwrap();
    assert_eq!(view.entries()[0].state, ActivityState::LostRecoveryRequired);
    assert!(view.entries()[0].attempted);
}
