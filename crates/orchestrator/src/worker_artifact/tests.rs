use super::*;
use crate::capture_archive::CaptureArchiveService;
use crate::managed_workspace::{
    HeldWorkspaceMount, ManagedWorkspaceExecution, WorkspaceMountBackend,
};
use crate::plan_desktop::ProductionSelectionRequest;
use crate::workspace_jobs::{PrepareAssignmentWorkspaceRequest, WorkspacePreparationView};
use crate::workspace_storage::{KeyVaultFailure, WorkspaceKeyVault, WorkspaceVolumeBackend};
use crate::workspace_storage::{VolumeBackendFailure, VolumeSlot};
use crate::Actor;
use crate::{
    capture_desktop::CaptureProjectBaselineRequest,
    plan_desktop::{
        ApproveProductionPlanRequest, CreateProductionTeamRequest, SaveProductionDraftRequest,
        UserAuthoredWorker,
    },
    Command, Operation,
};
use codeswitch_providers::ProviderKind;
use codeswitch_storage::Store;
use codeswitch_workspace::{VolumeLifecycleState, VolumeReconciliation, VolumeStatus};
use std::path::{Path, PathBuf};
use std::{
    collections::HashMap,
    fs,
    os::unix::fs::PermissionsExt,
    sync::{Arc, Mutex},
};
use zeroize::Zeroizing;

const KEY: [u8; 32] = [19; 32];
struct Fixture {
    _temp: tempfile::TempDir,
    _provider_lock: codeswitch_storage::RetainedApplicationLock,
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    blobs: BlobStore,
    source: PathBuf,
    root: PathBuf,
    database: PathBuf,
    requests: Vec<PrepareAssignmentWorkspaceRequest>,
}
impl Fixture {
    fn new() -> Self {
        Self::with_dependency(false)
    }
    fn with_dependency(dependent: bool) -> Self {
        let temp = tempfile::tempdir().unwrap();
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let source = temp.path().join("source");
        fs::create_dir(&source).unwrap();
        git2::Repository::init(&source).unwrap();
        fs::write(source.join("app.txt"), "original captured bytes\n").unwrap();
        // Worker setup later reads provider metadata. Use the same actual
        // creation/cohort/Core initializer as the worker-request fixture, and
        // retain its original application lock for this fixture's lifetime.
        let database = temp.path().join("projects.db");
        let (mut service, session, provider_lock) =
            crate::connections::current::tests::fixture_service(temp.path(), &KEY);
        // Preserve this fixture's original production trust; metadata creation
        // itself supplies no synthetic runtime or inference qualification.
        service.runtime_policy_trust = crate::runtime_policy::PRODUCTION_TRUST;
        let service = Arc::new(service);
        let session = Arc::new(session);
        crate::admission::initialization::initialize_fixture(&service, &session);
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
        let providers = if dependent {
            [ProviderKind::Claude, ProviderKind::Codex]
        } else {
            [ProviderKind::Codex, ProviderKind::Claude]
        };
        let workers = providers
            .into_iter()
            .enumerate()
            .map(|(i, provider)| UserAuthoredWorker {
                provider,
                title: "Prepare workspace".into(),
                scope: vec!["app.txt".into()],
                deliverables: vec!["Working implementation".into()],
                acceptance_checks: vec!["Pass fixture".into()],
                depends_on: if dependent && i == 1 { vec![0] } else { vec![] },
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
        let mut assignments: Vec<_> = approved.assignments.iter().collect();
        if dependent {
            assignments.sort_by_key(|a| !a.depends_on.is_empty());
        }
        let requests = assignments
            .into_iter()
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
            _provider_lock: provider_lock,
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
    fn fake(&self, _id: Uuid) -> Fake {
        Fake {
            state: Arc::new(Mutex::new(FakeState::default())),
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
            Err(Error::InvalidState("Synthetic mount is gone".into()))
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

impl Fixture {
    fn prepared(&self, call: impl FnOnce(&ManagedWorkspaceExecution<'_>, Uuid) -> Result<()>) {
        let job = self.create(0);
        let fake = self.fake(job.job_id);
        self.service
            .assignment_workspaces()
            .with_prepared_backends(
                &self.session,
                job.job_id,
                &self.blobs,
                &VolumeOperationOptions::default(),
                (fake.clone(), fake.clone(), fake),
                |workspace| call(workspace, job.job_id),
            )
            .unwrap();
    }
    fn command(
        &self,
        workspace: &ManagedWorkspaceExecution<'_>,
        job: Uuid,
        name: &str,
    ) -> WorkerArtifactCommand {
        let observations = self.service.workspace_observations();
        let observation = ObservationCommand {
            command_id: format!("observation-{name}"),
            workspace_id: workspace.binding().workspace_id,
            expected_revision: observations
                .record(workspace.binding().workspace_id)
                .unwrap()
                .map_or(0, |r| r.binding.revision),
            expected_lifecycle_revision: WorkspaceLifecycleService::new(&self.service.store)
                .snapshot()
                .unwrap()
                .revision,
        };
        let prepared = observations
            .prepare(
                &self.session,
                &observation,
                workspace,
                &self.blobs,
                &VolumeOperationOptions::default(),
            )
            .unwrap();
        let crate::workspace_observation::ObservationPreparation::Prepared(prepared) = prepared
        else {
            panic!("new observation")
        };
        observations
            .commit(
                &self.session,
                &prepared,
                workspace,
                &VolumeOperationOptions::default(),
            )
            .unwrap();
        WorkerArtifactCommand {
            command_id: name.into(),
            job_id: job,
            observation,
            expected_artifact_revision: read_head(
                &self.service.store,
                workspace.binding().workspace_id,
            )
            .unwrap()
            .revision,
            expected_lifecycle_revision: WorkspaceLifecycleService::new(&self.service.store)
                .snapshot()
                .unwrap()
                .revision,
        }
    }
}
fn finish(owner: &mut WorkerArtifactOwner<'_, '_>) -> WorkerArtifactReceipt {
    for _ in 0..12 {
        let progress = owner.advance().unwrap();
        if progress.phase == ArtifactPhase::Settled {
            return progress.receipt.unwrap();
        }
    }
    panic!("bounded owner failed to finish")
}
#[test]
fn publishes_exact_working_bytes_and_history_without_baseline_or_execution_adoption() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        fs::write(workspace.root().join("app.txt"), b"worker change\n").unwrap();
        fs::write(workspace.root().join("untracked.txt"), b"new output\n").unwrap();
        let c = f.command(workspace, job, "artifact-one");
        let selected = CaptureArchiveService::new(&f.service.store)
            .selection(f.requests[0].selection.expected_project_id)
            .unwrap();
        let artifacts = f.service.worker_artifacts();
        let mut owner = artifacts.owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        let result = finish(&mut owner);
        assert!(result.lifecycle_settled);
        assert!(!result.record.execution_available);
        let snapshot = artifacts.open(&f.session, result.record.artifact_id, &f.blobs)?;
        assert_eq!(
            snapshot
                .file_contents()
                .collect::<std::collections::BTreeMap<_, _>>(),
            std::collections::BTreeMap::from([
                ("app.txt", b"worker change\n".as_slice()),
                ("untracked.txt", b"new output\n".as_slice())
            ])
        );
        assert_eq!(
            json(&selected)?,
            json(
                &CaptureArchiveService::new(&f.service.store)
                    .selection(f.requests[0].selection.expected_project_id)?
            )?
        );
        assert!(read_pending(&f.service.store)?.artifacts.is_empty());
        assert!(WorkspaceLifecycleService::new(&f.service.store)
            .snapshot()?
            .active
            .is_empty());
        assert_eq!(
            artifacts
                .list(&f.session, workspace.binding().workspace_id, None, 16)?
                .items
                .len(),
            1
        );
        let events = f
            .service
            .store
            .replay(
                &format!("worker-artifact:{}", result.record.artifact_id),
                0,
                10,
            )
            .unwrap();
        assert_eq!(events.len(), 5);
        Ok(())
    });
}
#[test]
fn lost_manifest_ack_retains_exact_first_pass_bytes_after_source_changes() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let c = f.command(workspace, job, "lost-manifest");
        let artifacts = f.service.worker_artifacts();
        let mut owner = artifacts.owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        owner.advance()?;
        owner.advance()?;
        owner.advance()?; // Reserved, Reading, retained bytes
        owner.fail_ack_revision = Some(3);
        assert!(matches!(owner.advance(), Err(Error::Persistence(_))));
        assert!(owner.pending.is_some());
        assert!(owner.captured.is_some());
        fs::write(
            workspace.root().join("app.txt"),
            b"later bytes must not enter archive\n",
        )
        .unwrap();
        let result = finish(&mut owner);
        let snapshot = artifacts.open(&f.session, result.record.artifact_id, &f.blobs)?;
        assert_eq!(
            snapshot.file_contents().next().unwrap().1,
            b"original captured bytes\n"
        );
        assert_eq!(
            f.service
                .store
                .replay(
                    &format!("worker-artifact:{}", result.record.artifact_id),
                    0,
                    10
                )
                .unwrap()
                .len(),
            5
        );
        Ok(())
    });
}
#[test]
fn failed_blob_write_retries_exact_retained_manifest_without_source_reobservation() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let c = f.command(workspace, job, "blob-retry");
        let artifacts = f.service.worker_artifacts();
        let mut owner = artifacts.owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        for _ in 0..4 {
            owner.advance()?;
        }
        let staged = json(owner.journal.as_ref().unwrap().artifact.as_ref().unwrap())?;
        let root = f._temp.path().join("blobs");
        let retained = f._temp.path().join("retained-blobs");
        fs::rename(&root, &retained).unwrap();
        fs::write(&root, b"synthetic blocked storage directory").unwrap();
        let failure = owner.advance();
        fs::remove_file(&root).unwrap();
        fs::rename(&retained, &root).unwrap();
        assert!(matches!(failure, Err(Error::Persistence(_))));
        assert_eq!(owner.progress().phase, ArtifactPhase::ManifestStaged);
        assert!(owner.captured.is_some());
        assert!(artifacts.receipt(&f.session, &c)?.is_none());
        fs::write(workspace.root().join("app.txt"), b"later source edit\n").unwrap();
        let result = finish(&mut owner);
        assert_eq!(json(&result.record)?, staged);
        let restored = artifacts.open(&f.session, result.record.artifact_id, &f.blobs)?;
        assert_eq!(
            restored.file_contents().next().unwrap().1,
            b"original captured bytes\n"
        );
        Ok(())
    });
}

#[test]
fn lost_final_commit_ack_returns_original_artifact_and_settles_only_retained_claim() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let c = f.command(workspace, job, "lost-final");
        let artifacts = f.service.worker_artifacts();
        let mut owner = artifacts.owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        for _ in 0..5 {
            owner.advance()?;
        }
        owner.fail_ack_revision = Some(4);
        assert!(matches!(owner.advance(), Err(Error::Persistence(_))));
        let historical = artifacts.receipt(&f.session, &c)?.unwrap();
        assert!(!historical.lifecycle_settled);
        let final_ = finish(&mut owner);
        assert_eq!(json(&historical.record)?, json(&final_.record)?);
        assert!(final_.lifecycle_settled);
        Ok(())
    });
}
#[test]
fn reconstructed_same_command_never_restarts_reserved_or_staged_source_reads() {
    for steps in [1, 2, 3, 4] {
        let f = Fixture::new();
        f.prepared(|workspace, job| {
            let c = f.command(workspace, job, "lost-stage");
            let artifacts = f.service.worker_artifacts();
            {
                let mut owner = artifacts.owner(
                    &f.session,
                    &c,
                    workspace,
                    &f.blobs,
                    &VolumeOperationOptions::default(),
                )?;
                for _ in 0..steps {
                    owner.advance()?;
                }
            }
            let before = WorkspaceLifecycleService::new(&f.service.store)
                .snapshot()?
                .revision;
            let mut retry = artifacts.owner(
                &f.session,
                &c,
                workspace,
                &f.blobs,
                &VolumeOperationOptions::default(),
            )?;
            assert!(retry.advance().is_err());
            assert!(retry.progress().reconciliation_required);
            assert_eq!(
                WorkspaceLifecycleService::new(&f.service.store)
                    .snapshot()?
                    .revision,
                before
            );
            assert!(artifacts.receipt(&f.session, &c)?.is_none());
            assert_eq!(read_pending(&f.service.store)?.artifacts.len(), 1);
            Ok(())
        });
    }
}
#[test]
fn competing_live_owner_nonce_cannot_acknowledge_another_original_reservation() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let c = f.command(workspace, job, "one-winner");
        let artifacts = f.service.worker_artifacts();
        let mut first = artifacts.owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        first.advance()?;
        let mut impostor = first.journal.clone().unwrap();
        impostor.owner_nonce = Uuid::new_v4();
        let pending = PendingCommit {
            journal: impostor,
            index: None,
            head: None,
            next: OwnerState::Reserved,
        };
        let gate = f.service.store.dispatch_guard().unwrap();
        assert!(persist_pending(&f.service.store, &gate, &pending).is_err());
        drop(gate);
        let mut second = artifacts.owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        assert!(second.advance().is_err());
        assert!(!second.lifecycle_attempted);
        assert!(finish(&mut first).lifecycle_settled);
        Ok(())
    });
}
#[test]
fn pending_capacity_is_bounded_and_drop_does_not_refill_or_settle() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let mut c = f.command(workspace, job, "capacity-0");
        let artifacts = f.service.worker_artifacts();
        for n in 0..MAX_PENDING_ARTIFACTS {
            c.command_id = format!("capacity-{n}");
            let mut owner = artifacts.owner(
                &f.session,
                &c,
                workspace,
                &f.blobs,
                &VolumeOperationOptions::default(),
            )?;
            owner.advance()?;
        }
        c.command_id = "capacity-overflow".into();
        let mut overflow = artifacts.owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        assert!(overflow.advance().is_err());
        assert_eq!(
            read_pending(&f.service.store)?.artifacts.len(),
            MAX_PENDING_ARTIFACTS
        );
        assert!(read_journal(&f.service.store, artifact_id(&c))?.is_none());
        Ok(())
    });
}
#[test]
fn stale_or_changed_observation_and_job_fail_before_artifact_reservation() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let c = f.command(workspace, job, "exact-scope");
        let artifacts = f.service.worker_artifacts();
        let mut wrong = c.clone();
        wrong.job_id = Uuid::new_v4();
        let mut owner = artifacts.owner(
            &f.session,
            &wrong,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        assert!(owner.advance().is_err());
        assert!(read_journal(&f.service.store, artifact_id(&wrong))?.is_none());
        wrong = c.clone();
        wrong.observation.expected_revision += 1;
        let mut owner = artifacts.owner(
            &f.session,
            &wrong,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        assert!(owner.advance().is_err());
        assert!(read_pending(&f.service.store)?.artifacts.is_empty());
        wrong = c.clone();
        wrong.expected_artifact_revision = MAX_ARTIFACT_VERSIONS;
        assert!(artifacts
            .owner(
                &f.session,
                &wrong,
                workspace,
                &f.blobs,
                &VolumeOperationOptions::default()
            )
            .is_err());
        Ok(())
    });
}
#[test]
fn preliminary_observation_stop_returns_no_artifact_and_keeps_started_fence() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let c = f.command(workspace, job, "cancel-observation");
        let artifacts = f.service.worker_artifacts();
        let options = VolumeOperationOptions::default();
        let mut owner = artifacts.owner(&f.session, &c, workspace, &f.blobs, &options)?;
        owner.advance()?;
        owner.advance()?;
        options.cancellation.cancel();
        assert!(owner.capture().is_err());
        assert!(owner.captured.is_none());
        assert!(artifacts.receipt(&f.session, &c)?.is_none());
        let lifecycle = WorkspaceLifecycleService::new(&f.service.store);
        assert_eq!(
            lifecycle
                .operation(workspace_lifecycle::operation_id(&fence_command(
                    artifact_id(&c)
                )))?
                .unwrap()
                .phase,
            crate::workspace_lifecycle::LifecyclePhase::Started
        );
        assert_eq!(read_pending(&f.service.store)?.artifacts.len(), 1);
        Ok(())
    });
}
#[test]
fn source_drift_after_authenticated_observation_is_terminal_for_original_command() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let c = f.command(workspace, job, "source-drift");
        let artifacts = f.service.worker_artifacts();
        fs::write(
            workspace.root().join("app.txt"),
            b"changed after saved observation\n",
        )
        .unwrap();
        let mut owner = artifacts.owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        owner.advance()?;
        owner.advance()?;
        assert!(owner.advance().is_err());
        assert!(owner.progress().reconciliation_required);
        assert!(owner.advance().is_err());
        assert!(owner.captured.is_none());
        assert!(artifacts.record(&f.session, artifact_id(&c))?.is_none());
        Ok(())
    });
}
#[test]
fn byte_screening_rejects_output_without_redaction_or_blob_publication() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        fs::write(
            workspace.root().join("secret.txt"),
            b"-----BEGIN PRIVATE KEY-----\nnot-a-real-key\n-----END PRIVATE KEY-----\n",
        )
        .unwrap();
        let c = f.command(workspace, job, "screened");
        let artifacts = f.service.worker_artifacts();
        let mut owner = artifacts.owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        owner.advance()?;
        owner.advance()?;
        owner.advance()?;
        assert!(owner.advance().is_err());
        assert!(owner.journal.as_ref().unwrap().artifact.is_none());
        assert!(artifacts.record(&f.session, artifact_id(&c))?.is_none());
        assert!(fs::read(workspace.root().join("secret.txt"))
            .unwrap()
            .starts_with(b"-----BEGIN PRIVATE KEY-----"));
        Ok(())
    });
}

#[test]
fn early_lifecycle_ack_failure_cannot_reclaim_or_read_on_new_owner() {
    for started in [false, true] {
        let f = Fixture::new();
        f.prepared(|workspace, job| {
            let c = f.command(workspace, job, "early-ack");
            let artifacts = f.service.worker_artifacts();
            {
                let mut owner = artifacts.owner(
                    &f.session,
                    &c,
                    workspace,
                    &f.blobs,
                    &VolumeOperationOptions::default(),
                )?;
                owner.advance()?;
                owner.fail_lifecycle_ack = Some(started);
                assert!(matches!(owner.advance(), Err(Error::Persistence(_))));
                assert!(owner.progress().reconciliation_required);
                assert!(owner.progress().lifecycle_claim_may_exist);
                assert!(owner.advance().is_err());
                assert!(owner.captured.is_none());
            }
            let life = WorkspaceLifecycleService::new(&f.service.store);
            let before = life.snapshot()?;
            let operation = life
                .operation(workspace_lifecycle::operation_id(&fence_command(
                    artifact_id(&c),
                )))?
                .unwrap();
            assert_eq!(
                operation.phase,
                if started {
                    crate::workspace_lifecycle::LifecyclePhase::Started
                } else {
                    crate::workspace_lifecycle::LifecyclePhase::Intent
                }
            );
            let mut retry = artifacts.owner(
                &f.session,
                &c,
                workspace,
                &f.blobs,
                &VolumeOperationOptions::default(),
            )?;
            assert!(retry.advance().is_err());
            assert!(!retry.lifecycle_attempted);
            assert_eq!(life.snapshot()?.revision, before.revision);
            assert!(retry.progress().lifecycle_claim_may_exist);
            Ok(())
        });
    }
}
#[test]
fn progress_distinguishes_inert_pending_rejected_and_acknowledged_reservation() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let c = f.command(workspace, job, "truthful-progress");
        let artifacts = f.service.worker_artifacts();
        let mut owner = artifacts.owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        let initial = owner.progress();
        assert_eq!(initial.phase, ArtifactPhase::NotStarted);
        assert!(
            !initial.persistence_pending
                && !initial.reconciliation_required
                && !initial.has_committed_record
                && !initial.lifecycle_claim_may_exist
        );
        owner.fail_ack_revision = Some(1);
        assert!(matches!(owner.advance(), Err(Error::Persistence(_))));
        let unknown = owner.progress();
        assert_eq!(unknown.phase, ArtifactPhase::NotStarted);
        assert!(unknown.persistence_pending);
        assert!(!unknown.lifecycle_claim_may_exist);
        owner.advance()?;
        assert_eq!(owner.progress().phase, ArtifactPhase::Reserved);
        assert!(!owner.progress().persistence_pending && !owner.progress().has_committed_record);
        let mut wrong = c.clone();
        wrong.command_id = "invalid-job-progress".into();
        wrong.job_id = Uuid::new_v4();
        let mut rejected = artifacts.owner(
            &f.session,
            &wrong,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        assert!(rejected.advance().is_err());
        assert_eq!(rejected.progress().phase, ArtifactPhase::NotStarted);
        assert!(
            !rejected.progress().reconciliation_required
                && !rejected.progress().lifecycle_claim_may_exist
        );
        Ok(())
    });
}
#[test]
fn historical_numeric_overflow_and_wrong_full_observation_identity_fail_closed() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let c = f.command(workspace, job, "historical-shape");
        let artifacts = f.service.worker_artifacts();
        let mut owner = artifacts.owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        owner.advance()?;
        let mut malformed = owner.journal.clone().unwrap();
        malformed.request["expected_artifact_revision"] = json(&u64::MAX)?;
        malformed.request_digest = digest(&malformed.request)?;
        assert!(ledger::validate_for_test(&malformed).is_err());
        malformed = owner.journal.clone().unwrap();
        malformed.request["observation"]["expected_revision"] = json(&u64::MAX)?;
        malformed.request_digest = digest(&malformed.request)?;
        assert!(ledger::validate_for_test(&malformed).is_err());
        // Original command payload reuse changes are rejected even if they retain
        // exactly the same workspace ID and point at genuine saved observation.
        let mut changed = c.clone();
        changed.observation.command_id = "different-original-observation".into();
        assert!(artifacts.receipt(&f.session, &changed).is_err());
        Ok(())
    });
}
#[test]
fn strict_preliminary_output_observation_rejects_packs_redirects_and_case_metadata() {
    for relative in [
        "objects/pack/pack-fixture.pack",
        "objects/Pack/pack-fixture.pack",
        "objects/info/Alternates",
    ] {
        let f = Fixture::new();
        f.prepared(|workspace, job| {
            let c = f.command(workspace, job, "preliminary-layout");
            let artifacts = f.service.worker_artifacts();
            let path = workspace.root().join(".git").join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"must be rejected before decode or redirect").unwrap();
            let baseline = CaptureArchiveService::new(&f.service.store)
                .record(
                    workspace_lifecycle::WorkspaceLifecycleService::new(&f.service.store)
                        .snapshot()?
                        .allocations[&workspace.binding().workspace_id]
                        .capture_id,
                )?
                .unwrap()
                .open(&f.blobs)?;
            let strict = codeswitch_workspace::observe_worker_output_tree(
                &baseline,
                workspace.snapshot().repository.as_ref().unwrap(),
                workspace.directory_fd(),
                EditedTreeLimits::default(),
                &VolumeOperationOptions::default().cancellation,
            );
            assert!(matches!(
                strict,
                Err(codeswitch_workspace::Error::Unsupported(_))
            ));
            let mut owner = artifacts.owner(
                &f.session,
                &c,
                workspace,
                &f.blobs,
                &VolumeOperationOptions::default(),
            )?;
            owner.advance()?;
            owner.advance()?;
            assert!(owner.advance().is_err());
            assert!(owner.captured.is_none());
            assert!(artifacts.receipt(&f.session, &c)?.is_none());
            Ok(())
        });
    }
}

thread_local! { static PROJECTIONS: std::cell::RefCell<std::collections::BTreeMap<String,Option<codeswitch_storage::Projection>>> = const { std::cell::RefCell::new(std::collections::BTreeMap::new()) }; }
pub(super) fn projection_override(key: &str) -> Option<Option<codeswitch_storage::Projection>> {
    PROJECTIONS.with(|p| p.borrow().get(key).cloned())
}
struct ProjectionOverride;
impl ProjectionOverride {
    fn set(key: String, value: Option<codeswitch_storage::Projection>) -> Self {
        PROJECTIONS.with(|p| {
            assert!(p.borrow().is_empty());
            p.borrow_mut().insert(key, value);
        });
        Self
    }
}
impl Drop for ProjectionOverride {
    fn drop(&mut self) {
        PROJECTIONS.with(|p| p.borrow_mut().clear());
    }
}
#[test]
fn preserved_later_receipts_reject_rollback_missing_journal_head_and_pending_index() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let c = f.command(workspace, job, "rollback-one");
        let artifacts = f.service.worker_artifacts();
        let mut owner = artifacts.owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        owner.advance()?;
        let id = artifact_id(&c);
        let journal_key = ledger::journal_key(id);
        let early = f.service.store.load_projection(&journal_key).unwrap();
        let pending = f
            .service
            .store
            .load_projection("worker.artifact.pending.v1")
            .unwrap();
        finish(&mut owner);
        {
            let _x = ProjectionOverride::set(journal_key.clone(), early);
            assert!(artifacts.record(&f.session, id).is_err());
        }
        {
            let _x = ProjectionOverride::set(journal_key, None);
            assert!(artifacts.record(&f.session, id).is_err());
        }
        {
            let _x = ProjectionOverride::set("worker.artifact.pending.v1".into(), pending);
            assert!(read_pending(&f.service.store).is_err());
        }
        {
            let _x = ProjectionOverride::set("worker.artifact.pending.v1".into(), None);
            assert!(read_pending(&f.service.store).is_err());
        }
        let headkey = head_key(workspace.binding().workspace_id);
        let head = f.service.store.load_projection(&headkey).unwrap();
        let next = f.command(workspace, job, "rollback-two");
        let mut next_owner = artifacts.owner(
            &f.session,
            &next,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        finish(&mut next_owner);
        {
            let _x = ProjectionOverride::set(headkey, head);
            assert!(artifacts
                .list(&f.session, workspace.binding().workspace_id, None, 16)
                .is_err());
        }
        assert_eq!(
            artifacts
                .list(&f.session, workspace.binding().workspace_id, None, 1)?
                .next_before_revision,
            Some(2)
        );
        assert_eq!(
            artifacts
                .list(&f.session, workspace.binding().workspace_id, Some(2), 1)?
                .items[0]
                .record
                .artifact_id,
            id
        );
        Ok(())
    });
}
#[test]
fn restart_history_requires_current_reader_core_and_cannot_recreate_live_owner() {
    let f = Fixture::new();
    let mut command = None;
    let mut recorded = None;
    f.prepared(|workspace, job| {
        let c = f.command(workspace, job, "restart-history");
        let artifacts = f.service.worker_artifacts();
        let mut owner = artifacts.owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        recorded = Some(finish(&mut owner));
        command = Some(c);
        Ok(())
    });
    let command = command.unwrap();
    let receipt = recorded.unwrap();
    assert_eq!(
        fs::read(f.source.join("app.txt")).unwrap(),
        b"original captured bytes\n"
    );
    let reopened = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
    let session = reopened.begin_execution_lifecycle().unwrap();
    let artifacts = reopened.worker_artifacts();
    assert!(artifacts.receipt(&f.session, &command).is_err());
    assert!(artifacts
        .record(&f.session, receipt.record.artifact_id)
        .is_err());
    assert!(artifacts
        .list(
            &f.session,
            receipt.record.source.allocation.binding.workspace_id,
            None,
            16
        )
        .is_err());
    let before = reopened
        .store
        .replay(
            &format!("worker-artifact:{}", receipt.record.artifact_id),
            0,
            10,
        )
        .unwrap()
        .len();
    assert_eq!(
        json(
            &artifacts
                .receipt(&session, &command)
                .unwrap()
                .unwrap()
                .record
        )
        .unwrap(),
        json(&receipt.record).unwrap()
    );
    assert_eq!(
        artifacts
            .open(&session, receipt.record.artifact_id, &f.blobs)
            .unwrap()
            .file_count(),
        1
    );
    let status = artifacts.status(&session, &command).unwrap().unwrap();
    assert!(!status.reconciliation_required && !status.lifecycle_claim_may_exist);
    assert_eq!(
        reopened
            .store
            .replay(
                &format!("worker-artifact:{}", receipt.record.artifact_id),
                0,
                10
            )
            .unwrap()
            .len(),
        before
    );
}

#[path = "../artifact_check_requests_tests.rs"]
mod artifact_check_requests;

#[path = "../validation_workspace_tests.rs"]
mod validation_workspace;

#[path = "../integration_candidate_tests.rs"]
mod integration_candidate;

#[path = "../artifact_consumption_tests.rs"]
mod artifact_consumption;

#[path = "inventory_tests.rs"]
mod inventory;

pub(super) fn legacy_artifact_commits() -> bool {
    inventory::legacy_commits()
}
