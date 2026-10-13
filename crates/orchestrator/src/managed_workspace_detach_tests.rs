//! Real encrypted Store and physical directories; detach backend is deliberately synthetic.
use super::*;
use crate::execution::{
    ActionKind, ConnectionBinding, ExecutionCommand, ExecutionOperation, RunBindings,
};
use codeswitch_providers::ProviderKind;
use std::os::unix::fs::PermissionsExt;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc,
};
const DB_KEY: [u8; 32] = [73; 32];
struct FakeMount {
    path: PathBuf,
    uuid: String,
    volume_id: Uuid,
    db: PathBuf,
    calls: Arc<AtomicUsize>,
    fail: bool,
    change_core: bool,
    valid: Arc<AtomicBool>,
}
impl HeldWorkspaceMount for FakeMount {
    fn mount_path(&self) -> &Path {
        &self.path
    }
    fn volume_uuid(&self) -> &str {
        &self.uuid
    }
    fn verify(&self, _: &VolumeOperationOptions) -> Result<()> {
        self.verify_local_identity()
    }
    fn verify_local_identity(&self) -> Result<()> {
        if !self.valid.load(Ordering::Acquire) {
            return Err(detach_integrity());
        }
        Ok(())
    }
}
impl sealed::Sealed for FakeMount {}
impl DetachableWorkspaceMount for FakeMount {
    fn detach_verified(self, _: &VolumeOperationOptions) -> Result<DetachedMountEvidence> {
        self.calls.fetch_add(1, Ordering::AcqRel);
        let store = Store::open(&self.db, &DB_KEY).unwrap();
        let mount = load::<MountSnapshot>(&store, &mount_key(self.volume_id))
            .unwrap()
            .unwrap();
        assert_eq!(mount.snapshot.phase, MountPhase::Intent);
        // This companion is current only between the intent and final publication.
        // Observe it at the actual external-call boundary, before the final write.
        let command = mount.active_command.as_deref().unwrap();
        assert_current_detach_companion(
            &store,
            command,
            &detach_intent_id(command),
            self.volume_id,
            1,
            mount.snapshot.revision,
        );
        let registry = WorkspaceLifecycleService::new(&store).snapshot().unwrap();
        let active = registry.active.values().next().unwrap();
        assert_eq!(
            WorkspaceLifecycleService::new(&store)
                .operation(active.operation_id)
                .unwrap()
                .unwrap()
                .phase,
            LifecyclePhase::Started
        );
        // A normal Store commit must progress during this synthetic external call.
        store
            .commit_guarded(
                "synthetic.external.progress",
                0,
                "progress",
                &serde_json::json!({"done":true}),
                &[],
                &[],
            )
            .unwrap();
        if self.change_core {
            let revision = ExecutionAuthority::new(&store).snapshot().unwrap().revision;
            ExecutionAuthority::new(&store)
                .begin_core("core-during-detach", revision)
                .unwrap();
        }
        if self.fail {
            return Err(Error::Persistence("synthetic uncertain detach".into()));
        }
        Ok(DetachedMountEvidence {
            status: VolumeStatus {
                id: self.volume_id,
                state: VolumeLifecycleState::Detached,
                pending_operation: None,
                operation_id: None,
                volume_uuid: Some(self.uuid),
            },
            _native_lease: None,
        })
    }
}
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    core: CoreSession,
    snapshot: MountSnapshot,
    calls: Arc<AtomicUsize>,
    valid: Arc<AtomicBool>,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mounted");
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let path = path.canonicalize().unwrap();
        let store = Store::open(dir.path().join("db"), &DB_KEY).unwrap();
        let core = ExecutionAuthority::new(&store)
            .begin_core("first", 0)
            .unwrap()
            .session;
        let snapshot = MountSnapshot {
            revision: 1,
            volume_id: Uuid::new_v4(),
            enrollment_revision: 1,
            app_owned_root: dir.path().to_owned(),
            phase: MountPhase::ObservedMounted,
            volume_uuid: Some(Uuid::new_v4().to_string()),
            mount_path: Some(path),
            execution_eligible: false,
        };
        store
            .commit_guarded(
                &enrollment_guard(snapshot.volume_id, 1).key,
                0,
                "fixture-enrollment",
                &serde_json::json!({"revision":1}),
                &[],
                &[],
            )
            .unwrap();
        store
            .commit_guarded(
                &mount_key(snapshot.volume_id),
                0,
                "fixture-mount",
                &detach_value(&Record {
                    snapshot: snapshot.clone(),
                    digest: "a".repeat(64),
                    active_command: None,
                })
                .unwrap(),
                &[],
                &[],
            )
            .unwrap();
        Self {
            dir,
            store,
            core,
            snapshot,
            calls: Arc::new(AtomicUsize::new(0)),
            valid: Arc::new(AtomicBool::new(true)),
        }
    }
    fn mount(&self, fail: bool, change_core: bool) -> ManagedVolume<'_, FakeMount> {
        let path = self.snapshot.mount_path.clone().unwrap();
        ManagedVolume {
            enrollment: WorkspaceStorageSnapshot {
                revision: 1,
                volume_id: self.snapshot.volume_id,
                app_owned_root: self.snapshot.app_owned_root.clone(),
                size_mib: 256,
                phase: WorkspaceStoragePhase::Ready,
                key_enrolled: true,
                creation_may_have_started: true,
                volume_state: None,
                volume_uuid: self.snapshot.volume_uuid.clone(),
                blockage: None,
                execution_eligible: false,
            },
            store: &self.store,
            root: DirectoryHold::open(&path).unwrap(),
            snapshot: self.snapshot.clone(),
            mount: FakeMount {
                path,
                uuid: self.snapshot.volume_uuid.clone().unwrap(),
                volume_id: self.snapshot.volume_id,
                db: self.dir.path().join("db"),
                calls: self.calls.clone(),
                fail,
                change_core,
                valid: self.valid.clone(),
            },
        }
    }
    fn command(&self) -> DetachWorkspaceCommand {
        DetachWorkspaceCommand {
            command_id: "explicit-detach".into(),
            volume_id: self.snapshot.volume_id,
            expected_mount_revision: 1,
            expected_lifecycle_revision: WorkspaceLifecycleService::new(&self.store)
                .snapshot()
                .unwrap()
                .revision,
        }
    }
    fn reserve(&self) -> Uuid {
        let root = self.snapshot.mount_path.as_ref().unwrap();
        let id = Uuid::new_v4();
        let authority = ExecutionAuthority::new(&self.store);
        authority
            .execute(
                &self.core,
                &ExecutionCommand {
                    command_id: "reserve".into(),
                    expected_revision: authority.snapshot().unwrap().revision,
                    operation: ExecutionOperation::ReserveWriter {
                        run_id: id,
                        root: root.clone(),
                        bindings: RunBindings {
                            assignment_id: Uuid::new_v4(),
                            assignment_generation: 1,
                            policy_revision: 1,
                            runner_instance: Uuid::new_v4(),
                            supervisor: None,
                            connection: ConnectionBinding {
                                id: Uuid::new_v4(),
                                generation: 1,
                                provider: ProviderKind::Codex,
                                account_fingerprint: "a".repeat(64),
                                configuration_digest: "b".repeat(64),
                                runtime_version: "synthetic".into(),
                            },
                        },
                    },
                },
            )
            .unwrap();
        id
    }
}
fn assert_current_detach_companion(
    store: &Store,
    command: &str,
    original: &str,
    volume: Uuid,
    revision: u64,
    mount_revision: u64,
) {
    let primary = store
        .authenticated_command_projection(&detach_key(command), original)
        .unwrap()
        .unwrap();
    let application = InventoryOwnership {
        application: true,
        projects: vec![],
    };
    assert_eq!(primary.ownership, application);
    assert_eq!(primary.result.revision, revision);
    let gate = store.dispatch_guard().unwrap();
    let companion = store
        .authenticated_projection_from_original_primary(
            &gate,
            &detach_key(command),
            original,
            &mount_key(volume),
        )
        .unwrap();
    assert_eq!(companion.projection().revision, mount_revision);
    assert_eq!(companion.ownership(), &application);
    assert_eq!(companion.original().projection, primary.projection);
    assert_eq!(companion.original().result, primary.result);
    assert_eq!(companion.original().ownership, primary.ownership);
}
#[test]
fn consuming_detach_journals_before_io_preserves_dirty_files_and_returns_read_only_history() {
    let f = Fixture::new();
    let path = f
        .snapshot
        .mount_path
        .as_ref()
        .unwrap()
        .join("untracked-dirty.txt");
    fs::write(&path, b"preserved staged/untracked content").unwrap();
    let command = f.command();
    let receipt = f
        .mount(false, false)
        .detach(&f.core, &command, &VolumeOperationOptions::default())
        .unwrap();
    assert!(receipt.lifecycle_settled);
    assert_eq!(receipt.record.phase, ManagedDetachPhase::ObservedDetached);
    let application = InventoryOwnership {
        application: true,
        projects: vec![],
    };
    for (original, revision) in [
        (detach_intent_id(&command.command_id), 1),
        (command.command_id.clone(), 2),
    ] {
        let primary = f
            .store
            .authenticated_command_projection(&detach_key(&command.command_id), &original)
            .unwrap()
            .unwrap();
        assert_eq!(primary.ownership, application);
        assert_eq!(primary.result.revision, revision);
    }
    assert_current_detach_companion(
        &f.store,
        &command.command_id,
        &command.command_id,
        command.volume_id,
        2,
        command.expected_mount_revision + 2,
    );
    {
        let gate = f.store.dispatch_guard().unwrap();
        assert!(matches!(
            f.store.authenticated_projection_from_original_primary(
                &gate,
                &detach_key(&command.command_id),
                &detach_intent_id(&command.command_id),
                &mount_key(command.volume_id),
            ),
            Err(codeswitch_storage::Error::IntegrityFailed)
        ));
    }
    assert_eq!(f.calls.load(Ordering::Acquire), 1);
    assert_eq!(
        fs::read(path).unwrap(),
        b"preserved staged/untracked content"
    );
    assert!(WorkspaceLifecycleService::new(&f.store)
        .snapshot()
        .unwrap()
        .active
        .is_empty());
    assert!(ExecutionAuthority::new(&f.store)
        .snapshot()
        .unwrap()
        .runs
        .is_empty());
    let history = managed_detach_receipt(&f.store, &f.core, &command)
        .unwrap()
        .unwrap();
    assert!(history.duplicate && history.lifecycle_settled);
    assert!(f
        .mount(false, false)
        .detach(&f.core, &command, &VolumeOperationOptions::default())
        .is_err());
    assert_eq!(f.calls.load(Ordering::Acquire), 1);
    let reopened = Store::open(f.dir.path().join("db"), &DB_KEY).unwrap();
    let current = ExecutionAuthority::new(&reopened).snapshot().unwrap();
    let next = ExecutionAuthority::new(&reopened)
        .begin_core("reopen", current.revision)
        .unwrap()
        .session;
    assert!(
        managed_detach_receipt(&reopened, &next, &command)
            .unwrap()
            .unwrap()
            .lifecycle_settled
    );
}
#[test]
fn prepared_and_restarted_writers_block_detach_without_native_io() {
    let f = Fixture::new();
    let run_id = f.reserve();
    let authority = ExecutionAuthority::new(&f.store);
    authority
        .execute(
            &f.core,
            &ExecutionCommand {
                command_id: "prepare".into(),
                expected_revision: authority.snapshot().unwrap().revision,
                operation: ExecutionOperation::PrepareAction {
                    run_id,
                    writer_generation: 1,
                    action_id: Uuid::new_v4(),
                    kind: ActionKind::ModelAttempt,
                },
            },
        )
        .unwrap();
    let command = f.command();
    assert!(f
        .mount(false, false)
        .detach(&f.core, &command, &VolumeOperationOptions::default())
        .is_err());
    let next = authority
        .begin_core("restart", authority.snapshot().unwrap().revision)
        .unwrap()
        .session;
    assert!(f
        .mount(false, false)
        .detach(&next, &command, &VolumeOperationOptions::default())
        .is_err());
    assert_eq!(f.calls.load(Ordering::Acquire), 0);
    assert!(managed_detach_receipt(&f.store, &next, &command)
        .unwrap()
        .is_none());
}
#[test]
fn uncertain_detach_never_replays_or_releases_its_lifecycle_fence() {
    let f = Fixture::new();
    let command = f.command();
    assert!(f
        .mount(true, false)
        .detach(&f.core, &command, &VolumeOperationOptions::default())
        .is_err());
    let history = managed_detach_receipt(&f.store, &f.core, &command)
        .unwrap()
        .unwrap();
    assert_eq!(history.record.phase, ManagedDetachPhase::Intent);
    assert!(!history.lifecycle_settled);
    assert!(f
        .mount(false, false)
        .detach(&f.core, &command, &VolumeOperationOptions::default())
        .is_err());
    assert_eq!(f.calls.load(Ordering::Acquire), 1);
    let operation = WorkspaceLifecycleService::new(&f.store)
        .operation(history.record.lifecycle_operation_id)
        .unwrap()
        .unwrap();
    assert_eq!(operation.phase, LifecyclePhase::Started);
    assert_eq!(
        WorkspaceLifecycleService::new(&f.store)
            .inspect_recovery(&f.core, operation.operation_id)
            .unwrap()
            .state,
        workspace_lifecycle::LifecycleRecoveryState::RequiresQuiescence
    );
}
#[test]
fn core_change_during_native_completion_leaves_exact_uncertainty() {
    let f = Fixture::new();
    let command = f.command();
    assert!(f
        .mount(false, true)
        .detach(&f.core, &command, &VolumeOperationOptions::default())
        .is_err());
    assert_eq!(f.calls.load(Ordering::Acquire), 1);
    assert_eq!(
        detach_record(&f.store, &command).unwrap().unwrap().phase,
        ManagedDetachPhase::Intent
    );
    assert_eq!(
        WorkspaceLifecycleService::new(&f.store)
            .snapshot()
            .unwrap()
            .active
            .len(),
        1
    );
    assert_eq!(
        load::<MountSnapshot>(&f.store, &mount_key(f.snapshot.volume_id))
            .unwrap()
            .unwrap()
            .snapshot
            .phase,
        MountPhase::Intent
    );
}
#[test]
fn stale_revisions_changed_request_and_replaced_mount_fail_before_io() {
    let f = Fixture::new();
    for id in ["not a command", ":invalid-start", "bad/control\n"] {
        let mut invalid = f.command();
        invalid.command_id = id.into();
        assert!(f
            .mount(false, false)
            .detach(&f.core, &invalid, &VolumeOperationOptions::default())
            .is_err());
    }
    let mut command = f.command();
    command.expected_lifecycle_revision = 99;
    assert!(f
        .mount(false, false)
        .detach(&f.core, &command, &VolumeOperationOptions::default())
        .is_err());
    command = f.command();
    command.expected_mount_revision = 2;
    assert!(f
        .mount(false, false)
        .detach(&f.core, &command, &VolumeOperationOptions::default())
        .is_err());
    f.valid.store(false, Ordering::Release);
    assert!(f
        .mount(false, false)
        .detach(&f.core, &f.command(), &VolumeOperationOptions::default())
        .is_err());
    assert_eq!(f.calls.load(Ordering::Acquire), 0);
    assert!(WorkspaceLifecycleService::new(&f.store)
        .snapshot()
        .unwrap()
        .active
        .is_empty());
}

#[test]
fn committed_detach_with_failed_outer_settlement_is_historical_and_still_fenced() {
    let f = Fixture::new();
    let command = f.command();
    SETTLEMENT_HOOK.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(|store| {
            let authority = ExecutionAuthority::new(store);
            authority
                .begin_core(
                    "before-outer-settlement",
                    authority.snapshot().unwrap().revision,
                )
                .unwrap();
        }))
    });
    assert!(f
        .mount(false, false)
        .detach(&f.core, &command, &VolumeOperationOptions::default())
        .is_err());
    SETTLEMENT_HOOK.with(|slot| slot.borrow_mut().take());
    let authority = ExecutionAuthority::new(&f.store);
    let current = authority
        .begin_core("history-reader", authority.snapshot().unwrap().revision)
        .unwrap()
        .session;
    let saved = managed_detach_receipt(&f.store, &current, &command)
        .unwrap()
        .unwrap();
    assert_eq!(saved.record.phase, ManagedDetachPhase::ObservedDetached);
    assert!(!saved.lifecycle_settled);
    assert_eq!(
        WorkspaceLifecycleService::new(&f.store)
            .snapshot()
            .unwrap()
            .active
            .len(),
        1
    );
    assert!(f
        .mount(false, false)
        .detach(&current, &command, &VolumeOperationOptions::default())
        .is_err());
    assert_eq!(f.calls.load(Ordering::Acquire), 1);
    let mut changed = command;
    changed.expected_lifecycle_revision += 1;
    assert!(managed_detach_receipt(&f.store, &current, &changed).is_err());
}

#[test]
fn edited_cached_outcomes_cannot_replace_original_detach_or_settlement_receipts() {
    for change_lifecycle in [false, true] {
        let f = Fixture::new();
        let command = f.command();
        let receipt = f
            .mount(false, false)
            .detach(&f.core, &command, &VolumeOperationOptions::default())
            .unwrap();
        let key = if change_lifecycle {
            lifecycle_operation_key(receipt.record.lifecycle_operation_id)
        } else {
            detach_key(&command.command_id)
        };
        let saved = f.store.load_projection(&key).unwrap().unwrap();
        let mut forged = saved.value;
        forged["revision"] = serde_json::json!(saved.revision + 1);
        f.store
            .commit_guarded(&key, saved.revision, "unrelated-edit", &forged, &[], &[])
            .unwrap();
        assert!(managed_detach_receipt(&f.store, &f.core, &command).is_err());
        assert_eq!(f.calls.load(Ordering::Acquire), 1);
    }
}
