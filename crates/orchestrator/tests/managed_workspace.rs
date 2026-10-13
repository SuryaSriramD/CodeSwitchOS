use codeswitch_orchestrator::{managed_workspace::*, workspace_storage::*, Actor, Error};
use codeswitch_storage::Store;
use codeswitch_workspace::{
    capture, materialize, reopen_baseline, Snapshot, SnapshotLimits, VolumeLifecycleState,
    VolumeOperationOptions, VolumeReconciliation, VolumeStatus,
};
use std::{
    collections::HashMap,
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use uuid::Uuid;
use zeroize::Zeroizing;
const DATABASE_KEY: [u8; 32] = [9; 32];
const VOLUME_KEY: [u8; 32] = [4; 32];
type Result<T> = codeswitch_orchestrator::Result<T>;
#[derive(Default)]
struct State {
    keys: HashMap<String, [u8; 32]>,
    key_creations: usize,
    key_reads: Vec<bool>,
    volumes: HashMap<Uuid, VolumeStatus>,
    mounted: bool,
    held: bool,
    unlock_calls: usize,
    observation_calls: usize,
    unlock_fault: u8,
    mount_intent_seen: bool,
    repository_fault: u8,
    repository_intent_seen: bool,
    watched_repository: Option<Uuid>,
}
#[derive(Clone)]
struct Fake {
    state: Arc<Mutex<State>>,
    database: PathBuf,
}
impl WorkspaceKeyVault for Fake {
    fn volume_key(
        &self,
        service: &str,
        account: &str,
        create: bool,
    ) -> std::result::Result<Zeroizing<[u8; 32]>, KeyVaultFailure> {
        assert_eq!(service, VOLUME_KEYCHAIN_SERVICE);
        let mut state = self.state.lock().unwrap();
        state.key_reads.push(create);
        if !state.keys.contains_key(account) {
            if !create {
                return Err(KeyVaultFailure::Missing);
            }
            state.key_creations += 1;
            state.keys.insert(account.into(), VOLUME_KEY);
        }
        Ok(Zeroizing::new(state.keys[account]))
    }
}
impl WorkspaceVolumeBackend for Fake {
    fn inspect_slot(
        &self,
        _: &Path,
        id: Uuid,
    ) -> std::result::Result<VolumeSlot, VolumeBackendFailure> {
        Ok(self
            .state
            .lock()
            .unwrap()
            .volumes
            .get(&id)
            .cloned()
            .map_or(VolumeSlot::Vacant, VolumeSlot::Owned))
    }
    fn create(
        &self,
        root: &Path,
        id: Uuid,
        _: u64,
        key: &[u8; 32],
        _: &VolumeOperationOptions,
    ) -> std::result::Result<VolumeStatus, VolumeBackendFailure> {
        assert_eq!(key, &VOLUME_KEY);
        let status = VolumeStatus {
            id,
            state: VolumeLifecycleState::Detached,
            pending_operation: None,
            operation_id: None,
            volume_uuid: Some(Uuid::new_v4().to_string()),
        };
        fs::create_dir_all(root.join(id.to_string()).join("mounted")).unwrap();
        fs::set_permissions(
            root.join(id.to_string()).join("mounted"),
            fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        self.state
            .lock()
            .unwrap()
            .volumes
            .insert(id, status.clone());
        Ok(status)
    }
    fn reconcile(
        &self,
        _: &Path,
        id: Uuid,
        _: &VolumeOperationOptions,
    ) -> std::result::Result<VolumeReconciliation, VolumeBackendFailure> {
        Ok(VolumeReconciliation {
            status: self.state.lock().unwrap().volumes[&id].clone(),
            settled: true,
        })
    }
}
impl Fake {
    fn hold(&self, root: &Path, id: Uuid) -> Result<FakeMount> {
        let mut state = self.state.lock().unwrap();
        if state.held {
            return Err(Error::InvalidState("fixture volume lease is held".into()));
        }
        state.held = true;
        Ok(FakeMount {
            fake: self.clone(),
            root: root
                .join(id.to_string())
                .join("mounted")
                .canonicalize()
                .unwrap(),
            uuid: state.volumes[&id].volume_uuid.clone().unwrap(),
        })
    }
}
impl WorkspaceMountBackend for Fake {
    type Mount = FakeMount;
    fn unlock(
        &self,
        root: &Path,
        id: Uuid,
        key: &[u8; 32],
        _: &VolumeOperationOptions,
    ) -> Result<FakeMount> {
        assert_eq!(key, &VOLUME_KEY);
        let store = Store::open(&self.database, &DATABASE_KEY).unwrap();
        let record = store
            .load_projection(&format!("workspace.managed.mount.v1:{id}"))
            .unwrap()
            .unwrap();
        assert_eq!(record.value["snapshot"]["phase"], "intent");
        let fault = {
            let mut state = self.state.lock().unwrap();
            state.mount_intent_seen = true;
            state.unlock_calls += 1;
            let fault = state.unlock_fault;
            state.unlock_fault = 0;
            if fault != 1 {
                state.mounted = true;
            }
            fault
        };
        if fault != 0 {
            return Err(Error::InvalidState("synthetic unlock interruption".into()));
        }
        self.hold(root, id)
    }
    fn observe(
        &self,
        root: &Path,
        id: Uuid,
        _: &VolumeOperationOptions,
    ) -> Result<Option<FakeMount>> {
        let mounted = {
            let mut state = self.state.lock().unwrap();
            state.observation_calls += 1;
            state.mounted
        };
        if mounted {
            self.hold(root, id).map(Some)
        } else {
            Ok(None)
        }
    }
}
struct FakeMount {
    fake: Fake,
    root: PathBuf,
    uuid: String,
}
impl HeldWorkspaceMount for FakeMount {
    fn mount_path(&self) -> &Path {
        &self.root
    }
    fn volume_uuid(&self) -> &str {
        &self.uuid
    }
    fn verify(&self, _: &VolumeOperationOptions) -> Result<()> {
        let mut state = self.fake.state.lock().unwrap();
        if !state.mounted || !state.held {
            return Err(Error::InvalidState("fixture mount disappeared".into()));
        }
        if let Some(id) = state.watched_repository {
            let store = Store::open(&self.fake.database, &DATABASE_KEY).unwrap();
            if let Some(record) = store
                .load_projection(&format!("workspace.managed.repository.v1:{id}"))
                .unwrap()
            {
                if record.value["snapshot"]["phase"] == "materializationIntent" {
                    state.repository_intent_seen = true;
                    let exists = self.root.join(format!("workspace-{id}")).exists();
                    if (state.repository_fault == 1 && !exists)
                        || (state.repository_fault == 2 && exists)
                    {
                        state.repository_fault = 0;
                        return Err(Error::InvalidState(
                            "synthetic materialization interruption".into(),
                        ));
                    }
                }
            }
        }
        Ok(())
    }
    fn verify_local_identity(&self) -> Result<()> {
        let state = self.fake.state.lock().unwrap();
        if !state.mounted || !state.held {
            return Err(Error::InvalidState("fixture mount disappeared".into()));
        }
        Ok(())
    }
}
impl Drop for FakeMount {
    fn drop(&mut self) {
        self.fake.state.lock().unwrap().held = false;
    }
}
struct Harness {
    _temp: tempfile::TempDir,
    database: PathBuf,
    session: codeswitch_orchestrator::execution::CoreSession,
    root: PathBuf,
    fake: Fake,
    volume_id: Uuid,
    enrollment: WorkspaceStorageSnapshot,
    capture: Snapshot,
}
impl Harness {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let database = temp.path().join("store.db");
        let store = Store::open(&database, &DATABASE_KEY).unwrap();
        let session = codeswitch_orchestrator::execution::ExecutionAuthority::new(&store)
            .begin_core("fixture-core", 0)
            .unwrap()
            .session;
        let fake = Fake {
            state: Arc::new(Mutex::new(State::default())),
            database: database.clone(),
        };
        let root = temp.path().join("owned");
        let volume_id = Uuid::new_v4();
        let enrollment =
            WorkspaceStorageService::with_backends(&store, &root, fake.clone(), fake.clone())
                .unwrap()
                .execute(
                    &session,
                    &WorkspaceStorageCommand {
                        command_id: Uuid::new_v4().to_string(),
                        expected_revision: 0,
                        actor: Actor::User,
                        operation: WorkspaceStorageOperation::Provision {
                            volume_id,
                            size_mib: 256,
                        },
                    },
                    &VolumeOperationOptions::default(),
                )
                .unwrap();
        let source = temp.path().join("source");
        git2::Repository::init(&source).unwrap();
        fs::create_dir(source.join("nested")).unwrap();
        fs::write(source.join("main.txt"), "captured content\n").unwrap();
        fs::write(source.join("nested/worker.txt"), "same source\n").unwrap();
        let capture = capture(
            &source,
            &["main.txt".into(), "nested/worker.txt".into()],
            SnapshotLimits::default(),
        )
        .unwrap();
        Self {
            _temp: temp,
            database,
            session,
            root,
            fake,
            volume_id,
            enrollment,
            capture,
        }
    }
    fn store(&self) -> Store {
        Store::open(&self.database, &DATABASE_KEY).unwrap()
    }
    fn service<'a>(&self, store: &'a Store) -> ManagedWorkspaceService<'a, Fake, Fake> {
        ManagedWorkspaceService::with_backends(
            store,
            &self.root,
            self.fake.clone(),
            self.fake.clone(),
        )
        .unwrap()
    }
    fn unlock(&self) -> MountCommand {
        MountCommand {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: 0,
            actor: Actor::User,
            volume_id: self.volume_id,
            enrollment_revision: self.enrollment.revision,
            operation: MountOperation::Unlock,
        }
    }
    fn create(&self, kind: WorkspaceKind) -> PrepareWorkspaceCommand {
        PrepareWorkspaceCommand {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: 0,
            actor: Actor::User,
            binding: WorkspaceBinding {
                workspace_id: Uuid::new_v4(),
                project_id: "cd1c24bf-77ef-4a76-b26d-d89b8d01fa6e".into(),
                assignment_id: (kind == WorkspaceKind::Worker).then(|| Uuid::new_v4().to_string()),
                kind,
            },
            operation: PrepareOperation::Create,
        }
    }
}
fn options() -> VolumeOperationOptions {
    VolumeOperationOptions::default()
}
fn recover_mount(original: &MountCommand, current: &MountSnapshot) -> MountCommand {
    MountCommand {
        command_id: Uuid::new_v4().to_string(),
        expected_revision: current.revision,
        operation: MountOperation::Recover,
        ..original.clone()
    }
}
fn recover_repo(
    original: &PrepareWorkspaceCommand,
    current: &ManagedWorkspaceSnapshot,
) -> PrepareWorkspaceCommand {
    PrepareWorkspaceCommand {
        command_id: Uuid::new_v4().to_string(),
        expected_revision: current.revision,
        operation: PrepareOperation::Recover,
        ..original.clone()
    }
}

#[test]
fn mounted_handle_creates_independent_repositories_from_one_captured_baseline() {
    let harness = Harness::new();
    let store = harness.store();
    let service = harness.service(&store);
    let mounted = service
        .mount(&harness.session, &harness.unlock(), &options())
        .unwrap();
    assert_eq!(mounted.snapshot.phase, MountPhase::ObservedMounted);
    assert!(!mounted.snapshot.execution_eligible);
    let volume = mounted.volume.unwrap();
    let a = volume
        .prepare(
            &harness.session,
            &harness.create(WorkspaceKind::Worker),
            &harness.capture,
            &options(),
        )
        .unwrap();
    let b = volume
        .prepare(
            &harness.session,
            &harness.create(WorkspaceKind::Worker),
            &harness.capture,
            &options(),
        )
        .unwrap();
    let integration = volume
        .prepare(
            &harness.session,
            &harness.create(WorkspaceKind::Integration),
            &harness.capture,
            &options(),
        )
        .unwrap();
    let a = a.workspace.unwrap();
    let b = b.workspace.unwrap();
    assert!(!a.snapshot().execution_eligible);
    assert_eq!(a.snapshot().snapshot_id, b.snapshot().snapshot_id);
    assert_eq!(
        a.snapshot().repository.as_ref().unwrap().baseline_commit,
        integration
            .snapshot
            .repository
            .as_ref()
            .unwrap()
            .baseline_commit
    );
    assert_ne!(
        fs::metadata(a.root().join(".git/index")).unwrap().ino(),
        fs::metadata(b.root().join(".git/index")).unwrap().ino()
    );
    let a_repo = git2::Repository::open(a.root()).unwrap();
    let b_repo = git2::Repository::open(b.root()).unwrap();
    assert_ne!(a_repo.path(), b_repo.path());
    fs::write(a.root().join("main.txt"), "worker result").unwrap();
    assert_eq!(
        fs::read_to_string(b.root().join("main.txt")).unwrap(),
        "captured content\n"
    );
    assert!(harness.capture.verify_source().unwrap().is_clean());
    a.verify_identity(&options()).unwrap();
    let state = harness.fake.state.lock().unwrap();
    assert!(state.mount_intent_seen);
    assert_eq!(state.key_creations, 1);
    assert!(state.key_reads.iter().skip(1).all(|create| !create));
}

#[test]
fn completed_receipts_reopen_actual_baseline_without_repeating_effects_or_replacing_identity() {
    let harness = Harness::new();
    let mount_command = harness.unlock();
    let create = harness.create(WorkspaceKind::Worker);
    let (root, first) = {
        let store = harness.store();
        let service = harness.service(&store);
        let volume = service
            .mount(&harness.session, &mount_command, &options())
            .unwrap()
            .volume
            .unwrap();
        let result = volume
            .prepare(&harness.session, &create, &harness.capture, &options())
            .unwrap();
        (
            result.workspace.unwrap().root().to_path_buf(),
            result.snapshot,
        )
    };
    let before = fs::metadata(&root).unwrap().ino();
    let store = harness.store();
    let service = harness.service(&store);
    let volume = service
        .mount(&harness.session, &mount_command, &options())
        .unwrap()
        .volume
        .unwrap();
    let replay = volume
        .prepare(&harness.session, &create, &harness.capture, &options())
        .unwrap();
    assert_eq!(replay.snapshot.revision, first.revision);
    assert_eq!(fs::metadata(&root).unwrap().ino(), before);
    assert_eq!(harness.fake.state.lock().unwrap().unlock_calls, 1);
    let mut changed = create.clone();
    changed.binding.assignment_id = Some("other-assignment".into());
    assert!(volume
        .prepare(&harness.session, &changed, &harness.capture, &options())
        .is_err());
    drop(replay);
    fs::write(root.join("main.txt"), "external edit").unwrap();
    assert!(volume
        .prepare(&harness.session, &create, &harness.capture, &options())
        .is_err());
    fs::write(root.join("main.txt"), "captured content\n").unwrap();
    let moved = root.with_extension("preserved");
    fs::rename(&root, &moved).unwrap();
    materialize(&harness.capture, &root).unwrap();
    assert!(volume
        .prepare(&harness.session, &create, &harness.capture, &options())
        .is_err());
    assert!(moved.exists());
}

#[test]
fn uncertain_mount_recovery_observes_once_but_absence_cannot_prove_helper_quiescence() {
    for fault in [1, 2] {
        let harness = Harness::new();
        let store = harness.store();
        let service = harness.service(&store);
        let command = harness.unlock();
        harness.fake.state.lock().unwrap().unlock_fault = fault;
        assert!(service
            .mount(&harness.session, &command, &options())
            .is_err());
        let intent = service.snapshot(harness.volume_id).unwrap().unwrap();
        assert_eq!(intent.phase, MountPhase::Intent);
        let recovery = recover_mount(&command, &intent);
        let recovered = service
            .mount(&harness.session, &recovery, &options())
            .unwrap();
        assert_eq!(harness.fake.state.lock().unwrap().unlock_calls, 1);
        assert!(service
            .mount(&harness.session, &command, &options())
            .is_err());
        if fault == 1 {
            assert!(recovered.volume.is_none());
            assert_eq!(recovered.snapshot.phase, MountPhase::ObservedDetached);
            let fresh = MountCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: recovered.snapshot.revision,
                ..command
            };
            assert!(service.mount(&harness.session, &fresh, &options()).is_err());
            assert_eq!(harness.fake.state.lock().unwrap().unlock_calls, 1);
        } else {
            assert!(recovered.volume.is_some());
        }
    }
}

#[test]
fn mount_rejects_missing_or_changed_enrolled_key_and_untrusted_authority_before_unlock() {
    for missing in [true, false] {
        let harness = Harness::new();
        let store = harness.store();
        let service = harness.service(&store);
        if missing {
            harness.fake.state.lock().unwrap().keys.clear();
        } else {
            harness
                .fake
                .state
                .lock()
                .unwrap()
                .keys
                .insert(volume_key_account(harness.volume_id), [8; 32]);
        }
        assert!(service
            .mount(&harness.session, &harness.unlock(), &options())
            .is_err());
        assert!(service.snapshot(harness.volume_id).unwrap().is_none());
        let state = harness.fake.state.lock().unwrap();
        assert_eq!(state.unlock_calls, 0);
        assert_eq!(state.key_creations, 1);
    }
    let harness = Harness::new();
    let store = harness.store();
    let service = harness.service(&store);
    let mut command = harness.unlock();
    command.actor = Actor::Supervisor {
        team_id: "fixture".into(),
        generation: 1,
    };
    let before = harness.fake.state.lock().unwrap().key_reads.len();
    assert!(matches!(
        service.mount(&harness.session, &command, &options()),
        Err(Error::Permission(_))
    ));
    assert_eq!(harness.fake.state.lock().unwrap().key_reads.len(), before);
}

#[test]
fn interrupted_materialization_observes_baseline_or_absence_without_replay_or_early_unfencing() {
    for fault in [1, 2] {
        let harness = Harness::new();
        let store = harness.store();
        let service = harness.service(&store);
        let volume = service
            .mount(&harness.session, &harness.unlock(), &options())
            .unwrap()
            .volume
            .unwrap();
        let command = harness.create(WorkspaceKind::Worker);
        {
            let mut state = harness.fake.state.lock().unwrap();
            state.watched_repository = Some(command.binding.workspace_id);
            state.repository_fault = fault;
        }
        assert!(volume
            .prepare(&harness.session, &command, &harness.capture, &options())
            .is_err());
        let pending = volume
            .workspace_snapshot(command.binding.workspace_id)
            .unwrap()
            .unwrap();
        assert_eq!(pending.phase, WorkspacePhase::MaterializationIntent);
        assert!(harness.fake.state.lock().unwrap().repository_intent_seen);
        let inode = fs::metadata(&pending.root)
            .ok()
            .map(|metadata| metadata.ino());
        let recovery = recover_repo(&command, &pending);
        let recovered = volume
            .prepare(&harness.session, &recovery, &harness.capture, &options())
            .unwrap();
        if fault == 2 {
            assert_eq!(recovered.snapshot.phase, WorkspacePhase::VerifiedBaseline);
            assert_eq!(fs::metadata(&pending.root).unwrap().ino(), inode.unwrap());
        } else {
            assert_eq!(recovered.snapshot.phase, WorkspacePhase::ObservedAbsent);
            assert!(recovered.workspace.is_none());
            assert!(!pending.root.exists());
            let fresh = PrepareWorkspaceCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: recovered.snapshot.revision,
                ..command.clone()
            };
            assert!(volume
                .prepare(&harness.session, &fresh, &harness.capture, &options())
                .is_err());
            assert!(volume
                .prepare(&harness.session, &command, &harness.capture, &options())
                .is_err());
        }
    }
}

#[test]
fn occupied_paths_wrong_snapshot_and_directory_replacement_never_overwrite_output() {
    // Each independent corruption needs its own lifecycle: a failed operation
    // intentionally leaves a fence and must not hide the next validation.
    for attack in ["occupied", "snapshot", "directory"] {
        let harness = Harness::new();
        let store = harness.store();
        let service = harness.service(&store);
        let volume = service
            .mount(&harness.session, &harness.unlock(), &options())
            .unwrap()
            .volume
            .unwrap();
        let command = harness.create(WorkspaceKind::Worker);
        let mounted_root = harness
            .root
            .join(harness.volume_id.to_string())
            .join("mounted");
        if attack == "occupied" {
            let path = mounted_root.join(format!("workspace-{}", command.binding.workspace_id));
            fs::create_dir(&path).unwrap();
            fs::write(path.join("keep"), "unrelated").unwrap();
            assert!(volume
                .prepare(&harness.session, &command, &harness.capture, &options())
                .is_err());
            assert_eq!(fs::read_to_string(path.join("keep")).unwrap(), "unrelated");
            assert!(volume
                .workspace_snapshot(command.binding.workspace_id)
                .unwrap()
                .is_none());
        } else if attack == "snapshot" {
            let ready = volume
                .prepare(&harness.session, &command, &harness.capture, &options())
                .unwrap();
            let mut serialized = serde_json::to_value(&harness.capture).unwrap();
            serialized["source_root"] = serde_json::json!("/another/source");
            let another: Snapshot = serde_json::from_value(serialized).unwrap();
            assert!(volume
                .prepare(
                    &harness.session,
                    &recover_repo(&command, &ready.snapshot),
                    &another,
                    &options()
                )
                .is_err());
            assert_eq!(
                fs::read_to_string(ready.snapshot.root.join("main.txt")).unwrap(),
                "captured content\n"
            );
        } else {
            fs::rename(&mounted_root, mounted_root.with_extension("saved")).unwrap();
            fs::create_dir(&mounted_root).unwrap();
            fs::set_permissions(&mounted_root, fs::Permissions::from_mode(0o700)).unwrap();
            assert!(volume
                .prepare(&harness.session, &command, &harness.capture, &options())
                .is_err());
            assert!(mounted_root.with_extension("saved").exists());
        }
    }
}

#[test]
fn read_only_baseline_reopen_rejects_git_redirects_hardlinks_index_and_extra_files() {
    let harness = Harness::new();
    for attack in ["alternate", "index", "extra", "hardlink", "symlink"] {
        let destination = harness._temp.path().join(format!("repo-{attack}"));
        materialize(&harness.capture, &destination).unwrap();
        reopen_baseline(&harness.capture, &destination).unwrap();
        match attack {
            "alternate" => {
                fs::create_dir_all(destination.join(".git/objects/info")).unwrap();
                fs::write(
                    destination.join(".git/objects/info/alternates"),
                    "/outside\n",
                )
                .unwrap();
            }
            "index" => {
                let mut index = git2::Index::open(&destination.join(".git/index")).unwrap();
                index.clear().unwrap();
                index.write().unwrap();
            }
            "extra" => fs::write(destination.join("extra.txt"), "extra").unwrap(),
            "hardlink" => {
                let old = destination.join("main.txt");
                let copy = harness._temp.path().join("linked-copy");
                fs::rename(&old, &copy).unwrap();
                fs::hard_link(copy, old).unwrap();
            }
            "symlink" => {
                fs::remove_file(destination.join("main.txt")).unwrap();
                std::os::unix::fs::symlink("/etc/passwd", destination.join("main.txt")).unwrap();
            }
            _ => unreachable!(),
        }
        assert!(
            reopen_baseline(&harness.capture, &destination).is_err(),
            "accepted {attack}"
        );
    }
}

#[test]
fn old_mount_receipt_cannot_bypass_missing_key_or_changed_volume_identity() {
    for missing_key in [true, false] {
        let harness = Harness::new();
        let store = harness.store();
        let service = harness.service(&store);
        let command = harness.unlock();
        let first = service
            .mount(&harness.session, &command, &options())
            .unwrap();
        drop(first);
        if missing_key {
            harness.fake.state.lock().unwrap().keys.clear();
            assert!(service
                .mount(&harness.session, &command, &options())
                .is_err());
            assert_eq!(harness.fake.state.lock().unwrap().observation_calls, 0);
            assert_eq!(
                service.snapshot(harness.volume_id).unwrap().unwrap().phase,
                MountPhase::ObservedMounted
            );
        } else {
            harness
                .fake
                .state
                .lock()
                .unwrap()
                .volumes
                .get_mut(&harness.volume_id)
                .unwrap()
                .volume_uuid = Some(Uuid::new_v4().to_string());
            assert!(service
                .mount(&harness.session, &command, &options())
                .is_err());
            assert_eq!(
                service.snapshot(harness.volume_id).unwrap().unwrap().phase,
                MountPhase::ObservedMounted
            );
        }
        assert!(!harness.fake.state.lock().unwrap().held);
        assert_eq!(harness.fake.state.lock().unwrap().unlock_calls, 1);
    }
}

#[test]
fn competing_store_handles_admit_only_one_mount_command() {
    let harness = Harness::new();
    let barrier = std::sync::Barrier::new(2);
    let first = harness.unlock();
    let second = harness.unlock();
    let results = std::thread::scope(|scope| {
        let execute = |command: &MountCommand| {
            let store = harness.store();
            let service = harness.service(&store);
            barrier.wait();
            service
                .mount(&harness.session, command, &options())
                .map(|result| result.snapshot)
        };
        let a = scope.spawn(move || execute(&first));
        let b = scope.spawn(move || execute(&second));
        (a.join().unwrap(), b.join().unwrap())
    });
    assert!(matches!(
        (&results.0, &results.1),
        (Ok(_), Err(Error::StaleRevision { .. })) | (Err(Error::StaleRevision { .. }), Ok(_))
    ));
    assert_eq!(harness.fake.state.lock().unwrap().unlock_calls, 1);
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "Creates and mounts one app-owned 256 MiB encrypted APFS image with a synthetic in-memory key; never accesses Keychain"]
fn native_managed_apfs_repositories_roundtrip() {
    use codeswitch_workspace::WorkspaceVolume;
    use std::io::Read;
    struct SyntheticKeys {
        id: Uuid,
        key: Zeroizing<[u8; 32]>,
    }
    impl WorkspaceKeyVault for &SyntheticKeys {
        fn volume_key(
            &self,
            service: &str,
            account: &str,
            _: bool,
        ) -> std::result::Result<Zeroizing<[u8; 32]>, KeyVaultFailure> {
            if service != VOLUME_KEYCHAIN_SERVICE || account != volume_key_account(self.id) {
                return Err(KeyVaultFailure::Unavailable);
            }
            Ok(Zeroizing::new(*self.key))
        }
    }
    // Never let TempDir recursively clean a path that might still hold a mounted filesystem.
    let fixture = tempfile::Builder::new()
        .prefix("codeswitch-managed-apfs-")
        .tempdir()
        .unwrap()
        .keep();
    fs::set_permissions(&fixture, fs::Permissions::from_mode(0o700)).unwrap();
    let id = Uuid::new_v4();
    eprintln!(
        "Managed APFS fixture root={} volume={id}",
        fixture.display()
    );
    let mut random_key = Zeroizing::new([0u8; 32]);
    fs::File::open("/dev/urandom")
        .unwrap()
        .read_exact(random_key.as_mut())
        .unwrap();
    let keys = SyntheticKeys {
        id,
        key: random_key,
    };
    let store_path = fixture.join("fixture.db");
    let root = fixture.join("owned-volumes");
    let source = fixture.join("source");
    git2::Repository::init(&source).unwrap();
    fs::write(
        source.join("source.txt"),
        "synthetic native managed workspace\n",
    )
    .unwrap();
    let captured = capture(&source, &["source.txt".into()], SnapshotLimits::default()).unwrap();
    let store = Store::open(&store_path, &DATABASE_KEY).unwrap();
    let session = codeswitch_orchestrator::execution::ExecutionAuthority::new(&store)
        .begin_core("fixture-core", 0)
        .unwrap()
        .session;
    let enrollment =
        WorkspaceStorageService::with_backends(&store, &root, &keys, ApfsWorkspaceVolumeBackend)
            .unwrap()
            .execute(
                &session,
                &WorkspaceStorageCommand {
                    command_id: Uuid::new_v4().to_string(),
                    expected_revision: 0,
                    actor: Actor::User,
                    operation: WorkspaceStorageOperation::Provision {
                        volume_id: id,
                        size_mib: 256,
                    },
                },
                &options(),
            )
            .unwrap();
    assert_eq!(enrollment.phase, WorkspaceStoragePhase::Ready);
    let command = MountCommand {
        command_id: Uuid::new_v4().to_string(),
        expected_revision: 0,
        actor: Actor::User,
        volume_id: id,
        enrollment_revision: enrollment.revision,
        operation: MountOperation::Unlock,
    };
    let prepare = |kind| PrepareWorkspaceCommand {
        command_id: Uuid::new_v4().to_string(),
        expected_revision: 0,
        actor: Actor::User,
        binding: WorkspaceBinding {
            workspace_id: Uuid::new_v4(),
            project_id: "4f62d595-26f9-41d3-819c-1d9723dc60cf".into(),
            assignment_id: (kind == WorkspaceKind::Worker).then(|| Uuid::new_v4().to_string()),
            kind,
        },
        operation: PrepareOperation::Create,
    };
    let worker_a = prepare(WorkspaceKind::Worker);
    let worker_b = prepare(WorkspaceKind::Worker);
    let integration = prepare(WorkspaceKind::Integration);
    let (mounted_path, volume_uuid, worker_path, worker_inode) = {
        let service =
            ManagedWorkspaceService::with_backends(&store, &root, &keys, ApfsWorkspaceMountBackend)
                .unwrap();
        let result = service.mount(&session, &command, &options()).unwrap();
        let mounted_path = result.snapshot.mount_path.clone().unwrap();
        let volume_uuid = result.snapshot.volume_uuid.clone().unwrap();
        let volume = result.volume.unwrap();
        let a = volume
            .prepare(&session, &worker_a, &captured, &options())
            .unwrap();
        let b = volume
            .prepare(&session, &worker_b, &captured, &options())
            .unwrap();
        let combined = volume
            .prepare(&session, &integration, &captured, &options())
            .unwrap();
        assert_eq!(
            a.snapshot.repository.as_ref().unwrap().baseline_commit,
            b.snapshot.repository.as_ref().unwrap().baseline_commit
        );
        assert_eq!(a.snapshot.snapshot_id, combined.snapshot.snapshot_id);
        let a = a.workspace.unwrap();
        let b = b.workspace.unwrap();
        a.verify_identity(&options()).unwrap();
        b.verify_identity(&options()).unwrap();
        let inode = fs::metadata(a.root()).unwrap().ino();
        assert_ne!(inode, fs::metadata(b.root()).unwrap().ino());
        assert_ne!(
            fs::metadata(a.root().join(".git/index")).unwrap().ino(),
            fs::metadata(b.root().join(".git/index")).unwrap().ino()
        );
        assert!(captured.verify_source().unwrap().is_clean());
        (mounted_path, volume_uuid, a.root().to_path_buf(), inode)
    };
    drop(store);
    // Reopen the encrypted database and acquire a new live volume handle without repeating attach.
    let store = Store::open(&store_path, &DATABASE_KEY).unwrap();
    {
        let service =
            ManagedWorkspaceService::with_backends(&store, &root, &keys, ApfsWorkspaceMountBackend)
                .unwrap();
        let result = service.mount(&session, &command, &options()).unwrap();
        assert_eq!(result.snapshot.mount_path.as_ref(), Some(&mounted_path));
        assert_eq!(
            result.snapshot.volume_uuid.as_deref(),
            Some(volume_uuid.as_str())
        );
        let mount_revision = result.snapshot.revision;
        let volume = result.volume.unwrap();
        let reopened = volume
            .prepare(&session, &worker_a, &captured, &options())
            .unwrap();
        let reopened = reopened.workspace.unwrap();
        assert_eq!(reopened.root(), worker_path);
        assert_eq!(fs::metadata(reopened.root()).unwrap().ino(), worker_inode);
        reopened.verify_identity(&options()).unwrap();
        drop(reopened);
        let detach = DetachWorkspaceCommand {
            command_id: Uuid::new_v4().to_string(),
            volume_id: id,
            expected_mount_revision: mount_revision,
            expected_lifecycle_revision:
                codeswitch_orchestrator::workspace_lifecycle::WorkspaceLifecycleService::new(&store)
                    .snapshot()
                    .unwrap()
                    .revision,
        };
        let receipt = volume.detach(&session, &detach, &options()).unwrap();
        assert!(receipt.lifecycle_settled);
        assert_eq!(receipt.record.phase, ManagedDetachPhase::ObservedDetached);
        assert!(!receipt.record.execution_available);
        let historical = managed_detach_receipt(&store, &session, &detach)
            .unwrap()
            .unwrap();
        assert!(historical.duplicate && historical.lifecycle_settled);
        assert_eq!(historical.record.command_id, receipt.record.command_id);
    }
    // The core's consuming detach recorded intent and completion around the
    // actual native non-force operation. No provider process was launched.
    let observed = WorkspaceVolume::reconcile(&root, id).unwrap();
    assert!(observed.settled);
    assert_eq!(observed.status.state, VolumeLifecycleState::Detached);
    assert!(!worker_path.exists());
    eprintln!("Managed APFS fixture passed: SQLCipher enrollment, synthetic dedicated key, native encrypted mount, three independent repositories, exact baseline reopen, stable path/UUID/inode, journaled consuming non-force detach and authenticated historical receipt. Retained detached fixture: {}", fixture.display());
}

#[test]
fn changed_enrollment_revision_fences_existing_handles_before_repository_effects() {
    let harness = Harness::new();
    let store = harness.store();
    let service = harness.service(&store);
    let volume = service
        .mount(&harness.session, &harness.unlock(), &options())
        .unwrap()
        .volume
        .unwrap();
    let prepared = volume
        .prepare(
            &harness.session,
            &harness.create(WorkspaceKind::Worker),
            &harness.capture,
            &options(),
        )
        .unwrap()
        .workspace
        .unwrap();
    let key = format!("workspace.storage.volume.v1:{}", harness.volume_id);
    let before = store.load_projection(&key).unwrap().unwrap();
    let mut changed = before.value;
    changed["snapshot"]["revision"] = serde_json::json!(before.revision + 1);
    store
        .commit(
            &key,
            before.revision,
            &Uuid::new_v4().to_string(),
            &changed,
            &[codeswitch_storage::NewEvent::new(
                "fixture",
                "fixture.enrollmentChanged",
                serde_json::json!({}),
            )],
        )
        .unwrap();
    assert!(prepared.verify_identity(&options()).is_err());
    let command = harness.create(WorkspaceKind::Worker);
    assert!(volume
        .prepare(&harness.session, &command, &harness.capture, &options())
        .is_err());
    assert!(volume
        .workspace_snapshot(command.binding.workspace_id)
        .unwrap()
        .is_none());
}
