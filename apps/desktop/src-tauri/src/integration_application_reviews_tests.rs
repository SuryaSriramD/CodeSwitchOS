// Real encrypted project/capture/plan/jobs and synthetic volume backends.
// Fixture setup follows the existing worker-artifact integration fixture.
use super::*;
use codeswitch_orchestrator::managed_workspace::{
    HeldWorkspaceMount, ManagedWorkspaceExecution, WorkspaceMountBackend,
};
use codeswitch_orchestrator::plan_desktop::ProductionSelectionRequest;
use codeswitch_orchestrator::worker_artifact::{
    ArtifactPhase, WorkerArtifactCommand, WorkerArtifactOwner, WorkerArtifactReceipt,
    WorkerArtifactRecord,
};
use codeswitch_orchestrator::workspace_jobs::{
    PrepareAssignmentWorkspaceRequest, WorkspacePreparationView,
};
use codeswitch_orchestrator::workspace_lifecycle::WorkspaceLifecycleService;
use codeswitch_orchestrator::workspace_observation::ObservationCommand;
use codeswitch_orchestrator::workspace_storage::{
    KeyVaultFailure, WorkspaceKeyVault, WorkspaceVolumeBackend,
};
use codeswitch_orchestrator::workspace_storage::{VolumeBackendFailure, VolumeSlot};
use codeswitch_orchestrator::Actor;
use codeswitch_orchestrator::{
    capture_desktop::CaptureProjectBaselineRequest,
    plan_desktop::{
        ApproveProductionPlanRequest, CreateProductionTeamRequest, SaveProductionDraftRequest,
        UserAuthoredWorker,
    },
    Command, Operation,
};
use codeswitch_orchestrator::{
    execution::CoreSession, plans::PlanRegistry,
    project_checks::artifact_requests::ArtifactCheckPin, service::CoordinatorService, Error,
    Result as CoreResult,
};
use codeswitch_providers::ProviderKind;
use codeswitch_storage::{BlobStore, Store};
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
    service: Arc<CoordinatorService>,
    store: Store,
    session: Arc<CoreSession>,
    blobs: Arc<BlobStore>,
    source: PathBuf,
    root: PathBuf,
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
        let service = Arc::new(CoordinatorService::new(
            Store::open(&database, &KEY).unwrap(),
        ));
        let store = Store::open(&database, &KEY).unwrap();
        let session = Arc::new(service.begin_execution_lifecycle().unwrap());
        let blobs = Arc::new(BlobStore::open(temp.path().join("blobs"), &KEY).unwrap());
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
            store,
            session,
            blobs,
            source,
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
    ) -> CoreResult<Mount> {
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
    fn observe(&self, _: &Path, _: Uuid, _: &VolumeOperationOptions) -> CoreResult<Option<Mount>> {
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
    fn verify(&self, _: &VolumeOperationOptions) -> CoreResult<()> {
        self.verify_local_identity()
    }
    fn verify_local_identity(&self) -> CoreResult<()> {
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
            expected_lifecycle_revision: WorkspaceLifecycleService::new(&self.store)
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
        let codeswitch_orchestrator::workspace_observation::ObservationPreparation::Prepared(
            prepared,
        ) = prepared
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
            expected_lifecycle_revision: WorkspaceLifecycleService::new(&self.store)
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
    let team = PlanRegistry::new(&f.store)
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

impl Fixture {
    fn held(&self) -> Held {
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self._temp.path().join("application.lock"))
            .unwrap();
        Held {
            service: Arc::clone(&self.service),
            session: Arc::clone(&self.session),
            blobs: Arc::clone(&self.blobs),
            _app_lock: lock.into(),
        }
    }
    fn runtime(&self) -> Arc<Mutex<crate::DesktopRuntime>> {
        let held = self.held();
        Arc::new(Mutex::new(crate::DesktopRuntime {
            capture_state: Arc::new(Mutex::new(
                crate::CaptureState::restore(&held.service, &held.session).unwrap(),
            )),
            service: held.service,
            execution_session: held.session,
            blobs: held.blobs,
            capture_busy: Arc::new(AtomicBool::new(false)),
            recovery: crate::RecoveryJob::new(),
            _inbox_owner: None,
            application_directory: self._temp.path().to_owned(),
            workspace_root: self.root.clone(),
            _application_ownership: None,
            _application_lock: held._app_lock,
        }))
    }
}
struct Shutdown(Arc<CandidateBroker>);
impl Drop for Shutdown {
    fn drop(&mut self) {
        self.0.shutdown();
    }
}
fn parent() -> (Arc<CandidateBroker>, Shutdown) {
    let p = Arc::new(CandidateBroker::default());
    (Arc::clone(&p), Shutdown(p))
}
fn wait_until(
    parent: &CandidateBroker,
    request: &ApplicationReviewRequest,
    predicate: impl Fn(&ReviewOperationView) -> bool,
) -> ReviewOperationView {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let view = parent.reviews.view(request).unwrap().unwrap();
        if predicate(&view) {
            return view;
        }
        assert!(
            Instant::now() < end,
            "original worker did not reach expected state: {view:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn read_now(
    parent: &Arc<CandidateBroker>,
    held: &Held,
    request: ReviewReadRequest,
    kind: ReadKind,
    manifest: Option<String>,
) -> ReviewReadView {
    match begin_read(parent, request.clone(), kind, manifest).unwrap() {
        BeginRead::Cached(view) => view,
        BeginRead::Work(work) => {
            let result = parent.reviews.run_read(held, &work);
            parent.reviews.finish_work(work, result).unwrap()
        }
    }
}
fn saved(
    parent: &Arc<CandidateBroker>,
    f: &Fixture,
    r: &ApplicationReviewRequest,
) -> ReviewOperationView {
    start(parent, f.runtime(), r.clone()).unwrap();
    let view = wait_until(parent, r, |v| !v.owner_retained);
    assert_eq!(view.phase, OperationPhase::Ready, "{view:?}");
    assert!(!view.stop_requested && !view.in_flight && !view.retry_available);
    view
}
fn inspect_with_missing_blob(
    parent: &Arc<CandidateBroker>,
    f: &Fixture,
    held: &Held,
    request: &ApplicationReviewRequest,
) -> ReviewReadView {
    let complete = read_now(
        parent,
        held,
        ReviewReadRequest {
            request: request.clone(),
            read_id: Uuid::new_v4(),
        },
        ReadKind::Inspect,
        None,
    );
    let Some(ReviewReadResult::Inspect { inspection }) = complete.result else {
        panic!("actual inspection")
    };
    let missing = &inspection.blobs[0].reference;
    let path = f
        ._temp
        .path()
        .join("blobs")
        .join(format!("{}.blob", missing.hash));
    let encrypted = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    let sample = read_now(
        parent,
        held,
        ReviewReadRequest {
            request: request.clone(),
            read_id: Uuid::new_v4(),
        },
        ReadKind::Inspect,
        None,
    );
    fs::write(path, encrypted).unwrap();
    assert_eq!(sample.phase, ReadPhase::Complete);
    let Some(ReviewReadResult::Inspect { inspection }) = &sample.result else {
        panic!("inspection")
    };
    assert!(inspection
        .blobs
        .iter()
        .any(|b| b.status == ApplicationReviewBlobStatus::Missing));
    assert!(!inspection.owner_available);
    sample
}
fn arbitrary_request() -> ApplicationReviewRequest {
    ApplicationReviewRequest {
        command_id: Uuid::new_v4(),
        project_id: Uuid::new_v4(),
        candidate_id: Uuid::new_v4(),
        expected_revision: 1,
        expected_merge_digest: "a".repeat(64),
    }
}

#[test]
fn saved_review_desktop_real_encrypted_prepare_reopen_classify_and_wire_roundtrip() {
    let f = Fixture::new();
    let r = candidate(&f);
    let before = fs::read(f.source.join("app.txt")).unwrap();
    let (p, _shutdown) = parent();
    let phases = Arc::new(Mutex::new(BTreeMap::new()));
    let captures = Arc::clone(&phases);
    let service = Arc::clone(&f.service);
    let session = Arc::clone(&f.session);
    let request = r.clone();
    *p.reviews.hook.lock().unwrap() = Some(Arc::new(move |point| {
        if matches!(point, "sampleRetained" | "advanced") {
            let receipt = service
                .integration_candidates()
                .application_review_receipt(&session, &request)
                .unwrap()
                .unwrap();
            captures
                .lock()
                .unwrap()
                .insert(receipt.revision, serde_json::to_value(receipt).unwrap());
        }
    }));
    let ready = saved(&p, &f, &r);
    assert_eq!(fs::read(f.source.join("app.txt")).unwrap(), before);
    assert!(!f.source.join("new.bin").exists());
    assert_eq!(
        phases.lock().unwrap().keys().copied().collect::<Vec<_>>(),
        vec![1, 2]
    );
    let held = f.held();
    let inspection = read_now(
        &p,
        &held,
        ReviewReadRequest {
            request: r.clone(),
            read_id: Uuid::new_v4(),
        },
        ReadKind::Inspect,
        None,
    );
    assert_eq!(inspection.phase, ReadPhase::Complete);
    let open = read_now(
        &p,
        &held,
        ReviewReadRequest {
            request: r.clone(),
            read_id: Uuid::new_v4(),
        },
        ReadKind::Open,
        None,
    );
    assert_eq!(open.phase, ReadPhase::Complete);
    let digest = ready
        .receipt
        .as_ref()
        .unwrap()
        .manifest_digest
        .clone()
        .unwrap();
    let page = review_page(
        &p.reviews,
        &held,
        ReviewPageRequest {
            request: r.clone(),
            manifest_digest: digest.clone(),
            after: 0,
        },
    )
    .unwrap();
    assert_eq!(page.changes.len(), 2);
    let classify_id = Uuid::new_v4();
    let classify = read_now(
        &p,
        &held,
        ReviewReadRequest {
            request: r.clone(),
            read_id: classify_id,
        },
        ReadKind::Classify,
        Some(digest.clone()),
    );
    assert_eq!(classify.phase, ReadPhase::Complete);
    let classification_page = classification_page(
        &p.reviews,
        &held,
        ClassificationPageRequest {
            request: r.clone(),
            manifest_digest: digest,
            read_id: classify_id,
            after: 0,
        },
    )
    .unwrap();
    assert_eq!(classification_page.entries.len(), 2);
    let history = history_page(
        &p.reviews,
        &held,
        ReviewHistoryRequest {
            project_id: r.project_id,
            cursor_token: None,
            limit: 16,
        },
        &Deadline::new(VolumeCancellation::default(), READ_BUDGET).unwrap(),
    )
    .unwrap();
    assert_eq!(history.entries.len(), 1);
    assert_eq!(history.entries[0].receipt.as_ref().unwrap().request, r);
    let missing_inspection = inspect_with_missing_blob(&p, &f, &held, &r);
    let captured = phases.lock().unwrap().clone();
    let value = serde_json::json!({"request":r,"intent":captured.get(&1).unwrap(),"planned":captured.get(&2).unwrap(),"ready":ready,"inspection":inspection,"missingInspection":missing_inspection,"open":open,"page":page,"classification":classify,"classificationPage":classification_page,"history":history});
    assert_eq!(
        value["classification"]["result"]["summary"]["canResume"],
        false
    );
    assert_eq!(
        value["classification"]["result"]["summary"]["provesEffectExecution"],
        false
    );
    assert!(value["page"]["changes"][0]["before"]["identity"]["inode"].is_string());
    if let Some(path) = std::env::var_os("CODESWITCH_REVIEW_WIRE_OUTPUT") {
        use std::io::Write;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        file.write_all(&serde_json::to_vec_pretty(&value).unwrap())
            .unwrap();
        file.write_all(b"\n").unwrap();
    }
}
#[test]
fn saved_review_desktop_lost_prepare_reply_retains_exact_single_original_sample() {
    let f = Fixture::new();
    let r = candidate(&f);
    let (p, _shutdown) = parent();
    let samples = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = Arc::clone(&samples);
    *p.reviews.hook.lock().unwrap() = Some(Arc::new(move |point| {
        if point == "sampleRetained" {
            seen.fetch_add(1, Ordering::SeqCst);
        }
    }));
    let runtime = f.runtime();
    let _lost = start(&p, Arc::clone(&runtime), r.clone()).unwrap();
    let retry = start(&p, runtime, r.clone()).unwrap();
    assert_eq!(retry.request, r);
    let done = wait_until(&p, &r, |v| !v.owner_retained);
    assert_eq!(done.phase, OperationPhase::Ready);
    assert_eq!(samples.load(Ordering::SeqCst), 1);
    assert!(p.reviews.control(&r, false).is_err());
    let mut changed = r.clone();
    changed.expected_merge_digest = "b".repeat(64);
    assert!(p.reviews.view(&changed).is_err());
}
#[test]
fn saved_review_desktop_stop_before_runtime_capture_is_independent_and_idempotent() {
    let f = Fixture::new();
    let r = candidate(&f);
    let (p, _shutdown) = parent();
    let runtime = f.runtime();
    let held_runtime = runtime.lock().unwrap();
    start(&p, Arc::clone(&runtime), r.clone()).unwrap();
    let stopped = p.reviews.control(&r, true).unwrap();
    let again = p.reviews.control(&r, true).unwrap();
    assert_eq!(stopped.revision, again.revision);
    assert!(stopped.stop_requested && stopped.owner_retained);
    drop(held_runtime);
    let terminal = wait_until(&p, &r, |v| !v.owner_retained);
    assert_eq!(terminal.phase, OperationPhase::Stopped);
    assert!(f
        .service
        .integration_candidates()
        .application_review_receipt(&f.session, &r)
        .unwrap()
        .is_none());
}
#[test]
fn saved_review_desktop_real_blob_failure_retry_preserves_original_sample() {
    let f = Fixture::new();
    let r = candidate(&f);
    let (p, _shutdown) = parent();
    let blobs = f._temp.path().join("blobs");
    let backup = f._temp.path().join("held-blobs");
    let source = blobs.clone();
    let target = backup.clone();
    let samples = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = Arc::clone(&samples);
    *p.reviews.hook.lock().unwrap() = Some(Arc::new(move |point| {
        if point == "sampleRetained" {
            counter.fetch_add(1, Ordering::SeqCst);
            fs::rename(&source, &target).unwrap();
            fs::write(&source, b"unavailable").unwrap();
        }
    }));
    start(&p, f.runtime(), r.clone()).unwrap();
    let pending = wait_until(&p, &r, |v| v.phase == OperationPhase::PersistencePending);
    assert!(pending.retry_available && pending.owner_retained);
    assert_eq!(
        pending.receipt.as_ref().unwrap().phase,
        ApplicationReviewPhase::Planned
    );
    fs::remove_file(&blobs).unwrap();
    fs::rename(&backup, &blobs).unwrap();
    p.reviews.control(&r, false).unwrap();
    let terminal = wait_until(&p, &r, |v| !v.owner_retained);
    assert_eq!(terminal.phase, OperationPhase::Ready);
    assert_eq!(samples.load(Ordering::SeqCst), 1);
    assert!(!terminal.stop_requested);
}
#[test]
fn saved_review_desktop_stopped_incomplete_history_never_restores_owner() {
    let f = Fixture::new();
    let r = candidate(&f);
    let (p, _shutdown) = parent();
    let weak = Arc::downgrade(&p);
    let original = r.clone();
    *p.reviews.hook.lock().unwrap() = Some(Arc::new(move |point| {
        if point == "advanced" {
            weak.upgrade()
                .unwrap()
                .reviews
                .control(&original, true)
                .unwrap();
        }
    }));
    start(&p, f.runtime(), r.clone()).unwrap();
    let terminal = wait_until(&p, &r, |v| !v.owner_retained);
    assert_eq!(terminal.phase, OperationPhase::Stopped);
    assert_eq!(
        terminal.receipt.unwrap().phase,
        ApplicationReviewPhase::Planned
    );
    let (fresh, _guard) = parent();
    let view = start(&fresh, f.runtime(), r.clone()).unwrap();
    assert!(view.owner_retained);
    let reopened = wait_until(&fresh, &r, |v| !v.owner_retained);
    assert_eq!(reopened.phase, OperationPhase::HistoryOnly);
    assert!(!reopened.retry_available);
    assert_eq!(
        reopened.receipt.unwrap().phase,
        ApplicationReviewPhase::Planned
    );
}
#[test]
fn saved_review_desktop_inspection_reports_actual_missing_blob_without_resume() {
    let f = Fixture::new();
    let r = candidate(&f);
    let (p, _shutdown) = parent();
    saved(&p, &f, &r);
    let held = f.held();
    inspect_with_missing_blob(&p, &f, &held, &r);
}
#[test]
fn saved_review_desktop_read_identity_and_stop_do_not_wait_for_data_lock() {
    let (p, _shutdown) = parent();
    let request = ReviewReadRequest {
        request: arbitrary_request(),
        read_id: Uuid::new_v4(),
    };
    let BeginRead::Work(work) = begin_read(&p, request.clone(), ReadKind::Open, None).unwrap()
    else {
        panic!("fresh read")
    };
    let data = p.reviews.reader.lock().unwrap();
    let stopped = p.reviews.stop_read(&request).unwrap();
    let again = p.reviews.stop_read(&request).unwrap();
    assert_eq!(stopped.revision, again.revision);
    assert!(work.deadline.stop.is_cancelled());
    assert!(matches!(
        begin_read(&p, request.clone(), ReadKind::Open, None).unwrap(),
        BeginRead::Cached(_)
    ));
    assert!(begin_read(&p, request.clone(), ReadKind::Inspect, None).is_err());
    drop(data);
    let ended = p.reviews.finish_work(work, Err(FAILED.into())).unwrap();
    assert_eq!(ended.phase, ReadPhase::Stopped);
}
#[test]
fn saved_review_desktop_worker_reservations_survive_until_actual_work_drops() {
    let (p, _shutdown) = parent();
    let request = ReviewReadRequest {
        request: arbitrary_request(),
        read_id: Uuid::new_v4(),
    };
    let BeginRead::Work(work) = begin_read(&p, request.clone(), ReadKind::Open, None).unwrap()
    else {
        panic!("work")
    };
    assert!(ReadPermit::acquire(Arc::clone(&p.read_busy)).is_err());
    assert!(InspectionPermit::acquire(&p, &VolumeCancellation::default()).is_err());
    let weak = Arc::downgrade(&p);
    let original = request.clone();
    *p.reviews.hook.lock().unwrap() = Some(Arc::new(move |point| {
        if point == "readReservationsReleased" {
            let parent = weak.upgrade().unwrap();
            assert!(
                parent
                    .reviews
                    .read_view(&original)
                    .unwrap()
                    .unwrap()
                    .in_flight
            );
            assert!(ReadPermit::acquire(Arc::clone(&parent.read_busy)).is_ok());
            assert!(InspectionPermit::acquire(&parent, &VolumeCancellation::default()).is_ok());
        }
    }));
    let finished = p.reviews.finish_work(work, Err(FAILED.into())).unwrap();
    assert!(!finished.in_flight);
    assert!(ReadPermit::acquire(Arc::clone(&p.read_busy)).is_ok());
}
#[test]
fn saved_review_desktop_cached_classification_is_frozen_and_new_id_observes_again() {
    let f = Fixture::new();
    let r = candidate(&f);
    let (p, _shutdown) = parent();
    let ready = saved(&p, &f, &r);
    let held = f.held();
    let open = ReviewReadRequest {
        request: r.clone(),
        read_id: Uuid::new_v4(),
    };
    assert_eq!(
        read_now(&p, &held, open, ReadKind::Open, None).phase,
        ReadPhase::Complete
    );
    let digest = ready.receipt.unwrap().manifest_digest.unwrap();
    let req = ReviewReadRequest {
        request: r.clone(),
        read_id: Uuid::new_v4(),
    };
    let original = read_now(
        &p,
        &held,
        req.clone(),
        ReadKind::Classify,
        Some(digest.clone()),
    );
    fs::write(f.source.join("app.txt"), "changed after observation").unwrap();
    let cached = read_now(
        &p,
        &held,
        req.clone(),
        ReadKind::Classify,
        Some(digest.clone()),
    );
    assert_eq!(
        serde_json::to_value(original).unwrap(),
        serde_json::to_value(cached).unwrap()
    );
    let new_id = Uuid::new_v4();
    let newer = read_now(
        &p,
        &held,
        ReviewReadRequest {
            request: r,
            read_id: new_id,
        },
        ReadKind::Classify,
        Some(digest),
    );
    let Some(ReviewReadResult::Classify { summary }) = newer.result else {
        panic!("classification")
    };
    assert!(summary.counts.diverged > 0);
    assert_eq!(summary.read_id, new_id);
}
#[test]
fn saved_review_desktop_decimal_identity_mapping_preserves_full_u64() {
    let value = codeswitch_workspace::ApplicationFileObservation {
        caller_accessible_xattrs: codeswitch_workspace::ApplicationAccessibleXattrs {
            version: 1,
            count: 0,
            name_bytes: 0,
            value_bytes: 0,
            encoded_bytes: 0,
            sha256: "a".repeat(64),
        },
        identity: codeswitch_workspace::ApplicationIdentity {
            device: u64::MAX,
            inode: (1u64 << 53) + 1,
        },
        fingerprint: codeswitch_workspace::FileFingerprint::from_bytes(b"a", false).unwrap(),
        mode: 0o100644,
        uid: 501,
        gid: 20,
    };
    let mapped = serde_json::to_value(DisplayFileObservation::from(&value)).unwrap();
    assert_eq!(mapped["identity"]["device"], u64::MAX.to_string());
    assert_eq!(mapped["identity"]["inode"], "9007199254740993");
}
#[test]
fn saved_review_desktop_page_limit_covers_worst_case_escaped_metadata_shape() {
    let r = arbitrary_request();
    let change = codeswitch_workspace::ApplicationChange {
        path: "\u{0001}".repeat(4096),
        before: None,
        after: Some(codeswitch_workspace::FileFingerprint::from_bytes(b"a", false).unwrap()),
        installed_mode: Some(0o644),
        original_parent_digest: "a".repeat(64),
        original_parent_depth: 128,
        retained_name: "x".repeat(128),
    };
    let page = ReviewPage {
        request: r,
        manifest_digest: "b".repeat(64),
        after: 0,
        total_changes: 100_000,
        changes: (0..128).map(|_| DisplayChange::from(&change)).collect(),
        next_after: Some(128),
        application_available: false,
    };
    assert!(output_bound(&page, 1024 * 1024).is_err());
    assert!(output_bound(&page, PAGE_BYTES).is_ok());
    // Serialization-shape test only; not a claim that this synthetic path set is
    // accepted by the filesystem observer or that a maximum tree was captured.
}
#[test]
fn saved_review_desktop_deadline_and_request_bounds_never_rearm() {
    let stop = VolumeCancellation::default();
    let deadline = Deadline::new(stop.clone(), Duration::from_millis(15)).unwrap();
    let before = deadline.options().timeout;
    std::thread::sleep(Duration::from_millis(20));
    let after = deadline.options();
    assert!(
        after.timeout <= before
            && stop.is_cancelled()
            && deadline.requested.load(Ordering::Acquire)
    );
    let mut r = arbitrary_request();
    r.expected_merge_digest = "a".repeat(4097);
    assert!(request_ok(&r).is_err());
    assert!(page_range(1, 2).is_err());
    assert!(page_range(128, 129).is_ok());
    assert!(page_range(0, 100_001).is_err());
}
#[test]
fn saved_review_desktop_restart_history_and_cursor_are_data_only_and_core_bound() {
    let f = Fixture::new();
    let r = candidate(&f);
    let (p, _shutdown) = parent();
    saved(&p, &f, &r);
    let mut r2 = r.clone();
    r2.command_id = Uuid::new_v4();
    saved(&p, &f, &r2);
    let (fresh, _guard) = parent();
    let held = f.held();
    let first = history_page(
        &fresh.reviews,
        &held,
        ReviewHistoryRequest {
            project_id: r.project_id,
            cursor_token: None,
            limit: 1,
        },
        &Deadline::new(VolumeCancellation::default(), READ_BUDGET).unwrap(),
    )
    .unwrap();
    assert!(fresh.reviews.view(&r).unwrap().is_none());
    let token = first.next_cursor_token.unwrap();
    let second = history_page(
        &fresh.reviews,
        &held,
        ReviewHistoryRequest {
            project_id: r.project_id,
            cursor_token: Some(token),
            limit: 1,
        },
        &Deadline::new(VolumeCancellation::default(), READ_BUDGET).unwrap(),
    )
    .unwrap();
    assert_eq!(second.entries.len(), 1);
    assert!(history_page(
        &fresh.reviews,
        &held,
        ReviewHistoryRequest {
            project_id: Uuid::new_v4(),
            cursor_token: Some(token),
            limit: 1
        },
        &Deadline::new(VolumeCancellation::default(), READ_BUDGET).unwrap()
    )
    .is_err());
    let new_session = Arc::new(f.service.begin_execution_lifecycle().unwrap());
    let replacement = Held {
        session: new_session,
        ..f.held()
    };
    assert!(history_page(
        &fresh.reviews,
        &replacement,
        ReviewHistoryRequest {
            project_id: r.project_id,
            cursor_token: Some(token),
            limit: 1
        },
        &Deadline::new(VolumeCancellation::default(), READ_BUDGET).unwrap()
    )
    .is_err());
}

fn control_entry(
    broker: &ReviewBroker,
    request: &ApplicationReviewRequest,
    deadline: &Deadline,
) -> Receiver<Control> {
    let (sender, receiver) = mpsc::sync_channel(1);
    broker.entries.lock().unwrap().insert(
        request.command_id,
        Entry {
            view: ReviewOperationView {
                request: request.clone(),
                revision: 1,
                phase: OperationPhase::Preparing,
                in_flight: true,
                owner_retained: true,
                stop_requested: false,
                retry_available: false,
                receipt: None,
                error_code: None,
                application_available: false,
            },
            stop: deadline.stop.clone(),
            requested: Arc::clone(&deadline.requested),
            sender,
            resume: OperationPhase::Preparing,
            created: Instant::now(),
        },
    );
    receiver
}
#[test]
fn saved_review_desktop_deadline_atomic_before_stop_reply_confirms_sticky_stop_once() {
    let broker = ReviewBroker::default();
    let request = arbitrary_request();
    let deadline = Deadline::new(VolumeCancellation::default(), Duration::from_millis(10)).unwrap();
    let _receiver = control_entry(&broker, &request, &deadline);
    let wait_end = Instant::now() + Duration::from_secs(5);
    while !deadline.requested.load(Ordering::Acquire) {
        assert!(
            Instant::now() < wait_end,
            "original deadline timer did not signal Stop"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(
        !broker.entries.lock().unwrap()[&request.command_id]
            .view
            .stop_requested
    );
    let stopped = broker.control(&request, true).unwrap();
    assert!(stopped.stop_requested);
    assert_eq!(stopped.revision, 2);
    assert_eq!(broker.control(&request, true).unwrap().revision, 2);
}
#[test]
fn saved_review_desktop_shutdown_atomic_before_read_stop_reply_confirms_sticky_stop_once() {
    let (p, _shutdown) = parent();
    let request = ReviewReadRequest {
        request: arbitrary_request(),
        read_id: Uuid::new_v4(),
    };
    let BeginRead::Work(work) = begin_read(&p, request.clone(), ReadKind::Open, None).unwrap()
    else {
        panic!("original")
    };
    p.reviews.shutdown();
    assert!(work.deadline.requested.load(Ordering::Acquire));
    assert!(
        !p.reviews.reads.lock().unwrap()[&request.read_id]
            .view
            .stop_requested
    );
    let stopped = p.reviews.stop_read(&request).unwrap();
    assert!(stopped.stop_requested);
    assert_eq!(stopped.revision, 2);
    assert_eq!(p.reviews.stop_read(&request).unwrap().revision, 2);
    p.reviews.finish_work(work, Err(FAILED.into())).unwrap();
}

#[test]
fn saved_review_desktop_history_shutdown_between_preflight_and_registration_rejects_original_read()
{
    let (p, _shutdown) = parent();
    assert!(!p.reviews.shutting_down.load(Ordering::Acquire));
    let deadline = Deadline::new(VolumeCancellation::default(), READ_BUDGET).unwrap();
    let original_end = deadline.end;
    let weak = Arc::downgrade(&p);
    *p.reviews.hook.lock().unwrap() = Some(Arc::new(move |point| {
        if point == "historyBeforeRegistration" {
            weak.upgrade().unwrap().reviews.shutdown();
        }
    }));
    assert_eq!(
        p.reviews
            .register_history(deadline.stop.clone())
            .unwrap_err(),
        BUSY
    );
    assert!(deadline.stop.is_cancelled());
    assert!(p.reviews.history_stop.lock().unwrap().is_none());
    assert_eq!(deadline.end, original_end);
}

#[path = "integration_candidate_custody_joined_tests.rs"]
mod custody_joined;

#[path = "integration_candidate_reads_tests.rs"]
mod read_custody_joined;
