//! Real encrypted data recovery with actual capture/archive and lifecycle services.
//! Synthetic bookkeeping never launches a provider, runner, mount or Keychain call.
use codeswitch_orchestrator::{
    capture_archive::{CaptureReceipt, CaptureRequest},
    execution::{
        ActionKind, ConnectionBinding, CoreSession, ExecutionActionState, ExecutionAuthority,
        ExecutionCommand, ExecutionOperation, ExecutionSnapshot, LeaseState, RunBindings,
    },
    service::CoordinatorService,
    Actor, Command, Operation,
};
use codeswitch_providers::ProviderKind;
use codeswitch_storage::{
    inspect_backup, restore_backup_to_new, BackupOptions, BackupSummary, BlobRef, BlobStore,
    OfflineBackupSource, OutboxRecord, Store,
};
use codeswitch_workspace::SnapshotLimits;
use std::{
    fs::{self, File, OpenOptions},
    os::{
        fd::AsRawFd,
        unix::fs::{OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};
use uuid::Uuid;

const KEY: [u8; 32] = [83; 32];
const ORIGINAL: &[u8] = b"Original API contract\r\nUnicode: \xce\xbb\n";

fn private_directory(path: &Path) {
    fs::create_dir(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

// Same kernel lock as the desktop, acquired on a fresh file description.
fn application_lock(root: &Path) -> File {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(root.join("application.lock"))
        .unwrap();
    assert_eq!(
        unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    file
}

fn execute_bookkeeping(
    authority: &ExecutionAuthority<'_>,
    session: &CoreSession,
    operation: ExecutionOperation,
) -> ExecutionSnapshot {
    authority
        .execute(
            session,
            &ExecutionCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: authority.snapshot().unwrap().revision,
                operation,
            },
        )
        .unwrap()
        .snapshot
}

struct Fixture {
    _temporary: tempfile::TempDir,
    base: PathBuf,
    app: PathBuf,
    repository: PathBuf,
    workspace: PathBuf,
    create: Command,
    created: serde_json::Value,
    session: CoreSession,
    capture: CaptureReceipt,
    request: CaptureRequest,
    orphan: BlobRef,
    execution: ExecutionSnapshot,
    outbox: Vec<OutboxRecord>,
    app_snapshot: serde_json::Value,
    search: serde_json::Value,
    run: Uuid,
    action: Uuid,
}

impl Fixture {
    fn new() -> Self {
        let temporary = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let base = temporary.path().canonicalize().unwrap();
        let app = base.join("application");
        private_directory(&app);
        let repository = base.join("original-repository");
        git2::Repository::init(&repository).unwrap();
        fs::write(repository.join("contract.txt"), ORIGINAL).unwrap();
        let workspace = base.join("reserved-workspace");
        private_directory(&workspace);
        let lock = application_lock(&app);
        let service = CoordinatorService::new(Store::open(app.join("projects.db"), &KEY).unwrap());
        let create = Command {
            command_id: "backup-project-original-command".into(),
            expected_revision: 0,
            actor: Actor::User,
            operation: Operation::CreateProject {
                name: "Backup recovery fixture".into(),
                root_path: repository.to_str().unwrap().into(),
            },
        };
        let created = service.execute(create.clone()).unwrap();
        let project = Uuid::parse_str(&created.project.as_ref().unwrap().id).unwrap();
        let created = serde_json::to_value(created).unwrap();
        let session = service.begin_execution_lifecycle().unwrap();
        let blobs = BlobStore::open(app.join("blobs"), &KEY).unwrap();
        let request = CaptureRequest {
            command_id: "backup-original-capture".into(),
            expected_project_id: project,
            expected_selection_revision: 0,
            selected_paths: vec!["contract.txt".into()],
            limits: SnapshotLimits::default(),
        };
        let published = service
            .capture_archives()
            .prepare(&session, &request)
            .unwrap()
            .publish(&blobs)
            .unwrap();
        let capture = service
            .capture_archives()
            .commit(&session, &published)
            .unwrap();
        let orphan = blobs
            .put(b"Unindexed but valid encrypted artifact")
            .unwrap();
        let store = Store::open(app.join("projects.db"), &KEY).unwrap();
        let authority = ExecutionAuthority::new(&store);
        let run = Uuid::new_v4();
        let action = Uuid::new_v4();
        let reserved = execute_bookkeeping(
            &authority,
            &session,
            ExecutionOperation::ReserveWriter {
                run_id: run,
                root: workspace.clone(),
                bindings: RunBindings {
                    assignment_id: Uuid::new_v4(),
                    assignment_generation: 1,
                    connection: ConnectionBinding {
                        id: Uuid::new_v4(),
                        generation: 1,
                        provider: ProviderKind::Codex,
                        account_fingerprint: "a".repeat(64),
                        runtime_version: "synthetic-bookkeeping-only".into(),
                        configuration_digest: "b".repeat(64),
                    },
                    supervisor: None,
                    policy_revision: 1,
                    runner_instance: Uuid::new_v4(),
                },
            },
        );
        let generation = reserved.runs[&run].lease.generation;
        execute_bookkeeping(
            &authority,
            &session,
            ExecutionOperation::PrepareAction {
                run_id: run,
                writer_generation: generation,
                action_id: action,
                kind: ActionKind::ModelAttempt,
            },
        );
        // Persist an uncertain external-action intent only. No process is launched.
        let execution = execute_bookkeeping(
            &authority,
            &session,
            ExecutionOperation::MarkDispatched {
                run_id: run,
                writer_generation: generation,
                action_id: action,
                dispatch_id: Uuid::new_v4(),
            },
        );
        let outbox = store.pending_outbox(1000).unwrap();
        let app_snapshot = serde_json::to_value(service.snapshot().unwrap()).unwrap();
        let found = service.search("registered").unwrap();
        assert!(!found.is_empty());
        let search = serde_json::to_value(found).unwrap();
        drop(store);
        drop(published);
        drop(blobs);
        drop(service);
        drop(lock);
        Self {
            _temporary: temporary,
            base,
            app,
            repository,
            workspace,
            create,
            created,
            session,
            capture,
            request,
            orphan,
            execution,
            outbox,
            app_snapshot,
            search,
            run,
            action,
        }
    }

    fn package(&self) -> (PathBuf, BackupSummary) {
        let mut source =
            OfflineBackupSource::open_existing(&self.app, &KEY, BackupOptions::default()).unwrap();
        let destination = self.base.join("saved-backup");
        let summary = source.write_package(Uuid::new_v4(), &destination).unwrap();
        assert!(!summary.managed_workspace_contents_included);
        assert!(!summary.key_recovery_included);
        assert!(!summary.execution_available);
        (destination, summary)
    }

    fn commit_later_capture(&self) -> Uuid {
        let _lock = application_lock(&self.app);
        let service =
            CoordinatorService::new(Store::open(self.app.join("projects.db"), &KEY).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        fs::write(
            self.repository.join("contract.txt"),
            b"Later source version, outside the backup\n",
        )
        .unwrap();
        let mut request = self.request.clone();
        request.command_id = "capture-after-completed-backup".into();
        request.expected_selection_revision = 1;
        let blobs = BlobStore::open(self.app.join("blobs"), &KEY).unwrap();
        let published = service
            .capture_archives()
            .prepare(&session, &request)
            .unwrap()
            .publish(&blobs)
            .unwrap();
        service
            .capture_archives()
            .commit(&session, &published)
            .unwrap()
            .capture
            .capture_id
    }
}

#[test]
fn restored_capture_and_original_receipts_survive_without_reviving_uncertain_execution() {
    let fixture = Fixture::new();
    let ciphertext: Vec<_> = fixture
        .capture
        .capture
        .chunks
        .iter()
        .map(|reference| {
            (
                reference.clone(),
                fs::read(
                    fixture
                        .app
                        .join("blobs")
                        .join(format!("{}.blob", reference.hash)),
                )
                .unwrap(),
            )
        })
        .collect();
    let (package, summary) = fixture.package();
    let inspected = inspect_backup(&package, &KEY, BackupOptions::default()).unwrap();
    assert_eq!(inspected.request_id, summary.request_id);
    assert_eq!(inspected.database_sha256, summary.database_sha256);
    let later_capture = fixture.commit_later_capture();
    fs::remove_dir_all(&fixture.repository).unwrap();
    let restored = restore_backup_to_new(
        &package,
        fixture.base.join("recovered-data"),
        &KEY,
        Uuid::new_v4(),
        BackupOptions::default(),
    )
    .unwrap();
    assert!(!restored.execution_available);
    assert_eq!(restored.backup.database_sha256, summary.database_sha256);
    assert!(!restored.directory.join("reserved-workspace").exists());
    let _lock = application_lock(&restored.directory);
    let store = Store::open(restored.directory.join("projects.db"), &KEY).unwrap();
    assert_eq!(store.pending_outbox(1000).unwrap(), fixture.outbox);
    assert_eq!(
        ExecutionAuthority::new(&store).snapshot().unwrap(),
        fixture.execution
    );
    let service = CoordinatorService::new(store);
    assert_eq!(
        serde_json::to_value(service.snapshot().unwrap()).unwrap(),
        fixture.app_snapshot
    );
    assert_eq!(
        service
            .capture_archives()
            .record(fixture.capture.capture.capture_id)
            .unwrap()
            .unwrap(),
        fixture.capture.capture
    );
    assert!(service
        .capture_archives()
        .record(later_capture)
        .unwrap()
        .is_none());
    assert_eq!(
        service
            .capture_archives()
            .selection(fixture.request.expected_project_id)
            .unwrap()
            .unwrap(),
        fixture.capture.selection
    );
    assert_eq!(
        serde_json::to_value(service.search("registered").unwrap()).unwrap(),
        fixture.search
    );
    let blobs = BlobStore::open(restored.directory.join("blobs"), &KEY).unwrap();
    for (reference, bytes) in ciphertext {
        assert_eq!(
            fs::read(
                restored
                    .directory
                    .join("blobs")
                    .join(format!("{}.blob", reference.hash))
            )
            .unwrap(),
            bytes
        );
    }
    assert_eq!(
        blobs.get(&fixture.orphan).unwrap(),
        b"Unindexed but valid encrypted artifact"
    );
    let archive = fixture.capture.capture.open(&blobs).unwrap();
    assert_eq!(
        archive
            .file_contents()
            .find(|(path, _)| *path == "contract.txt")
            .unwrap()
            .1,
        ORIGINAL
    );

    // Match the desktop's real startup boundary. Restored historical sessions
    // and action identities must not become fresh permissions.
    let next_session = service.begin_execution_lifecycle().unwrap();
    assert_ne!(next_session.instance(), fixture.session.instance());
    assert!(next_session.generation() > fixture.session.generation());
    assert_eq!(
        serde_json::to_value(service.execute(fixture.create.clone()).unwrap()).unwrap(),
        fixture.created
    );
    let store = Store::open(restored.directory.join("projects.db"), &KEY).unwrap();
    let authority = ExecutionAuthority::new(&store);
    let recovered = authority.snapshot().unwrap();
    let run = &recovered.runs[&fixture.run];
    assert_eq!(run.bindings, fixture.execution.runs[&fixture.run].bindings);
    assert_eq!(
        run.lease.generation,
        fixture.execution.runs[&fixture.run].lease.generation
    );
    assert_eq!(run.lease.state, LeaseState::ReconciliationRequired);
    assert_eq!(
        run.actions[&fixture.action].state,
        ExecutionActionState::Unknown
    );
    let command = ExecutionCommand {
        command_id: Uuid::new_v4().to_string(),
        expected_revision: recovered.revision,
        operation: ExecutionOperation::PrepareAction {
            run_id: fixture.run,
            writer_generation: run.lease.generation,
            action_id: Uuid::new_v4(),
            kind: ActionKind::ModelAttempt,
        },
    };
    assert!(authority.execute(&fixture.session, &command).is_err());
    assert!(authority.execute(&next_session, &command).is_err());
    assert_eq!(authority.snapshot().unwrap(), recovered);
    assert!(fixture.workspace.is_dir());
}

#[test]
fn restoring_missing_capture_bytes_preserves_the_original_unresolved_evidence() {
    let fixture = Fixture::new();
    let missing = &fixture.capture.capture.chunks[0];
    fs::remove_file(
        fixture
            .app
            .join("blobs")
            .join(format!("{}.blob", missing.hash)),
    )
    .unwrap();
    let (package, summary) = fixture.package();
    let restored = restore_backup_to_new(
        &package,
        fixture.base.join("recovered-data"),
        &KEY,
        Uuid::new_v4(),
        BackupOptions::default(),
    )
    .unwrap();
    assert_eq!(restored.backup.blob_count, summary.blob_count);
    assert!(!restored.execution_available);
    let _lock = application_lock(&restored.directory);
    let service =
        CoordinatorService::new(Store::open(restored.directory.join("projects.db"), &KEY).unwrap());
    let record = service
        .capture_archives()
        .record(fixture.capture.capture.capture_id)
        .unwrap()
        .unwrap();
    assert_eq!(record, fixture.capture.capture);
    let blobs = BlobStore::open(restored.directory.join("blobs"), &KEY).unwrap();
    let missing_path = restored
        .directory
        .join("blobs")
        .join(format!("{}.blob", missing.hash));
    assert_eq!(
        fs::symlink_metadata(&missing_path).unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
    assert!(
        matches!(blobs.get(missing), Err(codeswitch_storage::Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound)
    );
    assert!(record.open(&blobs).is_err());
    assert_eq!(
        blobs.get(&fixture.orphan).unwrap(),
        b"Unindexed but valid encrypted artifact"
    );
    let store = Store::open(restored.directory.join("projects.db"), &KEY).unwrap();
    assert_eq!(
        ExecutionAuthority::new(&store).snapshot().unwrap(),
        fixture.execution
    );
    assert_eq!(store.pending_outbox(1000).unwrap(), fixture.outbox);
}
