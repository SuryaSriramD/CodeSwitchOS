use codeswitch_orchestrator::{service::CoordinatorService, workspace_storage::*, Actor, Error};
use codeswitch_storage::Store;
use codeswitch_workspace::{
    VolumeLifecycleState, VolumeOperationOptions, VolumeReconciliation, VolumeStatus,
    WorkspaceVolume,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Barrier, Mutex},
};
use uuid::Uuid;
use zeroize::Zeroizing;

const DATABASE_KEY: [u8; 32] = [0x18; 32];
const VOLUME_KEY: [u8; 32] = [0x42; 32];

#[derive(Clone, Copy, PartialEq)]
enum CreateFailure {
    None,
    PanicBefore,
    PanicAfter,
    ErrorAfter,
}

struct FakeState {
    keys: HashMap<String, [u8; 32]>,
    key_calls: Vec<(String, String, bool)>,
    generations: usize,
    key_unavailable: bool,
    panic_after_key: bool,
    slots: HashMap<Uuid, VolumeStatus>,
    create_calls: usize,
    creation_effects: usize,
    reconcile_calls: usize,
    failure: CreateFailure,
    observed_key_phases: Vec<String>,
    observed_create_phases: Vec<String>,
}
impl Default for FakeState {
    fn default() -> Self {
        Self {
            keys: HashMap::new(),
            key_calls: Vec::new(),
            generations: 0,
            key_unavailable: false,
            panic_after_key: false,
            slots: HashMap::new(),
            create_calls: 0,
            creation_effects: 0,
            reconcile_calls: 0,
            failure: CreateFailure::None,
            observed_key_phases: Vec::new(),
            observed_create_phases: Vec::new(),
        }
    }
}

#[derive(Clone)]
struct Fake {
    state: Arc<Mutex<FakeState>>,
    database: PathBuf,
}
impl Fake {
    fn phase(&self, id: Uuid) -> String {
        let store = Store::open(&self.database, &DATABASE_KEY).unwrap();
        let value = store
            .load_projection(&format!("workspace.storage.volume.v1:{id}"))
            .unwrap()
            .unwrap()
            .value;
        value["snapshot"]["phase"].as_str().unwrap().into()
    }
}
impl WorkspaceKeyVault for Fake {
    fn volume_key(
        &self,
        service: &str,
        account: &str,
        create: bool,
    ) -> std::result::Result<Zeroizing<[u8; 32]>, KeyVaultFailure> {
        let id = Uuid::parse_str(account.strip_prefix("volume-v1:").unwrap()).unwrap();
        let phase = self.phase(id);
        let (key, panic_after) = {
            let mut state = self.state.lock().unwrap();
            state
                .key_calls
                .push((service.into(), account.into(), create));
            state.observed_key_phases.push(phase);
            if state.key_unavailable {
                return Err(KeyVaultFailure::Unavailable);
            }
            if !state.keys.contains_key(account) {
                if !create {
                    return Err(KeyVaultFailure::Missing);
                }
                state.keys.insert(account.into(), VOLUME_KEY);
                state.generations += 1;
            }
            let key = state.keys[account];
            let panic_after = state.panic_after_key;
            state.panic_after_key = false;
            (key, panic_after)
        };
        assert!(!panic_after, "synthetic stop after durable Keychain effect");
        Ok(Zeroizing::new(key))
    }
}
impl WorkspaceVolumeBackend for Fake {
    fn inspect_slot(
        &self,
        _root: &Path,
        id: Uuid,
    ) -> std::result::Result<VolumeSlot, VolumeBackendFailure> {
        Ok(self
            .state
            .lock()
            .unwrap()
            .slots
            .get(&id)
            .cloned()
            .map_or(VolumeSlot::Vacant, VolumeSlot::Owned))
    }
    fn create(
        &self,
        _root: &Path,
        id: Uuid,
        _size: u64,
        key: &[u8; 32],
        _options: &VolumeOperationOptions,
    ) -> std::result::Result<VolumeStatus, VolumeBackendFailure> {
        assert_eq!(key, &VOLUME_KEY);
        assert_ne!(key, &DATABASE_KEY);
        let phase = self.phase(id);
        let failure = {
            let mut state = self.state.lock().unwrap();
            state.create_calls += 1;
            state.observed_create_phases.push(phase);
            let failure = state.failure;
            state.failure = CreateFailure::None;
            failure
        };
        assert!(
            failure != CreateFailure::PanicBefore,
            "synthetic stop before volume effect"
        );
        let status = ready(id);
        {
            let mut state = self.state.lock().unwrap();
            state.creation_effects += 1;
            state.slots.insert(id, status.clone());
        }
        assert!(
            failure != CreateFailure::PanicAfter,
            "synthetic stop after volume effect"
        );
        if failure == CreateFailure::ErrorAfter {
            return Err(VolumeBackendFailure::Uncertain);
        }
        Ok(status)
    }
    fn reconcile(
        &self,
        _root: &Path,
        id: Uuid,
        _options: &VolumeOperationOptions,
    ) -> std::result::Result<VolumeReconciliation, VolumeBackendFailure> {
        let mut state = self.state.lock().unwrap();
        state.reconcile_calls += 1;
        Ok(VolumeReconciliation {
            status: state
                .slots
                .get(&id)
                .cloned()
                .ok_or(VolumeBackendFailure::Uncertain)?,
            settled: true,
        })
    }
}

fn ready(id: Uuid) -> VolumeStatus {
    VolumeStatus {
        id,
        state: VolumeLifecycleState::Detached,
        pending_operation: None,
        operation_id: None,
        volume_uuid: Some(Uuid::new_v4().to_string()),
    }
}
struct Harness {
    _temporary: tempfile::TempDir,
    database: PathBuf,
    session: codeswitch_orchestrator::execution::CoreSession,
    root: PathBuf,
    fake: Fake,
}
impl Harness {
    fn new() -> Self {
        let temporary = tempfile::tempdir().unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(temporary.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let database = temporary.path().join("events.db");
        let store = Store::open(&database, &DATABASE_KEY).unwrap();
        let session = codeswitch_orchestrator::execution::ExecutionAuthority::new(&store)
            .begin_core("fixture-core", 0)
            .unwrap()
            .session;
        let fake = Fake {
            state: Arc::new(Mutex::new(FakeState::default())),
            database: database.clone(),
        };
        Self {
            database,
            session,
            root: temporary.path().join("owned-workspaces"),
            fake,
            _temporary: temporary,
        }
    }
    fn core(&self) -> CoordinatorService {
        CoordinatorService::new(Store::open(&self.database, &DATABASE_KEY).unwrap())
    }
    fn execute(
        &self,
        command: &WorkspaceStorageCommand,
    ) -> codeswitch_orchestrator::Result<WorkspaceStorageSnapshot> {
        self.core()
            .workspace_storage_with_backends(&self.root, self.fake.clone(), self.fake.clone())
            .unwrap()
            .execute(&self.session, command, &VolumeOperationOptions::default())
    }
    fn current(&self, id: Uuid) -> WorkspaceStorageSnapshot {
        self.core()
            .workspace_storage_with_backends(&self.root, self.fake.clone(), self.fake.clone())
            .unwrap()
            .snapshot(id)
            .unwrap()
            .unwrap()
    }
}
fn provision(id: Uuid) -> WorkspaceStorageCommand {
    WorkspaceStorageCommand {
        command_id: Uuid::new_v4().to_string(),
        expected_revision: 0,
        actor: Actor::User,
        operation: WorkspaceStorageOperation::Provision {
            volume_id: id,
            size_mib: 256,
        },
    }
}
fn recover(snapshot: &WorkspaceStorageSnapshot) -> WorkspaceStorageCommand {
    WorkspaceStorageCommand {
        command_id: Uuid::new_v4().to_string(),
        expected_revision: snapshot.revision,
        actor: Actor::User,
        operation: WorkspaceStorageOperation::Recover {
            volume_id: snapshot.volume_id,
        },
    }
}

#[test]
fn dedicated_key_and_create_intents_are_durable_before_effects_and_receipts_are_exact() {
    let harness = Harness::new();
    let id = Uuid::new_v4();
    let command = provision(id);
    let snapshot = harness.execute(&command).unwrap();
    assert_eq!(snapshot.phase, WorkspaceStoragePhase::Ready);
    assert_eq!(snapshot.revision, 4);
    assert!(!snapshot.execution_eligible);
    assert_eq!(snapshot, harness.execute(&command).unwrap());
    let state = harness.fake.state.lock().unwrap();
    assert_eq!(state.create_calls, 1);
    assert_eq!(state.generations, 1);
    assert_eq!(state.reconcile_calls, 0);
    assert_eq!(
        state.key_calls,
        vec![(VOLUME_KEYCHAIN_SERVICE.into(), volume_key_account(id), true)]
    );
    assert_eq!(state.observed_key_phases, vec!["enrollmentIntent"]);
    assert_eq!(state.observed_create_phases, vec!["createIntent"]);
    drop(state);
    let store = Store::open(&harness.database, &DATABASE_KEY).unwrap();
    let events = store
        .replay("application:workspace-storage", 0, 100)
        .unwrap();
    assert_eq!(
        events
            .iter()
            .map(|event| event.kind.as_str())
            .collect::<Vec<_>>(),
        vec![
            "workspace.storage.enrollmentIntent",
            "workspace.storage.keyReady",
            "workspace.storage.createIntent",
            "workspace.storage.commandCompleted"
        ]
    );
    let projection = store
        .load_projection(&format!("workspace.storage.volume.v1:{id}"))
        .unwrap()
        .unwrap();
    let serialized = serde_json::to_string(&projection.value).unwrap();
    assert!(!serialized.contains(&"42".repeat(32)));
    assert!(!serialized.contains(&"18".repeat(32)));
    assert!(!serialized.contains(&serde_json::to_string(&VOLUME_KEY).unwrap()));
    assert!(serde_json::to_value(snapshot)
        .unwrap()
        .get("bindingFingerprint")
        .is_none());
}

#[test]
fn conflicting_ids_cross_volume_reuse_and_stale_revisions_do_not_repeat_effects() {
    let harness = Harness::new();
    let command = provision(Uuid::new_v4());
    harness.execute(&command).unwrap();
    let mut changed = command.clone();
    changed.operation = WorkspaceStorageOperation::Provision {
        volume_id: command.operation_id(),
        size_mib: 512,
    };
    assert!(harness.execute(&changed).is_err());
    changed.operation = WorkspaceStorageOperation::Provision {
        volume_id: Uuid::new_v4(),
        size_mib: 256,
    };
    assert!(harness.execute(&changed).is_err());
    let stale = provision(command.operation_id());
    assert!(matches!(
        harness.execute(&stale),
        Err(Error::StaleRevision { .. })
    ));
    assert_eq!(harness.fake.state.lock().unwrap().create_calls, 1);
}

trait CommandId {
    fn operation_id(&self) -> Uuid;
}
impl CommandId for WorkspaceStorageCommand {
    fn operation_id(&self) -> Uuid {
        match self.operation {
            WorkspaceStorageOperation::Provision { volume_id, .. }
            | WorkspaceStorageOperation::Recover { volume_id } => volume_id,
        }
    }
}

#[test]
fn observation_recovery_never_creates_a_key_or_volume_after_key_unavailability() {
    let harness = Harness::new();
    harness.fake.state.lock().unwrap().key_unavailable = true;
    let command = provision(Uuid::new_v4());
    let blocked = harness.execute(&command).unwrap();
    assert_eq!(
        blocked.blockage,
        Some(WorkspaceStorageBlockage::KeyUnavailable)
    );
    assert!(!blocked.creation_may_have_started);
    harness.fake.state.lock().unwrap().key_unavailable = false;
    assert_eq!(harness.execute(&command).unwrap(), blocked);
    let observed = harness.execute(&recover(&blocked)).unwrap();
    assert_eq!(
        observed.blockage,
        Some(WorkspaceStorageBlockage::KeyMissing)
    );
    let state = harness.fake.state.lock().unwrap();
    assert_eq!(state.generations, 0);
    assert_eq!(state.create_calls, 0);
}

#[test]
fn missing_or_changed_keys_after_creation_are_never_regenerated() {
    let harness = Harness::new();
    let id = Uuid::new_v4();
    let completed = harness.execute(&provision(id)).unwrap();
    {
        let mut state = harness.fake.state.lock().unwrap();
        state.keys.remove(&volume_key_account(id));
        state.slots.remove(&id);
    }
    let missing = harness.execute(&recover(&completed)).unwrap();
    assert_eq!(missing.blockage, Some(WorkspaceStorageBlockage::KeyMissing));
    {
        let mut state = harness.fake.state.lock().unwrap();
        state.keys.insert(volume_key_account(id), [0x55; 32]);
    }
    let changed = harness.execute(&recover(&missing)).unwrap();
    assert_eq!(changed.blockage, Some(WorkspaceStorageBlockage::KeyChanged));
    let state = harness.fake.state.lock().unwrap();
    assert_eq!(state.generations, 1);
    assert_eq!(state.create_calls, 1);
    assert_eq!(
        state
            .key_calls
            .iter()
            .map(|call| call.2)
            .collect::<Vec<_>>(),
        vec![true, false, false]
    );
}

#[test]
fn an_existing_image_without_enrollment_does_not_trigger_any_key_lookup() {
    let harness = Harness::new();
    let id = Uuid::new_v4();
    harness
        .fake
        .state
        .lock()
        .unwrap()
        .slots
        .insert(id, ready(id));
    let blocked = harness.execute(&provision(id)).unwrap();
    assert_eq!(
        blocked.blockage,
        Some(WorkspaceStorageBlockage::ExistingVolumeWithoutEnrollment)
    );
    assert!(blocked.creation_may_have_started);
    assert_eq!(
        harness.execute(&recover(&blocked)).unwrap().blockage,
        blocked.blockage
    );
    let state = harness.fake.state.lock().unwrap();
    assert!(state.key_calls.is_empty());
    assert_eq!(state.create_calls, 0);
    assert_eq!(state.reconcile_calls, 0);
}

#[test]
fn interrupted_key_enrollment_reuses_the_same_app_key_after_store_reopen() {
    let harness = Harness::new();
    harness.fake.state.lock().unwrap().panic_after_key = true;
    let command = provision(Uuid::new_v4());
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| harness.execute(&command)))
            .is_err()
    );
    assert_eq!(
        harness.current(command.operation_id()).phase,
        WorkspaceStoragePhase::EnrollmentIntent
    );
    assert!(harness.execute(&command).is_err());
    let observed = harness
        .execute(&recover(&harness.current(command.operation_id())))
        .unwrap();
    assert!(observed.key_enrolled);
    assert_eq!(
        observed.blockage,
        Some(WorkspaceStorageBlockage::CreationOutcomeUncertain)
    );
    let state = harness.fake.state.lock().unwrap();
    assert_eq!(state.generations, 1);
    assert_eq!(state.create_calls, 0);
}

#[test]
fn interrupted_create_with_a_completed_effect_reconciles_without_another_create() {
    let harness = Harness::new();
    harness.fake.state.lock().unwrap().failure = CreateFailure::PanicAfter;
    let command = provision(Uuid::new_v4());
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| harness.execute(&command)))
            .is_err()
    );
    let pending = harness.current(command.operation_id());
    assert_eq!(pending.phase, WorkspaceStoragePhase::CreateIntent);
    assert_eq!(pending.revision, 3);
    assert!(harness.execute(&command).is_err());
    let recovery = recover(&pending);
    let complete = harness.execute(&recovery).unwrap();
    assert_eq!(complete.phase, WorkspaceStoragePhase::Ready);
    assert_eq!(complete, harness.execute(&recovery).unwrap());
    let state = harness.fake.state.lock().unwrap();
    assert_eq!(state.create_calls, 1);
    assert_eq!(state.creation_effects, 1);
    assert_eq!(state.reconcile_calls, 1);
    assert_eq!(
        state
            .key_calls
            .iter()
            .map(|call| call.2)
            .collect::<Vec<_>>(),
        vec![true, false]
    );
}

#[test]
fn create_intent_without_an_observed_effect_is_never_redispatched() {
    let harness = Harness::new();
    harness.fake.state.lock().unwrap().failure = CreateFailure::PanicBefore;
    let command = provision(Uuid::new_v4());
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| harness.execute(&command)))
            .is_err()
    );
    assert!(harness.execute(&command).is_err());
    let blocked = harness
        .execute(&recover(&harness.current(command.operation_id())))
        .unwrap();
    assert_eq!(
        blocked.blockage,
        Some(WorkspaceStorageBlockage::CreationOutcomeUncertain)
    );
    let again = harness.execute(&recover(&blocked)).unwrap();
    assert_eq!(again.blockage, blocked.blockage);
    let state = harness.fake.state.lock().unwrap();
    assert_eq!(state.create_calls, 1);
    assert_eq!(state.creation_effects, 0);
    assert_eq!(state.generations, 1);
    assert!(state.key_calls.iter().skip(1).all(|call| !call.2));
}

#[test]
fn uncertain_outcomes_have_stable_receipts_and_recovery_supersedes_old_commands() {
    let harness = Harness::new();
    harness.fake.state.lock().unwrap().failure = CreateFailure::ErrorAfter;
    let command = provision(Uuid::new_v4());
    let blocked = harness.execute(&command).unwrap();
    assert_eq!(
        blocked.blockage,
        Some(WorkspaceStorageBlockage::CreationOutcomeUncertain)
    );
    assert_eq!(blocked, harness.execute(&command).unwrap());
    assert_eq!(
        harness.execute(&recover(&blocked)).unwrap().phase,
        WorkspaceStoragePhase::Ready
    );
    let state = harness.fake.state.lock().unwrap();
    assert_eq!(state.create_calls, 1);
    assert_eq!(state.reconcile_calls, 1);
    drop(state);
    let harness = Harness::new();
    harness.fake.state.lock().unwrap().failure = CreateFailure::PanicAfter;
    let command = provision(Uuid::new_v4());
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| harness.execute(&command)))
            .is_err()
    );
    let pending = harness.current(command.operation_id());
    assert_eq!(
        harness.execute(&recover(&pending)).unwrap().phase,
        WorkspaceStoragePhase::Ready
    );
    assert!(matches!(
        harness.execute(&command),
        Err(Error::StaleRevision { .. })
    ));
    assert_eq!(harness.fake.state.lock().unwrap().create_calls, 1);
}

#[test]
fn separate_store_handles_share_exact_receipts_and_cas_exclusion() {
    let harness = Harness::new();
    let command = provision(Uuid::new_v4());
    let first = harness.core();
    let second = harness.core();
    let barrier = Barrier::new(2);
    let results = std::thread::scope(|scope| {
        let a = scope.spawn(|| {
            barrier.wait();
            first
                .workspace_storage_with_backends(
                    &harness.root,
                    harness.fake.clone(),
                    harness.fake.clone(),
                )
                .unwrap()
                .execute(
                    &harness.session,
                    &command,
                    &VolumeOperationOptions::default(),
                )
        });
        let b = scope.spawn(|| {
            barrier.wait();
            second
                .workspace_storage_with_backends(
                    &harness.root,
                    harness.fake.clone(),
                    harness.fake.clone(),
                )
                .unwrap()
                .execute(
                    &harness.session,
                    &command,
                    &VolumeOperationOptions::default(),
                )
        });
        (a.join().unwrap().unwrap(), b.join().unwrap().unwrap())
    });
    assert_eq!(results.0, results.1);
    assert_eq!(harness.fake.state.lock().unwrap().create_calls, 1);
    let id = Uuid::new_v4();
    let a_command = provision(id);
    let b_command = provision(id);
    let barrier = Barrier::new(2);
    let results = std::thread::scope(|scope| {
        let a = scope.spawn(|| {
            barrier.wait();
            first
                .workspace_storage_with_backends(
                    &harness.root,
                    harness.fake.clone(),
                    harness.fake.clone(),
                )
                .unwrap()
                .execute(
                    &harness.session,
                    &a_command,
                    &VolumeOperationOptions::default(),
                )
        });
        let b = scope.spawn(|| {
            barrier.wait();
            second
                .workspace_storage_with_backends(
                    &harness.root,
                    harness.fake.clone(),
                    harness.fake.clone(),
                )
                .unwrap()
                .execute(
                    &harness.session,
                    &b_command,
                    &VolumeOperationOptions::default(),
                )
        });
        (a.join().unwrap(), b.join().unwrap())
    });
    assert!(matches!(
        (&results.0, &results.1),
        (Ok(_), Err(Error::StaleRevision { .. })) | (Err(Error::StaleRevision { .. }), Ok(_))
    ));
    assert_eq!(harness.fake.state.lock().unwrap().create_calls, 2);
}

#[test]
fn invalid_authority_and_key_namespaces_fail_before_external_access() {
    let harness = Harness::new();
    let mut command = provision(Uuid::new_v4());
    command.actor = Actor::Supervisor {
        team_id: "fixture".into(),
        generation: 1,
    };
    assert!(matches!(
        harness.execute(&command),
        Err(Error::Permission(_))
    ));
    command.actor = Actor::User;
    command.command_id = "_workspace-storage:forged".into();
    assert!(harness.execute(&command).is_err());
    assert!(harness.fake.state.lock().unwrap().key_calls.is_empty());
    assert!(matches!(
        MacWorkspaceKeyVault.volume_key("provider-owned-store", "account", false),
        Err(KeyVaultFailure::Unavailable)
    ));
    assert!(matches!(
        MacWorkspaceKeyVault.volume_key(VOLUME_KEYCHAIN_SERVICE, "database-v1", true),
        Err(KeyVaultFailure::Unavailable)
    ));
}

#[test]
fn production_volume_backend_inspects_only_valid_app_owned_roots_without_creating_images() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("owned");
    let id = Uuid::new_v4();
    assert!(matches!(
        ApfsWorkspaceVolumeBackend.inspect_slot(&root, id),
        Ok(VolumeSlot::Vacant)
    ));
    WorkspaceVolume::initialize_root(&root).unwrap();
    assert!(matches!(
        ApfsWorkspaceVolumeBackend.inspect_slot(&root, id),
        Ok(VolumeSlot::Vacant)
    ));
    std::os::unix::fs::symlink("/dev/null", root.join(id.to_string())).unwrap();
    assert!(matches!(
        ApfsWorkspaceVolumeBackend.inspect_slot(&root, id),
        Ok(VolumeSlot::OccupiedOrUnknown)
    ));
}

#[test]
fn invalid_or_cancelled_helper_options_do_not_enroll_a_key() {
    let harness = Harness::new();
    let command = provision(Uuid::new_v4());
    let core = harness.core();
    let service = core
        .workspace_storage_with_backends(&harness.root, harness.fake.clone(), harness.fake.clone())
        .unwrap();
    let invalid = VolumeOperationOptions {
        timeout: std::time::Duration::ZERO,
        ..Default::default()
    };
    assert!(service
        .execute(&harness.session, &command, &invalid)
        .is_err());
    let cancelled = VolumeOperationOptions::default();
    cancelled.cancellation.cancel();
    assert!(service
        .execute(&harness.session, &command, &cancelled)
        .is_err());
    assert!(service.snapshot(command.operation_id()).unwrap().is_none());
    assert!(harness.fake.state.lock().unwrap().key_calls.is_empty());
}

fn volume_original_commands(command: &str) -> Vec<String> {
    use sha2::{Digest, Sha256};
    let digest = format!("{:x}", Sha256::digest(command.as_bytes()));
    ["admission", "key-ready", "create-intent"]
        .iter()
        .map(|stage| format!("_workspace-storage:{digest}:{stage}"))
        .chain(std::iter::once(command.to_owned()))
        .collect()
}
#[test]
fn all_volume_originals_are_application_owned_without_claiming_physical_cleanup() {
    use codeswitch_storage::{InventoryOwnership, InventoryResourceKind};
    let harness = Harness::new();
    let id = Uuid::new_v4();
    let command = provision(id);
    let snapshot = harness.execute(&command).unwrap();
    let store = Store::open(&harness.database, &DATABASE_KEY).unwrap();
    let key = format!("workspace.storage.volume.v1:{id}");
    let owner = InventoryOwnership {
        application: true,
        projects: vec![],
    };
    for (index, original) in volume_original_commands(&command.command_id)
        .iter()
        .enumerate()
    {
        let proof = store
            .authenticated_command_projection(&key, original)
            .unwrap()
            .unwrap();
        assert_eq!(proof.ownership, owner);
        assert_eq!(proof.result.revision, index as u64 + 1);
        let evidence = store
            .load_command_evidence(&key, original)
            .unwrap()
            .unwrap();
        assert_eq!(evidence.events.len(), 1);
        assert_eq!(
            store.event_ownership(evidence.events[0].sequence).unwrap(),
            Some(owner.clone())
        );
    }
    let project = Uuid::new_v4().to_string();
    let before = store.project_deletion_inventory(&project).unwrap();
    // A project deletion view excludes application-only resources which this
    // unrelated project does not reference. The bounded native scan includes
    // those application groups without attributing the volume to this project.
    assert!(!before.resources.iter().any(|r| {
        r.resource.kind == InventoryResourceKind::ManagedResource && r.resource.identity == key
    }));
    let mut scan = store.begin_deletion_inventory(&project).unwrap();
    let mut complete = false;
    let mut volume = None;
    for _ in 0..1000 {
        let page = scan.next_page(128).unwrap();
        for resource in page.resources {
            if resource.resource.kind == InventoryResourceKind::ManagedResource
                && resource.resource.identity == key
            {
                assert!(volume.replace(resource).is_none());
            }
        }
        if page.complete {
            complete = true;
            break;
        }
    }
    assert!(
        complete,
        "application volume inventory scan did not complete"
    );
    drop(scan);
    let volume = volume.unwrap();
    assert!(volume.referenced_by_application);
    assert!(volume.referenced_by_projects.is_empty());
    assert_eq!(volume.resource.bytes, None);
    assert!(!volume.physical_state_verified);
    assert!(!before.confirmation_available);
    assert_eq!(harness.execute(&command).unwrap(), snapshot);
    assert_eq!(store.project_deletion_inventory(&project).unwrap(), before);
    let state = harness.fake.state.lock().unwrap();
    assert_eq!(state.create_calls, 1);
    assert_eq!(state.generations, 1);
}

#[test]
fn exact_legacy_volume_receipt_recovers_without_inventory_retrofit_or_repeating_effects() {
    use codeswitch_storage::NewEvent;
    let harness = Harness::new();
    let id = Uuid::new_v4();
    let command = provision(id);
    let snapshot = harness.execute(&command).unwrap();
    let source = Store::open(&harness.database, &DATABASE_KEY).unwrap();
    let legacy = Store::open(harness._temporary.path().join("legacy.db"), &DATABASE_KEY).unwrap();
    let core = codeswitch_orchestrator::execution::ExecutionAuthority::new(&legacy)
        .begin_core("legacy-volume-core", 0)
        .unwrap()
        .session;
    let key = format!("workspace.storage.volume.v1:{id}");
    for (index, original) in volume_original_commands(&command.command_id)
        .iter()
        .enumerate()
    {
        let evidence = source
            .load_command_evidence(&key, original)
            .unwrap()
            .unwrap();
        let events = evidence
            .events
            .iter()
            .map(|event| NewEvent::new(&event.project_id, &event.kind, event.payload.clone()))
            .collect::<Vec<_>>();
        legacy
            .commit(&key, index as u64, original, &evidence.projection, &events)
            .unwrap();
    }
    let project = Uuid::new_v4().to_string();
    let before = legacy.project_deletion_inventory(&project).unwrap();
    let original = legacy
        .load_command_evidence(&key, &command.command_id)
        .unwrap()
        .unwrap();
    let inventory = legacy.project_deletion_inventory(&project).unwrap();
    let entry = inventory
        .records
        .iter()
        .find(|r| {
            r.kind == codeswitch_storage::InventoryRecordKind::Command && r.id == command.command_id
        })
        .unwrap();
    assert_eq!(entry.ownership, None);
    assert_eq!(
        entry.disposition,
        codeswitch_storage::InventoryDisposition::Unmapped
    );
    let service = WorkspaceStorageService::with_backends(
        &legacy,
        &harness.root,
        harness.fake.clone(),
        harness.fake.clone(),
    )
    .unwrap();
    assert_eq!(
        service
            .execute(&core, &command, &VolumeOperationOptions::default())
            .unwrap(),
        snapshot
    );
    assert_eq!(
        legacy
            .load_command_evidence(&key, &command.command_id)
            .unwrap()
            .unwrap(),
        original
    );
    assert_eq!(legacy.project_deletion_inventory(&project).unwrap(), before);
    let inventory = legacy.project_deletion_inventory(&project).unwrap();
    let entry = inventory
        .records
        .iter()
        .find(|r| {
            r.kind == codeswitch_storage::InventoryRecordKind::Command && r.id == command.command_id
        })
        .unwrap();
    assert_eq!(entry.ownership, None);
    assert_eq!(
        entry.disposition,
        codeswitch_storage::InventoryDisposition::Unmapped
    );
    let state = harness.fake.state.lock().unwrap();
    assert_eq!(state.create_calls, 1);
    assert_eq!(state.generations, 1);
}
