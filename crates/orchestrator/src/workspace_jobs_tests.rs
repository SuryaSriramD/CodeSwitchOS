use super::*;
use crate::workspace_storage::{VolumeBackendFailure, VolumeSlot};
use crate::{
    capture_desktop::CaptureProjectBaselineRequest,
    managed_workspace::HeldWorkspaceMount,
    plan_desktop::{
        ApproveProductionPlanRequest, CreateProductionTeamRequest, SaveProductionDraftRequest,
        UserAuthoredWorker,
    },
    Command, Operation,
};
use codeswitch_providers::ProviderKind;
use codeswitch_storage::Store;
use codeswitch_workspace::{VolumeLifecycleState, VolumeReconciliation, VolumeStatus};
use std::{
    collections::HashMap,
    fs,
    os::unix::fs::PermissionsExt,
    process::Command as Process,
    sync::{Arc, Mutex},
};

const KEY: [u8; 32] = [19; 32];
struct Fixture {
    _temp: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
    blobs: BlobStore,
    source: PathBuf,
    root: PathBuf,
    database: PathBuf,
    requests: Vec<PrepareAssignmentWorkspaceRequest>,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let source = temp.path().join("source");
        fs::create_dir(&source).unwrap();
        assert!(Process::new("git")
            .args(["init", "-q"])
            .arg(&source)
            .status()
            .unwrap()
            .success());
        fs::write(source.join("app.txt"), "original captured bytes\n").unwrap();
        let database = temp.path().join("store.db");
        let service = CoordinatorService::new(Store::open(&database, &KEY).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let blobs = BlobStore::open(temp.path().join("blobs"), &KEY).unwrap();
        let snapshot = service
            .execute(Command {
                command_id: "project".into(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Fixture".into(),
                    root_path: source.to_str().unwrap().into(),
                },
            })
            .unwrap();
        let project = Uuid::parse_str(&snapshot.project.unwrap().id).unwrap();
        let created = service
            .create_production_team(
                &session,
                &CreateProductionTeamRequest {
                    command_id: "team".into(),
                    expected_project_id: project,
                    expected_selection_revision: 0,
                    objective: "Build bounded fixture".into(),
                    supervisor_provider: ProviderKind::Codex,
                },
            )
            .unwrap();
        let selection = created.selection.unwrap();
        let selected = ProductionSelectionRequest {
            expected_project_id: project,
            expected_selection_revision: selection.revision,
            expected_team_id: selection.team_id,
        };
        let team = created.team.unwrap();
        let workers = [ProviderKind::Codex, ProviderKind::Claude]
            .into_iter()
            .map(|provider| UserAuthoredWorker {
                provider,
                title: "Prepare workspace".into(),
                scope: vec!["app.txt".into()],
                deliverables: vec!["Working implementation".into()],
                acceptance_checks: vec!["Pass fixture".into()],
                depends_on: vec![],
            })
            .collect();
        let drafted = service
            .save_production_draft(
                &session,
                &SaveProductionDraftRequest {
                    command_id: "draft".into(),
                    selection: selected.clone(),
                    expected_revision: team.revision,
                    expected_draft_revision: team.draft_revision,
                    workers,
                },
            )
            .unwrap()
            .team
            .unwrap();
        let draft = drafted.draft.unwrap();
        let approved = service
            .approve_production_plan(
                &session,
                &ApproveProductionPlanRequest {
                    command_id: "approve".into(),
                    selection: selected.clone(),
                    expected_revision: drafted.revision,
                    draft_revision: draft.revision,
                    content_hash: draft.content_hash,
                },
            )
            .unwrap()
            .team
            .unwrap()
            .approved
            .unwrap();
        let published = service
            .prepare_project_baseline(
                &session,
                &CaptureProjectBaselineRequest {
                    command_id: "capture".into(),
                    expected_project_id: project,
                    expected_selection_revision: 0,
                    selected_paths: vec!["app.txt".into()],
                },
            )
            .unwrap()
            .publish(&blobs)
            .unwrap();
        service
            .commit_project_baseline(&session, &published, project)
            .unwrap();
        let requests = approved
            .assignments
            .iter()
            .enumerate()
            .map(|(i, a)| PrepareAssignmentWorkspaceRequest {
                command_id: format!("job-{i}"),
                selection: selected.clone(),
                approved_plan_revision: approved.revision,
                approved_plan_hash: approved.content_hash.clone(),
                assignment_id: a.id,
                assignment_generation: a.generation,
                expected_capture_selection_revision: 1,
                expected_revision: 0,
            })
            .collect();
        Self {
            root: temp.path().join("volumes"),
            _temp: temp,
            service,
            session,
            blobs,
            source,
            database,
            requests,
        }
    }
    fn create(&self, i: usize) -> WorkspacePreparationView {
        self.service
            .assignment_workspaces()
            .create(&self.session, &self.requests[i], &self.root)
            .unwrap()
    }
    fn fake(&self, id: Uuid) -> Fake {
        Fake {
            state: Arc::new(Mutex::new(FakeState::default())),
            database: self.database.clone(),
            job: id,
        }
    }
}

#[derive(Default)]
struct FakeState {
    keys: HashMap<String, [u8; 32]>,
    volumes: HashMap<Uuid, VolumeStatus>,
    creates: usize,
    unlocks: usize,
    held: usize,
    fail_after_create: bool,
    key_hook: Option<Box<dyn FnOnce() + Send>>,
}
#[derive(Clone)]
struct Fake {
    state: Arc<Mutex<FakeState>>,
    database: PathBuf,
    job: Uuid,
}
impl Fake {
    fn job_stage(&self) -> WorkspacePreparationStage {
        let store = Store::open(&self.database, &KEY).unwrap();
        let record: JobRecord = serde_json::from_value(
            store
                .load_projection(&key(self.job))
                .unwrap()
                .unwrap()
                .value,
        )
        .unwrap();
        record.view.stage
    }
}
impl WorkspaceKeyVault for Fake {
    fn volume_key(
        &self,
        _: &str,
        account: &str,
        create: bool,
    ) -> std::result::Result<Zeroizing<[u8; 32]>, KeyVaultFailure> {
        let mut state = self.state.lock().unwrap();
        if create {
            state.keys.entry(account.into()).or_insert([71; 32]);
        }
        let key = state
            .keys
            .get(account)
            .copied()
            .map(Zeroizing::new)
            .ok_or(KeyVaultFailure::Missing)?;
        let hook = state.key_hook.take();
        drop(state);
        if let Some(hook) = hook {
            hook();
        }
        Ok(key)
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
        _: &[u8; 32],
        _: &VolumeOperationOptions,
    ) -> std::result::Result<VolumeStatus, VolumeBackendFailure> {
        assert_eq!(self.job_stage(), WorkspacePreparationStage::Provisioning);
        let path = root.join(id.to_string()).join("mounted");
        fs::create_dir_all(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let status = VolumeStatus {
            id,
            state: VolumeLifecycleState::Detached,
            pending_operation: None,
            operation_id: None,
            volume_uuid: Some(Uuid::new_v4().to_string()),
        };
        let mut state = self.state.lock().unwrap();
        state.creates += 1;
        state.volumes.insert(id, status.clone());
        if state.fail_after_create {
            Err(VolumeBackendFailure::Uncertain)
        } else {
            Ok(status)
        }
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
struct Mount {
    state: Arc<Mutex<FakeState>>,
    path: PathBuf,
    uuid: String,
}
impl WorkspaceMountBackend for Fake {
    type Mount = Mount;
    fn unlock(
        &self,
        root: &Path,
        id: Uuid,
        _: &[u8; 32],
        _: &VolumeOperationOptions,
    ) -> Result<Mount> {
        assert_eq!(self.job_stage(), WorkspacePreparationStage::Mounting);
        let mut state = self.state.lock().unwrap();
        state.unlocks += 1;
        state.held += 1;
        Ok(Mount {
            state: self.state.clone(),
            path: root
                .join(id.to_string())
                .join("mounted")
                .canonicalize()
                .unwrap(),
            uuid: state.volumes[&id].volume_uuid.clone().unwrap(),
        })
    }
    fn observe(&self, _: &Path, _: Uuid, _: &VolumeOperationOptions) -> Result<Option<Mount>> {
        panic!("fresh job must not issue recovery")
    }
}
impl HeldWorkspaceMount for Mount {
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
        if self.state.lock().unwrap().held == 0 || !self.path.is_dir() {
            Err(invalid("Synthetic mount is gone"))
        } else {
            Ok(())
        }
    }
}
impl Drop for Mount {
    fn drop(&mut self) {
        self.state.lock().unwrap().held -= 1;
    }
}

#[test]
fn journals_exact_assignment_and_team_capture_before_any_effect() {
    let f = Fixture::new();
    let first = f.create(0);
    assert_job_original(&f.service.store, &first, &f.requests[0].command_id, true);
    let second = f.create(1);
    assert_job_original(&f.service.store, &second, &f.requests[1].command_id, true);
    assert_eq!(first.capture_id, second.capture_id);
    assert_ne!(first.volume_id, second.volume_id);
    assert_ne!(first.workspace_id, second.workspace_id);
    assert!(!first.execution_eligible);
    assert!(!f.root.exists());
    let duplicate = f.create(0);
    assert_eq!(first.job_id, duplicate.job_id);
    assert_eq!(first.volume_id, duplicate.volume_id);
    let mut altered = f.requests[0].clone();
    altered.assignment_generation += 1;
    assert!(f
        .service
        .assignment_workspaces()
        .create(&f.session, &altered, &f.root)
        .is_err());
    altered = f.requests[0].clone();
    altered.command_id = "different-command".into();
    assert!(f
        .service
        .assignment_workspaces()
        .create(&f.session, &altered, &f.root)
        .is_err());
    assert_eq!(
        f.service
            .assignment_workspaces()
            .list(&f.session)
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn scoped_preparation_authenticates_capture_and_holds_workspace_without_granting_execution() {
    let f = Fixture::new();
    let job = f.create(0);
    let fake = f.fake(job.job_id);
    fs::remove_dir_all(&f.source).unwrap(); // No recapture or source dependency after the archive commits.
    let result = f
        .service
        .assignment_workspaces()
        .with_prepared_backends(
            &f.session,
            job.job_id,
            &f.blobs,
            &VolumeOperationOptions::default(),
            (fake.clone(), fake.clone(), fake.clone()),
            |workspace| {
                assert_eq!(workspace.binding().workspace_id, job.workspace_id);
                assert_eq!(
                    fs::read_to_string(workspace.root().join("app.txt")).unwrap(),
                    "original captured bytes\n"
                );
                assert_eq!(fake.state.lock().unwrap().held, 1);
                let view = f
                    .service
                    .assignment_workspaces()
                    .get(&f.session, job.job_id)?;
                assert_eq!(view.status, WorkspacePreparationStatus::Prepared);
                assert!(!view.execution_eligible);
                assert!(f
                    .service
                    .assignment_workspaces()
                    .with_prepared_backends(
                        &f.session,
                        job.job_id,
                        &f.blobs,
                        &VolumeOperationOptions::default(),
                        (fake.clone(), fake.clone(), fake.clone()),
                        |_| Ok(())
                    )
                    .is_err());
                Ok(workspace.root().to_path_buf())
            },
        )
        .unwrap();
    assert!(result.exists());
    let completed = f
        .service
        .assignment_workspaces()
        .get(&f.session, job.job_id)
        .unwrap();
    assert_job_original(
        &f.service.store,
        &completed,
        &format!("workspace-job-{}-owner-ended", job.job_id),
        false,
    );
    let state = fake.state.lock().unwrap();
    assert_eq!((state.creates, state.unlocks, state.held), (1, 1, 0));
    drop(state);
    assert_eq!(
        f.service
            .assignment_workspaces()
            .get(&f.session, job.job_id)
            .unwrap()
            .status,
        WorkspacePreparationStatus::OwnerEnded
    );
    assert!(f
        .service
        .assignment_workspaces()
        .with_prepared_backends(
            &f.session,
            job.job_id,
            &f.blobs,
            &VolumeOperationOptions::default(),
            (fake.clone(), fake.clone(), fake),
            |_| Ok(())
        )
        .is_err());
}

#[test]
fn uncertain_create_retains_original_ids_and_never_replays_on_retry_or_restart() {
    let f = Fixture::new();
    let job = f.create(0);
    let fake = f.fake(job.job_id);
    fake.state.lock().unwrap().fail_after_create = true;
    let run = || {
        f.service.assignment_workspaces().with_prepared_backends(
            &f.session,
            job.job_id,
            &f.blobs,
            &VolumeOperationOptions::default(),
            (fake.clone(), fake.clone(), fake.clone()),
            |_| -> Result<()> { panic!("uncertain volume cannot reach callback") },
        )
    };
    assert!(run().is_err());
    assert!(run().is_err());
    let view = f
        .service
        .assignment_workspaces()
        .get(&f.session, job.job_id)
        .unwrap();
    assert_eq!(
        view.status,
        WorkspacePreparationStatus::ReconciliationRequired
    );
    assert_eq!(view.volume_id, job.volume_id);
    assert_eq!(fake.state.lock().unwrap().creates, 1);
    let lifecycle = WorkspaceLifecycleService::new(&f.service.store)
        .snapshot()
        .unwrap();
    assert!(!lifecycle.active.is_empty());
    let reopened = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
    let fresh = reopened.begin_execution_lifecycle().unwrap();
    assert_eq!(
        reopened
            .assignment_workspaces()
            .get(&fresh, job.job_id)
            .unwrap()
            .status,
        WorkspacePreparationStatus::ReconciliationRequired
    );
    assert!(reopened
        .assignment_workspaces()
        .with_prepared_backends(
            &fresh,
            job.job_id,
            &f.blobs,
            &VolumeOperationOptions::default(),
            (fake.clone(), fake.clone(), fake.clone()),
            |_| Ok(())
        )
        .is_err());
    assert_eq!(fake.state.lock().unwrap().creates, 1);
}

#[test]
fn cancellation_and_changed_plan_block_before_volume_effects() {
    let f = Fixture::new();
    let job = f.create(0);
    let fake = f.fake(job.job_id);
    let options = VolumeOperationOptions::default();
    options.cancellation.cancel();
    assert!(f
        .service
        .assignment_workspaces()
        .with_prepared_backends(
            &f.session,
            job.job_id,
            &f.blobs,
            &options,
            (fake.clone(), fake.clone(), fake.clone()),
            |_| Ok(())
        )
        .is_err());
    let team = PlanRegistry::new(&f.service.store)
        .snapshot(job.team_id)
        .unwrap()
        .unwrap();
    PlanRegistry::new(&f.service.store)
        .execute(
            &f.session,
            &plans::PlanCommand {
                command_id: "stop-plan".into(),
                team_id: job.team_id,
                expected_revision: team.revision,
                actor: plans::PlanActor::User,
                operation: plans::PlanOperation::Stop,
            },
        )
        .unwrap();
    assert!(f
        .service
        .assignment_workspaces()
        .with_prepared_backends(
            &f.session,
            job.job_id,
            &f.blobs,
            &VolumeOperationOptions::default(),
            (fake.clone(), fake.clone(), fake.clone()),
            |_| Ok(())
        )
        .is_err());
    assert_eq!(fake.state.lock().unwrap().creates, 0);
}

#[test]
fn renderer_cannot_supply_actor_roots_keys_or_resource_ids() {
    let f = Fixture::new();
    let original = serde_json::to_value(&f.requests[0]).unwrap();
    for name in [
        "actor",
        "appRoot",
        "workspaceId",
        "volumeId",
        "key",
        "profile",
        "coreGeneration",
    ] {
        let mut forged = original.clone();
        forged[name] = serde_json::json!("untrusted");
        assert!(serde_json::from_value::<PrepareAssignmentWorkspaceRequest>(forged).is_err());
    }
}

#[test]
fn second_worker_cannot_silently_use_newly_selected_baseline() {
    let f = Fixture::new();
    let first = f.create(0);
    fs::write(f.source.join("app.txt"), "changed source").unwrap();
    let published = f
        .service
        .prepare_project_baseline(
            &f.session,
            &CaptureProjectBaselineRequest {
                command_id: "new-capture".into(),
                expected_project_id: first.project_id,
                expected_selection_revision: 1,
                selected_paths: vec!["app.txt".into()],
            },
        )
        .unwrap()
        .publish(&f.blobs)
        .unwrap();
    f.service
        .commit_project_baseline(&f.session, &published, first.project_id)
        .unwrap();
    let mut request = f.requests[1].clone();
    request.expected_capture_selection_revision = 2;
    assert!(f
        .service
        .assignment_workspaces()
        .create(&f.session, &request, &f.root)
        .is_err());
    assert_eq!(
        f.service
            .assignment_workspaces()
            .list(&f.session)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        f.service
            .assignment_workspaces()
            .get(&f.session, first.job_id)
            .unwrap()
            .capture_id,
        first.capture_id
    );
}

#[test]
fn corrupt_archive_never_provisions_and_preserves_recorded_capture() {
    let f = Fixture::new();
    let job = f.create(0);
    let fake = f.fake(job.job_id);
    let wrong = BlobStore::open(f._temp.path().join("empty-blobs"), &[13; 32]).unwrap();
    assert!(f
        .service
        .assignment_workspaces()
        .with_prepared_backends(
            &f.session,
            job.job_id,
            &wrong,
            &VolumeOperationOptions::default(),
            (fake.clone(), fake.clone(), fake.clone()),
            |_| Ok(())
        )
        .is_err());
    assert_eq!(fake.state.lock().unwrap().creates, 0);
    let saved = f
        .service
        .assignment_workspaces()
        .get(&f.session, job.job_id)
        .unwrap();
    assert_eq!(saved.capture_id, job.capture_id);
    assert_eq!(
        saved.status,
        WorkspacePreparationStatus::ReconciliationRequired
    );
}

#[test]
fn authority_change_while_keychain_waits_prevents_create() {
    for replace_core in [false, true] {
        let f = Fixture::new();
        let job = f.create(0);
        let fake = f.fake(job.job_id);
        let database = f.database.clone();
        let session = f.session.clone();
        let team_id = job.team_id;
        fake.state.lock().unwrap().key_hook = Some(Box::new(move || {
            let service = CoordinatorService::new(Store::open(database, &KEY).unwrap());
            if replace_core {
                service.begin_execution_lifecycle().unwrap();
            } else {
                let plans = PlanRegistry::new(&service.store);
                let team = plans.snapshot(team_id).unwrap().unwrap();
                plans
                    .execute(
                        &session,
                        &plans::PlanCommand {
                            command_id: "revoke-during-keychain".into(),
                            team_id,
                            expected_revision: team.revision,
                            actor: plans::PlanActor::User,
                            operation: plans::PlanOperation::Stop,
                        },
                    )
                    .unwrap();
            }
        }));
        assert!(f
            .service
            .assignment_workspaces()
            .with_prepared_backends(
                &f.session,
                job.job_id,
                &f.blobs,
                &VolumeOperationOptions::default(),
                (fake.clone(), fake.clone(), fake.clone()),
                |_| Ok(()),
            )
            .is_err());
        let state = fake.state.lock().unwrap();
        assert_eq!((state.creates, state.unlocks), (0, 0));
    }
}

#[test]
fn panicking_owner_preserves_reconciliation_and_drops_held_handles() {
    let f = Fixture::new();
    let job = f.create(0);
    let fake = f.fake(job.job_id);
    let result = f.service.assignment_workspaces().with_prepared_backends(
        &f.session,
        job.job_id,
        &f.blobs,
        &VolumeOperationOptions::default(),
        (fake.clone(), fake.clone(), fake.clone()),
        |_| -> Result<()> { panic!("synthetic callback failure") },
    );
    assert!(result.is_err());
    assert_eq!(fake.state.lock().unwrap().held, 0);
    assert_eq!(
        f.service
            .assignment_workspaces()
            .get(&f.session, job.job_id)
            .unwrap()
            .status,
        WorkspacePreparationStatus::ReconciliationRequired
    );
    let stored = f
        .service
        .assignment_workspaces()
        .required(job.job_id)
        .unwrap();
    assert_eq!(stored.lifecycle_operations.len(), 3);
    for operation in stored.lifecycle_operations {
        assert_eq!(
            WorkspaceLifecycleService::new(&f.service.store)
                .operation(operation)
                .unwrap()
                .unwrap()
                .phase,
            LifecyclePhase::Settled
        );
    }
}

#[test]
fn inconsistent_child_command_or_lifecycle_identity_is_rejected_before_effects() {
    for change_command in [false, true] {
        let f = Fixture::new();
        let job = f.create(0);
        let fake = f.fake(job.job_id);
        let jobs = f.service.assignment_workspaces();
        let mut record = jobs.required(job.job_id).unwrap();
        record.view.revision += 1;
        if change_command {
            record.provision.operation = WorkspaceStorageOperation::Provision {
                volume_id: Uuid::new_v4(),
                size_mib: 128,
            };
        } else {
            record.lifecycle_operations.clear();
        }
        f.service
            .store
            .commit(
                &key(job.job_id),
                job.revision,
                "fixture-inconsistent-projection",
                &value(&record).unwrap(),
                &[],
            )
            .unwrap();
        assert!(jobs
            .with_prepared_backends(
                &f.session,
                job.job_id,
                &f.blobs,
                &VolumeOperationOptions::default(),
                (fake.clone(), fake.clone(), fake.clone()),
                |_| Ok(())
            )
            .is_err());
        let state = fake.state.lock().unwrap();
        assert_eq!((state.creates, state.unlocks), (0, 0));
    }
}

#[path = "workspace_jobs_creation_tests.rs"]
mod original_creation;

fn assert_job_original(
    store: &Store,
    view: &WorkspacePreparationView,
    command: &str,
    creation: bool,
) {
    let name = key(view.job_id);
    let owner = InventoryOwnership::project(view.project_id.to_string());
    let original = store
        .authenticated_command_projection(&name, command)
        .unwrap()
        .unwrap();
    assert_eq!(original.ownership, owner);
    assert_eq!(original.result.revision, view.revision);
    let evidence = store
        .load_command_evidence(&name, command)
        .unwrap()
        .unwrap();
    assert_eq!(evidence.events.len(), 1);
    assert_eq!(
        store.event_ownership(evidence.events[0].sequence).unwrap(),
        Some(owner.clone())
    );
    if creation {
        let gate = store.dispatch_guard().unwrap();
        let index = store
            .authenticated_projection_from_original_primary(&gate, &name, command, INDEX)
            .unwrap();
        assert_eq!(
            index.ownership(),
            &InventoryOwnership {
                application: true,
                projects: vec![]
            }
        );
        let baseline_key = team_baseline_key(view.team_id, &view.request.approved_plan_hash);
        let baseline_original = store.latest_command_id(&baseline_key).unwrap();
        // Companion-only primary has no independent command locator; first job
        // creates it and subsequent jobs retain the same exact baseline.
        assert!(baseline_original.is_none());
        let index_body: JobIndex =
            serde_json::from_value(index.projection().value.clone()).unwrap();
        if index_body.jobs.len() == 1 {
            let baseline = store
                .authenticated_projection_from_original_primary(
                    &gate,
                    &name,
                    command,
                    &baseline_key,
                )
                .unwrap();
            assert_eq!(baseline.ownership(), &owner);
        }
    }
    let inventory = store
        .project_deletion_inventory(&view.project_id.to_string())
        .unwrap();
    for identity in [
        format!("workspace.managed.repository.v1:{}", view.workspace_id),
        format!("workspace.storage.volume.v1:{}", view.volume_id),
        format!("workspace.capture.v1.{}", view.capture_id),
    ] {
        let resource = inventory
            .resources
            .iter()
            .find(|r| r.resource.identity == identity)
            .unwrap();
        assert_eq!(
            resource.resource.kind,
            InventoryResourceKind::ManagedResource
        );
        assert_eq!(resource.resource.bytes, None);
        assert!(resource
            .referenced_by_projects
            .contains(&view.project_id.to_string()));
        assert!(!resource.physical_state_verified);
    }
}
