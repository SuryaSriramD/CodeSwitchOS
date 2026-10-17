// Real encrypted project/capture/plan/jobs and synthetic volume backends.
// Fixture setup follows the existing worker-artifact integration fixture.
use super::*;
#[path = "integration_application_tests.rs"]
mod application_tests;
#[path = "integration_application_review_history_tests.rs"]
mod history_tests;
use crate::managed_workspace::{
    HeldWorkspaceMount, ManagedWorkspaceExecution, WorkspaceMountBackend,
};
use crate::plan_desktop::ProductionSelectionRequest;
use crate::worker_artifact::{
    ArtifactPhase, WorkerArtifactCommand, WorkerArtifactOwner, WorkerArtifactReceipt,
    WorkerArtifactRecord,
};
use crate::workspace_jobs::{PrepareAssignmentWorkspaceRequest, WorkspacePreparationView};
use crate::workspace_lifecycle::WorkspaceLifecycleService;
use crate::workspace_observation::ObservationCommand;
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
        Self::with_dependency(false)
    }
    fn with_dependency(dependent: bool) -> Self {
        let temp = tempfile::tempdir().unwrap();
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let source = temp.path().join("source");
        fs::create_dir(&source).unwrap();
        git2::Repository::init(&source).unwrap();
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
            expected_artifact_revision: 0,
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

fn candidate(f: &Fixture) -> ApplicationReviewRequest {
    let artifacts: Vec<WorkerArtifactRecord> = (0..2)
        .map(|i| {
            let job = f.create(i);
            let fake = f.fake(job.job_id);
            let mut result = None;
            f.service
                .assignment_workspaces()
                .with_prepared_backends(
                    &f.session,
                    job.job_id,
                    &f.blobs,
                    &VolumeOperationOptions::default(),
                    (fake.clone(), fake.clone(), fake),
                    |workspace| {
                        if i == 0 {
                            fs::write(
                                workspace.root().join("app.txt"),
                                b"review candidate content\n",
                            )
                            .unwrap();
                        } else {
                            fs::write(workspace.root().join("new.bin"), [0, 255, 10]).unwrap();
                        }
                        let c = f.command(workspace, job.job_id, &format!("review-output-{i}"));
                        let mut owner = f.service.worker_artifacts().owner(
                            &f.session,
                            &c,
                            workspace,
                            &f.blobs,
                            &VolumeOperationOptions::default(),
                        )?;
                        result = Some(finish(&mut owner).record);
                        Ok(())
                    },
                )
                .unwrap();
            result.unwrap()
        })
        .collect();
    let team = PlanRegistry::new(&f.service.store)
        .snapshot(artifacts[0].source.job.team_id)
        .unwrap()
        .unwrap();
    let approved = team.approved.unwrap();
    let r = IntegrationCandidateRequest {
        command_id: Uuid::new_v4(),
        selection: f.requests[0].selection.clone(),
        expected_project_revision: f
            .service
            .project_catalog(&f.session)
            .unwrap()
            .project_revision,
        expected_team_revision: team.revision,
        approved_plan_revision: approved.revision,
        approved_plan_hash: approved.content_hash,
        artifacts: std::array::from_fn(|i| IntegrationArtifactPin {
            assignment_id: artifacts[i].source.job.request.assignment_id,
            assignment_generation: artifacts[i].source.job.request.assignment_generation,
            artifact: ArtifactCheckPin::from_record(&artifacts[i]),
        }),
    };
    let receipt = match f
        .service
        .integration_candidates()
        .prepare_user(&f.session, &r, &VolumeCancellation::default())
        .unwrap()
    {
        IntegrationCandidatePreparation::Prepared(mut p) => p.publish(&f.blobs).unwrap(),
        _ => panic!("fresh candidate"),
    };
    ApplicationReviewRequest {
        command_id: Uuid::new_v4(),
        project_id: r.selection.expected_project_id,
        candidate_id: r.command_id,
        expected_revision: 1,
        expected_merge_digest: receipt.record.merge_digest,
    }
}
fn inputs<'a>(
    f: &'a Fixture,
    r: &ApplicationReviewRequest,
    options: &VolumeOperationOptions,
) -> Box<AuthenticatedApplicationReviewInputs<'a>> {
    match f
        .service
        .integration_candidates()
        .review_inputs(&f.session, r, &f.blobs, options)
        .unwrap()
    {
        ApplicationReviewStart::Inputs(i) => i,
        _ => panic!("fresh inputs"),
    }
}
fn sample<'i, 's>(
    i: &'i mut AuthenticatedApplicationReviewInputs<'s>,
) -> Box<PreparedApplicationReview<'i, 's>> {
    match i.prepare_review_user().unwrap() {
        ApplicationReviewPreparation::Prepared(p) => p,
        _ => panic!("original sample"),
    }
}
fn ready(p: &mut PreparedApplicationReview<'_, '_>, blobs: &BlobStore) -> ApplicationReviewReceipt {
    for _ in 0..12 {
        let r = p.advance(blobs).unwrap();
        if r.phase == ApplicationReviewPhase::Ready {
            return r;
        }
    }
    panic!("bounded publication failed")
}
fn open_review(f: &Fixture, r: &ApplicationReviewRequest) -> SavedApplicationReview {
    f.service
        .integration_candidates()
        .open_application_review(&f.session, r, &f.blobs, &VolumeOperationOptions::default())
        .unwrap()
}
#[derive(Default)]
struct HookReset;
impl Drop for HookReset {
    fn drop(&mut self) {
        hooks::FAIL_BEFORE_COMMIT.set(0);
        hooks::LOSE_ACK.set(0);
        hooks::FAIL_BEFORE_PUT.set(false);
        hooks::STOP_AFTER_PUT.set(false);
        ledger::PROJECTION.replace(None);
    }
}
fn blob_names(f: &Fixture) -> Vec<std::ffi::OsString> {
    let mut names = fs::read_dir(f._temp.path().join("blobs"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect::<Vec<_>>();
    names.sort();
    names
}
fn stop_plan(f: &Fixture, r: &ApplicationReviewRequest) {
    let record = authenticated_preparation_source(&f.service.store, r.project_id, r.candidate_id)
        .unwrap()
        .record;
    let team = PlanRegistry::new(&f.service.store)
        .snapshot(record.request.selection.expected_team_id)
        .unwrap()
        .unwrap();
    PlanRegistry::new(&f.service.store)
        .execute(
            &f.session,
            &crate::plans::PlanCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: team.revision,
                team_id: team.team_id,
                actor: crate::plans::PlanActor::User,
                operation: crate::plans::PlanOperation::Stop,
            },
        )
        .unwrap();
}
#[test]
fn saved_review_real_encrypted_roundtrip_classifies_without_application() {
    let f = Fixture::new();
    let r = candidate(&f);
    let before = fs::read(f.source.join("app.txt")).unwrap();
    let index = fs::read(f.source.join(".git/index")).ok();
    let head = fs::read(f.source.join(".git/HEAD")).unwrap();
    let mut i = inputs(&f, &r, &VolumeOperationOptions::default());
    let mut p = sample(&mut i);
    let receipt = ready(&mut p, &f.blobs);
    assert!(!receipt.application_available);
    assert_eq!(receipt.change_count, Some(2));
    drop(p);
    drop(i);
    let saved = open_review(&f, &r);
    let page = saved.page(&f.service, &f.session, 0).unwrap();
    assert_eq!(page.changes.len(), 2);
    assert_eq!(page.next_after, None);
    let attrs = saved
        .before_xattrs(
            &f.service,
            &f.session,
            0,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        digest_bytes(&attrs),
        page.changes[0]
            .before
            .as_ref()
            .unwrap()
            .caller_accessible_xattrs
            .sha256
    );
    assert!(saved
        .before_xattrs(
            &f.service,
            &f.session,
            1,
            &f.blobs,
            &VolumeOperationOptions::default()
        )
        .unwrap()
        .is_none());
    let observation = saved
        .classify_current_checkout(&f.service, &f.session, &VolumeOperationOptions::default())
        .unwrap();
    assert!(!observation.can_resume && !observation.proves_effect_execution);
    assert!(saved
        .current_inputs_available(&f.service, &f.session)
        .unwrap());
    assert_eq!(before, fs::read(f.source.join("app.txt")).unwrap());
    assert_eq!(index, fs::read(f.source.join(".git/index")).ok());
    assert_eq!(head, fs::read(f.source.join(".git/HEAD")).unwrap());
}
#[test]
fn saved_review_expected_references_are_durable_before_any_new_put() {
    let _reset = HookReset;
    let f = Fixture::new();
    let r = candidate(&f);
    let before = blob_names(&f);
    hooks::PUTS.set(0);
    let mut i = inputs(&f, &r, &VolumeOperationOptions::default());
    let mut p = sample(&mut i);
    assert_eq!(
        p.advance(&f.blobs).unwrap().phase,
        ApplicationReviewPhase::Planned
    );
    assert_eq!(hooks::PUTS.get(), 0);
    assert_eq!(blob_names(&f), before);
    let saved = ledger::read(&f.service, &r).unwrap().unwrap();
    let plan = saved.record.plan.as_ref().unwrap();
    assert!(plan.ordered_refs().all(|b| f.blobs.get(b).is_err()));
    let inventory = f
        .service
        .store
        .project_deletion_inventory(&r.project_id.to_string())
        .unwrap();
    let value = serde_json::to_string(&inventory).unwrap();
    for b in plan.ordered_refs() {
        assert!(value.contains(&b.hash));
    }
    ready(&mut p, &f.blobs);
    assert!(plan.ordered_refs().all(|b| f.blobs.get(b).is_ok()));
}
#[test]
fn saved_review_intent_failure_and_lost_ack_do_not_repeat_sampling() {
    let _reset = HookReset;
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = inputs(&f, &r, &VolumeOperationOptions::default());
    hooks::SAMPLES.set(0);
    hooks::FAIL_BEFORE_COMMIT.set(1);
    assert!(i.prepare_review_user().is_err());
    assert_eq!(hooks::SAMPLES.get(), 0);
    hooks::LOSE_ACK.set(1);
    assert!(i.prepare_review_user().is_err());
    assert_eq!(hooks::SAMPLES.get(), 0);
    let mut p = sample(&mut i);
    ready(&mut p, &f.blobs);
    assert_eq!(hooks::SAMPLES.get(), 1);
    drop(p);
    assert!(i.prepare_review_user().is_err());
    assert_eq!(hooks::SAMPLES.get(), 1);
}
#[test]
fn saved_review_plan_ack_after_stop_performs_no_blob_write() {
    let _reset = HookReset;
    let f = Fixture::new();
    let r = candidate(&f);
    let options = VolumeOperationOptions::default();
    let mut i = inputs(&f, &r, &options);
    let mut p = sample(&mut i);
    hooks::PUTS.set(0);
    hooks::LOSE_ACK.set(2);
    assert!(p.advance(&f.blobs).is_err());
    options.cancellation.cancel();
    assert_eq!(
        p.advance(&f.blobs).unwrap().phase,
        ApplicationReviewPhase::Planned
    );
    assert_eq!(hooks::PUTS.get(), 0);
    assert!(p.advance(&f.blobs).is_err());
}
#[test]
fn saved_review_final_ack_after_stop_and_new_reader_core_is_historical() {
    let _reset = HookReset;
    let f = Fixture::new();
    let r = candidate(&f);
    let options = VolumeOperationOptions::default();
    let mut i = inputs(&f, &r, &options);
    let mut p = sample(&mut i);
    assert_eq!(p.advance(&f.blobs).unwrap().revision, 2);
    let n = p.record.plan.as_ref().unwrap().ordered_refs().count();
    for _ in 0..n {
        p.advance(&f.blobs).unwrap();
    }
    hooks::LOSE_ACK.set(3);
    assert!(p.advance(&f.blobs).is_err());
    options.cancellation.cancel();
    let got = p.advance(&f.blobs).unwrap();
    assert_eq!(got.phase, ApplicationReviewPhase::Ready);
    assert_eq!(p.advance(&f.blobs).unwrap().source, got.source);
    drop(p);
    drop(i);
    let reopened = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
    let core = reopened.begin_execution_lifecycle().unwrap();
    let saved = reopened
        .integration_candidates()
        .open_application_review(&core, &r, &f.blobs, &VolumeOperationOptions::default())
        .unwrap();
    assert_eq!(saved.receipt().source, got.source);
}
#[test]
fn saved_review_stopped_put_retains_expected_references_and_never_rearms() {
    let _reset = HookReset;
    let f = Fixture::new();
    let r = candidate(&f);
    let options = VolumeOperationOptions::default();
    let mut i = inputs(&f, &r, &options);
    let mut p = sample(&mut i);
    p.advance(&f.blobs).unwrap();
    hooks::STOP_AFTER_PUT.set(true);
    assert!(p.advance(&f.blobs).is_err());
    let saved = ledger::read(&f.service, &r).unwrap().unwrap();
    assert_eq!(saved.record.revision, 2);
    assert!(saved
        .record
        .plan
        .as_ref()
        .unwrap()
        .ordered_refs()
        .any(|b| f.blobs.get(b).is_ok()));
    let before = hooks::PUTS.get();
    assert!(p.advance(&f.blobs).is_err());
    assert_eq!(hooks::PUTS.get(), before);
    drop(p);
    drop(i);
    assert!(matches!(
        f.service
            .integration_candidates()
            .review_inputs(&f.session, &r, &f.blobs, &VolumeOperationOptions::default())
            .unwrap(),
        ApplicationReviewStart::Existing(_)
    ));
    assert!(f
        .service
        .integration_candidates()
        .open_application_review(&f.session, &r, &f.blobs, &VolumeOperationOptions::default())
        .is_err());
}
#[test]
fn saved_review_commit_rejection_and_blob_retry_preserve_exact_sample() {
    let _reset = HookReset;
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = inputs(&f, &r, &VolumeOperationOptions::default());
    hooks::SAMPLES.set(0);
    let mut p = sample(&mut i);
    hooks::FAIL_BEFORE_COMMIT.set(2);
    let before = blob_names(&f);
    assert!(p.advance(&f.blobs).is_err());
    assert_eq!(blob_names(&f), before);
    let original = p.pending.as_ref().unwrap().plan.clone();
    p.advance(&f.blobs).unwrap();
    hooks::FAIL_BEFORE_PUT.set(true);
    assert!(p.advance(&f.blobs).is_err());
    ready(&mut p, &f.blobs);
    assert_eq!(p.record.plan, original);
    assert_eq!(hooks::SAMPLES.get(), 1);
}
#[test]
fn saved_review_original_deadline_includes_decode_and_sample_retries() {
    let _reset = HookReset;
    let f = Fixture::new();
    let r = candidate(&f);
    let expired = VolumeOperationOptions {
        timeout: Duration::from_nanos(1),
        ..VolumeOperationOptions::default()
    };
    assert!(f
        .service
        .integration_candidates()
        .review_inputs(&f.session, &r, &f.blobs, &expired)
        .is_err());
    assert!(ledger::read(&f.service, &r).unwrap().is_none());
    let mut i = inputs(&f, &r, &VolumeOperationOptions::default());
    i.budget.deadline = Instant::now();
    hooks::SAMPLES.set(0);
    assert!(i.prepare_review_user().is_err());
    assert_eq!(hooks::SAMPLES.get(), 0);
    assert!(i.prepare_review_user().is_err());
}
#[test]
fn saved_review_fresh_input_drift_blocks_sample_but_plan_stop_keeps_saved_history() {
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = inputs(&f, &r, &VolumeOperationOptions::default());
    let mut p = sample(&mut i);
    p.advance(&f.blobs).unwrap();
    stop_plan(&f, &r);
    ready(&mut p, &f.blobs);
    drop(p);
    drop(i);
    let saved = open_review(&f, &r);
    assert!(!saved
        .current_inputs_available(&f.service, &f.session)
        .unwrap());
    let mut other = r.clone();
    other.command_id = Uuid::new_v4();
    assert!(f
        .service
        .integration_candidates()
        .review_inputs(
            &f.session,
            &other,
            &f.blobs,
            &VolumeOperationOptions::default()
        )
        .is_err());
}
#[test]
fn saved_review_input_change_between_load_and_intent_prevents_sampling() {
    let _reset = HookReset;
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = inputs(&f, &r, &VolumeOperationOptions::default());
    stop_plan(&f, &r);
    hooks::SAMPLES.set(0);
    assert!(i.prepare_review_user().is_err());
    assert_eq!(hooks::SAMPLES.get(), 0);
    assert!(ledger::read(&f.service, &r).unwrap().is_none());
}
#[test]
fn saved_review_checkout_sample_failure_is_one_shot_without_blob_or_intent_rewrite() {
    let _reset = HookReset;
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = inputs(&f, &r, &VolumeOperationOptions::default());
    fs::write(f.source.join("app.txt"), "external user edit").unwrap();
    hooks::SAMPLES.set(0);
    let before = blob_names(&f);
    assert!(i.prepare_review_user().is_err());
    assert_eq!(hooks::SAMPLES.get(), 1);
    fs::write(f.source.join("app.txt"), "original captured bytes\n").unwrap();
    assert!(i.prepare_review_user().is_err());
    assert_eq!(hooks::SAMPLES.get(), 1);
    assert_eq!(before, blob_names(&f));
    assert_eq!(
        ledger::read(&f.service, &r)
            .unwrap()
            .unwrap()
            .record
            .revision,
        1
    );
}
#[test]
fn saved_review_same_command_changed_payload_and_rolled_back_heads_are_rejected() {
    let _reset = HookReset;
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = inputs(&f, &r, &VolumeOperationOptions::default());
    let mut p = sample(&mut i);
    let intent = f.service.store.load_projection(&ledger::key(&r)).unwrap();
    ready(&mut p, &f.blobs);
    let mut changed = r.clone();
    changed.expected_merge_digest = "f".repeat(64);
    assert!(f
        .service
        .integration_candidates()
        .application_review_receipt(&f.session, &changed)
        .is_err());
    ledger::PROJECTION.replace(Some((ledger::key(&r), intent)));
    assert!(ledger::read(&f.service, &r).is_err());
    ledger::PROJECTION.replace(Some((ledger::key(&r), None)));
    assert!(ledger::read(&f.service, &r).is_err());
}
#[test]
fn saved_review_source_proof_loss_rejects_history_after_ready() {
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = inputs(&f, &r, &VolumeOperationOptions::default());
    let mut p = sample(&mut i);
    ready(&mut p, &f.blobs);
    drop(p);
    drop(i);
    let key = super::super::ledger::record_key(r.project_id, r.candidate_id);
    let old = f.service.store.load_projection(&key).unwrap().unwrap();
    f.service
        .store
        .commit(
            &key,
            old.revision,
            "alter-candidate",
            &serde_json::json!({}),
            &[],
        )
        .unwrap();
    assert!(f
        .service
        .integration_candidates()
        .application_review_receipt(&f.session, &r)
        .is_err());
}
#[test]
fn saved_review_existing_ack_precedes_cancelled_new_options_without_reobservation() {
    let _reset = HookReset;
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = inputs(&f, &r, &VolumeOperationOptions::default());
    let mut p = sample(&mut i);
    let receipt = ready(&mut p, &f.blobs);
    drop(p);
    drop(i);
    let cancelled = VolumeOperationOptions::default();
    cancelled.cancellation.cancel();
    hooks::SAMPLES.set(0);
    let ApplicationReviewStart::Existing(old) = f
        .service
        .integration_candidates()
        .review_inputs(&f.session, &r, &f.blobs, &cancelled)
        .unwrap()
    else {
        panic!("historical ACK")
    };
    assert_eq!(old.source, receipt.source);
    assert_eq!(hooks::SAMPLES.get(), 0);
}
#[test]
fn saved_review_newly_created_target_stays_unknown_and_pages_reject_wrong_offsets() {
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = inputs(&f, &r, &VolumeOperationOptions::default());
    let mut p = sample(&mut i);
    ready(&mut p, &f.blobs);
    drop(p);
    drop(i);
    let saved = open_review(&f, &r);
    assert!(saved.page(&f.service, &f.session, 1).is_err());
    fs::write(f.source.join("new.bin"), [0, 255, 10]).unwrap();
    let result = saved
        .classify_current_checkout(&f.service, &f.session, &VolumeOperationOptions::default())
        .unwrap();
    assert!(!result.can_resume && !result.proves_effect_execution);
    assert!(serde_json::to_string(&result).unwrap().contains("unknown"));
}
#[test]
fn saved_review_incomplete_restart_reports_missing_blobs_without_owner() {
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = inputs(&f, &r, &VolumeOperationOptions::default());
    let mut p = sample(&mut i);
    p.advance(&f.blobs).unwrap();
    drop(p);
    drop(i);
    let reopened = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
    let core = reopened.begin_execution_lifecycle().unwrap();
    let view = reopened
        .integration_candidates()
        .inspect_application_review(&core, &r, &f.blobs, &VolumeOperationOptions::default())
        .unwrap();
    assert_eq!(view.receipt.phase, ApplicationReviewPhase::Planned);
    assert!(!view.owner_available && !view.planned_streams_authenticated);
    assert!(view
        .blobs
        .iter()
        .any(|b| b.status == ApplicationReviewBlobStatus::Missing));
    assert!(view
        .blobs
        .iter()
        .any(|b| b.status == ApplicationReviewBlobStatus::Verified));
    assert!(matches!(
        reopened
            .integration_candidates()
            .review_inputs(&core, &r, &f.blobs, &VolumeOperationOptions::default())
            .unwrap(),
        ApplicationReviewStart::Existing(_)
    ));
}
#[test]
fn saved_review_ready_rechecks_all_persisted_chunks_after_earlier_puts() {
    let _reset = HookReset;
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = inputs(&f, &r, &VolumeOperationOptions::default());
    let mut p = sample(&mut i);
    p.advance(&f.blobs).unwrap();
    let n = p.record.plan.as_ref().unwrap().ordered_refs().count();
    for _ in 0..n {
        p.advance(&f.blobs).unwrap();
    }
    let first = p
        .record
        .plan
        .as_ref()
        .unwrap()
        .ordered_refs()
        .next()
        .unwrap();
    let path = f
        ._temp
        .path()
        .join("blobs")
        .join(format!("{}.blob", first.hash));
    let original = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    assert!(p.advance(&f.blobs).is_err());
    assert_eq!(
        ledger::read(&f.service, &r)
            .unwrap()
            .unwrap()
            .record
            .revision,
        2
    );
    fs::write(&path, b"tampered encrypted payload").unwrap();
    assert!(p.advance(&f.blobs).is_err());
    assert!(f
        .service
        .integration_candidates()
        .inspect_application_review(&f.session, &r, &f.blobs, &VolumeOperationOptions::default())
        .is_err());
    fs::write(&path, original).unwrap();
    assert_eq!(
        p.advance(&f.blobs).unwrap().phase,
        ApplicationReviewPhase::Ready
    );
}
#[test]
fn saved_review_ready_ack_is_history_even_if_payload_later_disappears() {
    let _reset = HookReset;
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = inputs(&f, &r, &VolumeOperationOptions::default());
    let mut p = sample(&mut i);
    p.advance(&f.blobs).unwrap();
    let n = p.record.plan.as_ref().unwrap().ordered_refs().count();
    for _ in 0..n {
        p.advance(&f.blobs).unwrap();
    }
    hooks::LOSE_ACK.set(3);
    assert!(p.advance(&f.blobs).is_err());
    let first = p
        .record
        .plan
        .as_ref()
        .unwrap()
        .ordered_refs()
        .next()
        .unwrap();
    let path = f
        ._temp
        .path()
        .join("blobs")
        .join(format!("{}.blob", first.hash));
    fs::remove_file(path).unwrap();
    p.stop_token().cancel();
    let before = hooks::PUTS.get();
    assert_eq!(
        p.advance(&f.blobs).unwrap().phase,
        ApplicationReviewPhase::Ready
    );
    assert_eq!(hooks::PUTS.get(), before);
    assert!(f
        .service
        .integration_candidates()
        .open_application_review(&f.session, &r, &f.blobs, &VolumeOperationOptions::default())
        .is_err());
}
#[test]
fn saved_review_maximum_descriptor_inventory_commit_is_metadata_only() {
    // Deliberately synthetic references exercise existing SQL/receipt budgets;
    // this does not claim to write or capture 256 MiB / 4 GiB of source data.
    let f = Fixture::new();
    let r = candidate(&f);
    let i = inputs(&f, &r, &VolumeOperationOptions::default());
    let mut record = i.intent.clone();
    let reference = |label: &str, index: usize, size: u64| BlobRef {
        hash: digest_bytes(format!("{label}-{index}").as_bytes()),
        size,
    };
    record.revision = 2;
    record.capture_chunks = (0..35)
        .map(|n| {
            reference(
                "capture-metadata",
                n,
                if n == 34 { 16 } else { 8 * 1024 * 1024 },
            )
        })
        .collect();
    let metadata_bytes = 80 * 1024 * 1024;
    let directory_length = 12 + 782 * 56;
    record.plan = Some(codec::Descriptor {
        version: 1,
        metadata: codec::Stream {
            chunks: (0..5)
                .map(|n| reference("manifest-metadata", n, 16 * 1024 * 1024))
                .collect(),
            bytes: metadata_bytes,
            sha256: "a".repeat(64),
        },
        xattrs: codec::Stream {
            chunks: (0..4)
                .map(|n| reference("xattr-metadata", n, 16 * 1024 * 1024))
                .collect(),
            bytes: 64 * 1024 * 1024,
            sha256: "b".repeat(64),
        },
        manifest_digest: "c".repeat(64),
        change_count: 100_000,
        before_image_bytes: 256 * 1024 * 1024,
        before_xattr_bytes: 64 * 1024 * 1024,
        directory_offset: metadata_bytes - directory_length,
        directory_length,
        directory_hash: "d".repeat(64),
    });
    codec::validate_descriptor(record.plan.as_ref().unwrap()).unwrap();
    assert!(bounded_metadata(&record, RECORD_BYTES).unwrap());
    let inventory = ledger::inventory(&record).unwrap();
    assert_eq!(inventory.primary.resources.len(), 46);
    assert!(serde_json::to_vec(&inventory).unwrap().len() < 1024 * 1024);
    let value = json(&record).unwrap();
    let event = NewEvent::new("review-metadata-budget", "metadataOnly", value.clone());
    assert!(
        serde_json::to_vec(&(&value, &event, &inventory))
            .unwrap()
            .len()
            < 8 * 1024 * 1024
    );
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(temp.path().join("metadata.db"), &KEY).unwrap();
    let gate = store.dispatch_guard().unwrap();
    store
        .commit_with_inventory_with_dispatch(
            &gate,
            "review-metadata-budget",
            0,
            "review-metadata-budget",
            &value,
            &[event],
            &[],
            &[],
            &inventory,
        )
        .unwrap();
    drop(gate);
    let full = store
        .project_deletion_inventory(&r.project_id.to_string())
        .unwrap();
    let full_json = serde_json::to_string(&full).unwrap();
    for resource in &inventory.primary.resources {
        assert!(full_json.contains(&resource.identity));
    }
    let mut scan = store
        .begin_deletion_inventory(&r.project_id.to_string())
        .unwrap();
    let mut pages = String::new();
    for _ in 0..32 {
        let page = scan.next_page(16).unwrap();
        pages.push_str(&serde_json::to_string(&page).unwrap());
        if page.complete {
            break;
        }
    }
    for resource in &inventory.primary.resources {
        assert!(pages.contains(&resource.identity));
    }
    let mut inconsistent = record.clone();
    inconsistent.capture_chunks.push(BlobRef {
        hash: inconsistent.capture_chunks[0].hash.clone(),
        size: 1,
    });
    assert!(ledger::inventory(&inconsistent).is_err());
}
#[test]
fn saved_review_ready_rechecks_reused_capture_and_candidate_blobs() {
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = inputs(&f, &r, &VolumeOperationOptions::default());
    let mut p = sample(&mut i);
    p.advance(&f.blobs).unwrap();
    let n = p.record.plan.as_ref().unwrap().ordered_refs().count();
    for _ in 0..n {
        p.advance(&f.blobs).unwrap();
    }
    let sources = [
        p.record.capture_chunks[0].clone(),
        p.record.candidate.frozen_record.clone(),
    ];
    for reference in sources {
        let path = f
            ._temp
            .path()
            .join("blobs")
            .join(format!("{}.blob", reference.hash));
        let original = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(p.advance(&f.blobs).is_err());
        assert_eq!(
            ledger::read(&f.service, &r)
                .unwrap()
                .unwrap()
                .record
                .revision,
            2
        );
        fs::write(&path, b"replaced source cipher").unwrap();
        assert!(p.advance(&f.blobs).is_err());
        assert_eq!(
            ledger::read(&f.service, &r)
                .unwrap()
                .unwrap()
                .record
                .revision,
            2
        );
        fs::write(&path, original).unwrap();
    }
    assert_eq!(
        p.advance(&f.blobs).unwrap().phase,
        ApplicationReviewPhase::Ready
    );
}
#[test]
fn saved_review_lost_intent_ack_does_not_bypass_first_sample_admission() {
    let _reset = HookReset;
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = inputs(&f, &r, &VolumeOperationOptions::default());
    hooks::SAMPLES.set(0);
    hooks::LOSE_ACK.set(1);
    assert!(i.prepare_review_user().is_err());
    assert_eq!(
        ledger::read(&f.service, &r)
            .unwrap()
            .unwrap()
            .record
            .revision,
        1
    );
    stop_plan(&f, &r);
    assert!(i.prepare_review_user().is_err());
    assert_eq!(hooks::SAMPLES.get(), 0);
    assert_eq!(
        ledger::read(&f.service, &r)
            .unwrap()
            .unwrap()
            .record
            .revision,
        1
    );
}
#[test]
fn saved_review_lost_intent_ack_rechecks_core_and_navigation_before_sampling() {
    let _reset = HookReset;
    for replace_core in [true, false] {
        let f = Fixture::new();
        let r = candidate(&f);
        let mut i = inputs(&f, &r, &VolumeOperationOptions::default());
        hooks::SAMPLES.set(0);
        hooks::LOSE_ACK.set(1);
        assert!(i.prepare_review_user().is_err());
        if replace_core {
            f.service.begin_execution_lifecycle().unwrap();
            assert!(registered(&f.service, &f.session, r.project_id).is_err());
        } else {
            let other = f._temp.path().join("other-source");
            fs::create_dir(&other).unwrap();
            git2::Repository::init(&other).unwrap();
            let catalog = f.service.project_catalog(&f.session).unwrap();
            f.service
                .open_project_fixture(
                    &f.session,
                    &crate::service::projects::OpenProjectRequest {
                        command_id: "navigate-away".into(),
                        expected_project_id: catalog.selected_project_id,
                        expected_project_revision: catalog.project_revision,
                        expected_catalog_revision: catalog.revision,
                        operation: crate::service::projects::ProjectOpenOperation::Register {
                            name: "Other project".into(),
                            root_path: other.to_str().unwrap().into(),
                        },
                    },
                )
                .unwrap();
            assert!(registered(&f.service, &f.session, r.project_id).is_ok());
        }
        assert!(i.prepare_review_user().is_err());
        assert_eq!(hooks::SAMPLES.get(), 0);
        assert_eq!(
            ledger::read(&f.service, &r)
                .unwrap()
                .unwrap()
                .record
                .revision,
            1
        );
    }
}
