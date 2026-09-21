use super::*;
const KEY_BYTES: [u8; 32] = [71; 32];
struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    core: CoreSession,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("db"), &KEY_BYTES).unwrap();
        let core = ExecutionAuthority::new(&store)
            .begin_core("first", 0)
            .unwrap()
            .session;
        Self {
            _dir: dir,
            store,
            core,
        }
    }
    fn request(&self) -> LifecycleRequest {
        LifecycleRequest {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: 0,
            target: LifecycleTarget::Volume {
                volume_id: Uuid::new_v4(),
            },
            kind: LifecycleKind::Mount,
            operation_digest: "a".repeat(64),
        }
    }
    fn command(&self, id: Uuid) -> CancelUnstartedLifecycleCommand {
        CancelUnstartedLifecycleCommand {
            command_id: Uuid::new_v4().to_string(),
            operation_id: id,
            expected_operation_revision: 1,
            expected_lifecycle_revision: 1,
        }
    }
}
#[test]
fn exact_unstarted_cancellation_is_durable_and_does_not_mutate_execution() {
    let f = Fixture::new();
    let svc = WorkspaceLifecycleService::new(&f.store);
    let p = svc.begin(&f.core, &f.request()).unwrap();
    let id = p.operation_id();
    assert_eq!(
        svc.inspect_recovery(&f.core, id).unwrap().state,
        LifecycleRecoveryState::OwnerActive
    );
    let command = f.command(id);
    assert!(svc.cancel_unstarted(&f.core, &command).is_err());
    drop(p);
    assert_eq!(
        svc.inspect_recovery(&f.core, id).unwrap().state,
        LifecycleRecoveryState::OriginalUnstartedIntent
    );
    let execution = value(&ExecutionAuthority::new(&f.store).snapshot().unwrap()).unwrap();
    let receipt = svc.cancel_unstarted(&f.core, &command).unwrap();
    assert!(!receipt.duplicate);
    assert!(svc.snapshot().unwrap().active.is_empty());
    assert_eq!(
        svc.operation(id).unwrap().unwrap().phase,
        LifecyclePhase::Settled
    );
    assert_eq!(
        execution,
        value(&ExecutionAuthority::new(&f.store).snapshot().unwrap()).unwrap()
    );
    assert!(svc.cancel_unstarted(&f.core, &command).unwrap().duplicate);
    let reopened = Store::open(f._dir.path().join("db"), &KEY_BYTES).unwrap();
    assert!(
        WorkspaceLifecycleService::new(&reopened)
            .cancel_unstarted(&f.core, &command)
            .unwrap()
            .duplicate
    );
    let mut changed = command;
    changed.expected_lifecycle_revision += 1;
    assert!(svc.cancel_unstarted(&f.core, &changed).is_err());
}
#[test]
fn fresh_core_can_cancel_original_intent_but_old_core_cannot() {
    let f = Fixture::new();
    let svc = WorkspaceLifecycleService::new(&f.store);
    let p = svc.begin(&f.core, &f.request()).unwrap();
    let id = p.operation_id();
    drop(p);
    let next = ExecutionAuthority::new(&f.store)
        .begin_core("second", 1)
        .unwrap()
        .session;
    assert!(svc.cancel_unstarted(&f.core, &f.command(id)).is_err());
    let receipt = svc.cancel_unstarted(&next, &f.command(id)).unwrap();
    assert_eq!(receipt.record.core_generation, next.generation());
    assert!(!receipt.record.execution_available);
}
#[test]
fn started_mutation_and_recovered_intent_never_use_no_effect_cancellation() {
    let f = Fixture::new();
    let svc = WorkspaceLifecycleService::new(&f.store);
    let request = f.request();
    let p = svc.begin(&f.core, &request).unwrap();
    let id = p.operation_id();
    assert!(p
        .perform::<()>(|_| Err(denied("synthetic interrupted effect")))
        .is_err());
    assert_eq!(
        svc.inspect_recovery(&f.core, id).unwrap().state,
        LifecycleRecoveryState::RequiresQuiescence
    );
    assert!(svc.cancel_unstarted(&f.core, &f.command(id)).is_err());
    let recover = LifecycleRequest {
        command_id: "recover".into(),
        expected_revision: 1,
        target: request.target,
        kind: LifecycleKind::RecoverMount,
        operation_digest: "a".repeat(64),
    };
    let p = svc.begin_recovery(&f.core, &recover, id).unwrap();
    drop(p);
    let record = svc.operation(id).unwrap().unwrap();
    assert_eq!(record.phase, LifecyclePhase::Intent);
    let command = CancelUnstartedLifecycleCommand {
        expected_operation_revision: record.revision,
        expected_lifecycle_revision: svc.snapshot().unwrap().revision,
        ..f.command(id)
    };
    assert!(svc.cancel_unstarted(&f.core, &command).is_err());
    assert!(svc.operation(id).unwrap().unwrap().requires_quiescence);
    assert!(svc.snapshot().unwrap().active.contains_key(&id));
}
#[test]
fn current_target_changes_block_cancellation_even_if_original_intent_never_started() {
    let f = Fixture::new();
    let svc = WorkspaceLifecycleService::new(&f.store);
    let request = f.request();
    let LifecycleTarget::Volume { volume_id } = request.target else {
        unreachable!()
    };
    let p = svc.begin(&f.core, &request).unwrap();
    let id = p.operation_id();
    drop(p);
    f.store
        .commit_guarded(
            &format!("workspace.managed.mount.v1:{volume_id}"),
            0,
            "foreign-target-change",
            &serde_json::json!({"revision":1}),
            &[],
            &[],
        )
        .unwrap();
    assert!(svc.cancel_unstarted(&f.core, &f.command(id)).is_err());
    assert!(svc.snapshot().unwrap().active.contains_key(&id));
}
#[test]
fn competing_store_cancellations_commit_one_receipt_and_do_not_replay_effects() {
    let f = Fixture::new();
    let svc = WorkspaceLifecycleService::new(&f.store);
    let p = svc.begin(&f.core, &f.request()).unwrap();
    let id = p.operation_id();
    drop(p);
    let command = f.command(id);
    let other = Store::open(f._dir.path().join("db"), &KEY_BYTES).unwrap();
    let guard = f.store.workspace_lifecycle_guard(&id.to_string()).unwrap();
    assert!(WorkspaceLifecycleService::new(&other)
        .cancel_unstarted(&f.core, &command)
        .is_err());
    drop(guard);
    assert!(
        !WorkspaceLifecycleService::new(&other)
            .cancel_unstarted(&f.core, &command)
            .unwrap()
            .duplicate
    );
    assert!(svc.cancel_unstarted(&f.core, &command).unwrap().duplicate);
}
