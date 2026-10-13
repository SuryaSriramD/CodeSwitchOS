use super::*;
use codeswitch_storage::{InventoryOwnership, Store};

#[test]
fn actual_startup_saga_and_exact_replay_keep_shared_application_ownership() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("startup.db"), &[19; 32]).unwrap();
    let core = ExecutionAuthority::new(&store)
        .begin_core("startup-core", 0)
        .unwrap()
        .session;
    let service = StartupRecoveryService::new(&store);
    let request = RecoveryStepCommand {
        command_id: Uuid::new_v4().to_string(),
        expected_revision: 0,
    };
    let first = service.step(&core, &request).unwrap();
    let proof = store
        .authenticated_command_projection(KEY, &request.command_id)
        .unwrap()
        .unwrap();
    let owner = InventoryOwnership {
        application: true,
        projects: vec![],
    };
    assert_eq!(proof.ownership, owner);
    let original = store
        .load_command_evidence(KEY, &request.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(original.events.len(), 1);
    assert_eq!(
        store.event_ownership(original.events[0].sequence).unwrap(),
        Some(owner)
    );
    assert!(!first.execution_available);
    let next = service
        .step(
            &core,
            &RecoveryStepCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: first.revision,
            },
        )
        .unwrap();
    assert!(next.revision > first.revision);
    let again = service.step(&core, &request).unwrap();
    assert_eq!(
        serde_json::to_value(again).unwrap(),
        serde_json::to_value(next).unwrap()
    );
    assert_eq!(
        store
            .load_command_evidence(KEY, &request.command_id)
            .unwrap()
            .unwrap(),
        original
    );
}

#[test]
fn exact_legacy_startup_receipt_stays_read_only_and_is_not_retroactively_owned() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("legacy-startup.db"), &[20; 32]).unwrap();
    let core = ExecutionAuthority::new(&store)
        .begin_core("legacy-core", 0)
        .unwrap()
        .session;
    let service = StartupRecoveryService::new(&store);
    let request = RecoveryStepCommand {
        command_id: Uuid::new_v4().to_string(),
        expected_revision: 0,
    };
    // Reproduce the unchanged pre-inventory metadata recipe. This creates no
    // process, request authority, current namespace proof or recovered grant.
    let mut legacy = service.for_core(&core, None);
    legacy.view.revision = 1;
    legacy.command_id = request.command_id.clone();
    legacy.command_digest = digest(&(core.instance(), core.generation(), &request)).unwrap();
    let event = NewEvent::new(
        "application:startup-recovery",
        "workerStartupRecoveryAdvanced",
        serde_json::json!({"coreInstance":core.instance(),"coreGeneration":core.generation(),
            "revision":legacy.view.revision,"phase":legacy.view.phase,"executionAvailable":false,
            "workerHistory":legacy.last_worker_history}),
    );
    let execution = ExecutionAuthority::new(&store).snapshot().unwrap();
    store
        .commit_guarded(
            KEY,
            0,
            &request.command_id,
            &serde_json::to_value(&legacy).unwrap(),
            &[event],
            &[ProjectionGuard {
                key: EXECUTION_KEY.into(),
                expected_revision: execution.revision,
            }],
        )
        .unwrap();
    let before = store
        .load_command_evidence(KEY, &request.command_id)
        .unwrap()
        .unwrap();
    assert!(matches!(
        store.projection_revision_with_ownership(KEY),
        Err(codeswitch_storage::Error::IntegrityFailed)
    ));
    let restored = service.step(&core, &request).unwrap();
    assert_eq!(
        serde_json::to_value(restored).unwrap(),
        serde_json::to_value(&legacy.view).unwrap()
    );
    assert!(matches!(
        store.projection_revision_with_ownership(KEY),
        Err(codeswitch_storage::Error::IntegrityFailed)
    ));
    assert_eq!(
        store
            .load_command_evidence(KEY, &request.command_id)
            .unwrap()
            .unwrap(),
        before
    );
}
