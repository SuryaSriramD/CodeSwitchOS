// Test fixture adapted byte-for-byte from the existing saved-review tests, then
// scoped to journal reads: real encrypted records and synthetic volume backends.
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

use codeswitch_workspace::{
    ApplicationAccessibleXattrs, ApplicationFileObservation, ApplicationIdentity,
    ApplicationRecoveryEntry, ApplicationRecoveryKind, FileFingerprint,
};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

const RAW: &str = include_str!("../fixtures/application-run-core-wire.json");
fn decode<T: DeserializeOwned>(v: &Value) -> T {
    serde_json::from_value(v.clone()).unwrap()
}
fn cases() -> Vec<Value> {
    decode(&serde_json::from_str::<Value>(RAW).unwrap()["cases"])
}
fn case(name: &str) -> Value {
    cases().into_iter().find(|c| c["name"] == name).unwrap()
}
fn receipt_from(v: &Value) -> ApplicationReviewReceipt {
    let r = ApplicationReviewReceipt {
        request: decode(&v["request"]),
        revision: decode(&v["revision"]),
        phase: decode(&v["phase"]),
        manifest_digest: decode(&v["manifestDigest"]),
        change_count: decode(&v["changeCount"]),
        before_image_bytes: decode(&v["beforeImageBytes"]),
        before_xattr_bytes: decode(&v["beforeXattrBytes"]),
        source: decode(&v["source"]),
        duplicate: decode(&v["duplicate"]),
        application_available: decode(&v["applicationAvailable"]),
    };
    assert_eq!(serde_json::to_value(&r).unwrap(), *v);
    r
}
fn history_from(v: &Value) -> ApplicationRunHistory {
    let h = ApplicationRunHistory {
        request: decode(&v["request"]),
        manifest_digest: decode(&v["manifestDigest"]),
        operation_id: decode(&v["operationId"]),
        revision: decode(&v["revision"]),
        claim_count: decode(&v["claimCount"]),
        observation_count: decode(&v["observationCount"]),
        source: decode(&v["source"]),
        outcome: decode(&v["outcome"]),
        writer_reconciliation_required: decode(&v["writerReconciliationRequired"]),
        stop_requested: decode(&v["stopRequested"]),
        can_resume: decode(&v["canResume"]),
        production_authorized: decode(&v["productionAuthorized"]),
    };
    assert_eq!(serde_json::to_value(&h).unwrap(), *v);
    h
}
fn step_from(v: &Value) -> ApplicationStepHistory {
    let s = ApplicationStepHistory {
        sequence: decode(&v["sequence"]),
        claim: decode(&v["claim"]),
        observation: decode(&v["observation"]),
        observation_pending: decode(&v["observationPending"]),
        issues: v["issues"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| match i.as_str().unwrap() {
                "unverifiableClaim" => ApplicationStepIssue::UnverifiableClaim,
                "unverifiableObservation" => ApplicationStepIssue::UnverifiableObservation,
                _ => panic!("unexpected issue"),
            })
            .collect(),
    };
    assert_eq!(serde_json::to_value(&s).unwrap(), *v);
    s
}
fn file_from(v: &Value) -> Option<ApplicationFileObservation> {
    if v.is_null() {
        return None;
    }
    let f: RunFile = decode(v);
    let file = ApplicationFileObservation {
        identity: ApplicationIdentity {
            device: f.identity.device,
            inode: f.identity.inode,
        },
        caller_accessible_xattrs: ApplicationAccessibleXattrs {
            version: f.caller_accessible_xattrs.version,
            count: f.caller_accessible_xattrs.count,
            name_bytes: f.caller_accessible_xattrs.name_bytes,
            value_bytes: f.caller_accessible_xattrs.value_bytes,
            encoded_bytes: f.caller_accessible_xattrs.encoded_bytes,
            sha256: f.caller_accessible_xattrs.sha256,
        },
        fingerprint: FileFingerprint {
            git_object_id: f.fingerprint.git_object_id,
            content_hash: f.fingerprint.content_hash,
            bytes: f.fingerprint.bytes,
            executable: f.fingerprint.executable,
        },
        mode: f.mode,
        uid: f.uid,
        gid: f.gid,
    };
    assert_eq!(serde_json::to_value(&file).unwrap(), *v);
    Some(file)
}
fn recovery_from(v: &Value) -> ApplicationRecovery {
    let result = ApplicationRecovery {
        manifest_digest: decode(&v["manifestDigest"]),
        git_unchanged: decode(&v["gitUnchanged"]),
        can_resume: decode(&v["canResume"]),
        proves_effect_execution: decode(&v["provesEffectExecution"]),
        entries: v["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| ApplicationRecoveryEntry {
                path: decode(&r["path"]),
                kind: match r["kind"].as_str().unwrap() {
                    "before" => ApplicationRecoveryKind::Before,
                    "staged" => ApplicationRecoveryKind::Staged,
                    "after" => ApplicationRecoveryKind::After,
                    "displaced" => ApplicationRecoveryKind::Displaced,
                    "diverged" => ApplicationRecoveryKind::Diverged,
                    "unknown" => ApplicationRecoveryKind::Unknown,
                    _ => panic!("unknown kind"),
                },
                target: file_from(&r["target"]),
                retained: file_from(&r["retained"]),
            })
            .collect(),
    };
    assert_eq!(serde_json::to_value(&result).unwrap(), *v);
    result
}
fn inspection_from(v: &Value) -> ApplicationReviewInspection {
    let result = ApplicationReviewInspection {
        receipt: receipt_from(&v["receipt"]),
        planned_streams_authenticated: decode(&v["plannedStreamsAuthenticated"]),
        owner_available: decode(&v["ownerAvailable"]),
        blobs: v["blobs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| ApplicationReviewBlobObservation {
                reference: decode(&b["reference"]),
                status: match b["status"].as_str().unwrap() {
                    "verified" => ApplicationReviewBlobStatus::Verified,
                    "missing" => ApplicationReviewBlobStatus::Missing,
                    _ => panic!("blob status"),
                },
            })
            .collect(),
    };
    assert_eq!(serde_json::to_value(&result).unwrap(), *v);
    result
}
fn completed(
    request: &ApplicationReviewRequest,
    read_id: Uuid,
    kind: ReadKind,
    result: ReviewReadResult,
) -> ReviewReadView {
    ReviewReadView {
        request: request.clone(),
        read_id,
        kind,
        revision: 2,
        phase: ReadPhase::Complete,
        in_flight: false,
        stop_requested: false,
        result: Some(result),
        error_code: None,
        application_available: false,
    }
}
// The display envelope is a Rust mapping of authenticated producer data. Read
// IDs/times are adapter-test labels, not evidence that native IPC was invoked.
fn mapped_case(c: &Value) -> Value {
    let receipt = receipt_from(&c["receipt"]);
    let request = receipt.request.clone();
    let history = (!c["history"].is_null()).then(|| history_from(&c["history"]));
    if let Some(h) = &history {
        history_ok(h, &receipt).unwrap();
    }
    let history_id = Uuid::from_u128(1001);
    let steps_id = Uuid::from_u128(1002);
    let inspect_id = Uuid::from_u128(1003);
    let classification_id = Uuid::from_u128(1004);
    let summary = RunHistorySummary {
        receipt,
        history: history.clone(),
        history_read_id: history_id,
        completed_at_unix_ms: 1_700_000_000_000,
        non_atomic: true,
    };
    let history_view = completed(
        &request,
        history_id,
        ReadKind::RunHistory,
        ReviewReadResult::RunHistory {
            summary: Box::new(summary),
        },
    );
    let (steps_view, page) = if c["steps"].is_null() {
        (None, None)
    } else {
        let raw = &c["steps"];
        let h = history.as_ref().unwrap();
        let entries = raw["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| map_step(step_from(s), h).unwrap())
            .collect::<Vec<_>>();
        let summary = RunStepsSummary {
            history_read_id: history_id,
            head_revision: h.revision,
            after: decode(&raw["after"]),
            claimed_steps: h.claim_count,
            entry_count: entries.len(),
            next_after: decode(&raw["nextAfter"]),
            completed_at_unix_ms: 1_700_000_000_001,
            can_resume: false,
        };
        let page = RunStepPage {
            request: request.clone(),
            read_id: steps_id,
            history_read_id: history_id,
            after: summary.after,
            head_revision: h.revision,
            claimed_steps: h.claim_count,
            entries,
            next_after: summary.next_after,
            can_resume: false,
            application_available: false,
        };
        output_bound(&page, STEP_PAGE_BYTES).unwrap();
        (
            Some(completed(
                &request,
                steps_id,
                ReadKind::RunSteps,
                ReviewReadResult::RunSteps { summary },
            )),
            Some(page),
        )
    };
    let inspection = (!c["inspection"].is_null()).then(|| {
        completed(
            &request,
            inspect_id,
            ReadKind::RunInspect,
            ReviewReadResult::RunInspect {
                history_read_id: history_id,
                inspection: inspection_from(&c["inspection"]),
            },
        )
    });
    let (classification, classification_page) = if c["classification"].is_null() {
        (None, None)
    } else {
        let data = recovery_from(&c["classification"]);
        let mut counts = RecoveryCounts::default();
        for e in &data.entries {
            counts.add(e.kind);
        }
        let summary = RunClassificationSummary {
            history_read_id: history_id,
            classification: ClassificationSummary {
                request: request.clone(),
                read_id: classification_id,
                manifest_digest: data.manifest_digest.clone(),
                completed_at_unix_ms: 1_700_000_000_002,
                total_entries: data.entries.len(),
                counts,
                git_unchanged: data.git_unchanged,
                can_resume: data.can_resume,
                proves_effect_execution: data.proves_effect_execution,
                application_available: false,
            },
        };
        let page = RunClassificationPage {
            history_read_id: history_id,
            page: ClassificationPage {
                request: request.clone(),
                read_id: classification_id,
                manifest_digest: data.manifest_digest,
                after: 0,
                total_entries: data.entries.len(),
                entries: data.entries.iter().map(Into::into).collect(),
                next_after: None,
                can_resume: data.can_resume,
                proves_effect_execution: data.proves_effect_execution,
                application_available: false,
            },
        };
        (
            Some(completed(
                &request,
                classification_id,
                ReadKind::RunClassify,
                ReviewReadResult::RunClassify { summary },
            )),
            Some(page),
        )
    };
    json!({"name":c["name"],"request":request,"history":history_view,"steps":steps_view,"stepPage":page,"inspection":inspection,"classification":classification,"classificationPage":classification_page})
}

#[test]
fn application_run_desktop_maps_actual_core_wire_without_restoring_authority() {
    use sha2::{Digest, Sha256};
    assert_eq!(
        format!("{:x}", Sha256::digest(RAW.as_bytes())),
        "8291eb42c7c4aa77615cd73f684ba7c758db6e2304648dbdadef29216ff28dc6"
    );
    let raw: Value = serde_json::from_str(RAW).unwrap();
    let mapped = cases().iter().map(mapped_case).collect::<Vec<_>>();
    assert_eq!(mapped.len(), 11);
    assert!(mapped.iter().any(
        |c| c["name"] == "readyNoRun" && c["history"]["result"]["summary"]["history"].is_null()
    ));
    let corrupt = mapped
        .iter()
        .find(|c| c["name"] == "olderUnverifiableSlot")
        .unwrap();
    assert_eq!(
        corrupt["stepPage"]["entries"][0]["issues"],
        json!(["unverifiableClaim", "unverifiableObservation"])
    );
    assert!(corrupt["stepPage"]["entries"][0]["observation"].is_null());
    let envelope = json!({"schemaVersion":1,"provenance":raw["provenance"],"mapping":{"kind":"rustDesktopMapperOfActualCoreWire","coreSha256":"8291eb42c7c4aa77615cd73f684ba7c758db6e2304648dbdadef29216ff28dc6","nativeIpcExecuted":false,"readIdsAndTimesAreAdapterLabels":true},"cases":mapped});
    if let Some(path) = std::env::var_os("CODESWITCH_APPLICATION_RUN_DESKTOP_WIRE") {
        use std::io::Write;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        f.write_all(&serde_json::to_vec_pretty(&envelope).unwrap())
            .unwrap();
        f.sync_all().unwrap();
    }
}
#[test]
fn application_run_desktop_requires_every_nullable_claim_and_observation_field() {
    let c = case("completedExchangeAndAdd");
    let h = history_from(&c["history"]);
    let original = &c["steps"]["entries"][0];
    for key in [
        "retainedName",
        "original",
        "staged",
        "after",
        "installedMode",
    ] {
        let mut s = original.clone();
        s["claim"].as_object_mut().unwrap().remove(key);
        assert!(map_step(step_from(&s), &h).is_err(), "missing claim {key}");
        let mut v = original["claim"].clone();
        v[key] = Value::Null;
        assert!(
            serde_json::from_value::<RunClaim>(v).is_ok(),
            "explicit null {key}"
        );
    }
    for key in [
        "namespaceReturnedSuccess",
        "openedDirectory",
        "openedDirectoryMetadata",
        "target",
        "retained",
        "failure",
    ] {
        let mut s = original.clone();
        s["observation"].as_object_mut().unwrap().remove(key);
        assert!(
            map_step(step_from(&s), &h).is_err(),
            "missing observation {key}"
        );
        let mut v = original["observation"].clone();
        v[key] = Value::Null;
        assert!(
            serde_json::from_value::<RunObservation>(v).is_ok(),
            "explicit null {key}"
        );
    }
}
#[test]
fn application_run_desktop_preserves_decimal_u64_identities() {
    let c = case("completedExchangeAndAdd");
    let h = history_from(&c["history"]);
    let mut s = c["steps"]["entries"][0].clone();
    s["claim"]["parent"] = json!({"device":u64::MAX,"inode":9_007_199_254_740_993u64});
    s["observation"]["claim"] = s["claim"].clone();
    let display = serde_json::to_value(map_step(step_from(&s), &h).unwrap()).unwrap();
    assert_eq!(
        display["claim"]["parent"],
        json!({"device":"18446744073709551615","inode":"9007199254740993"})
    );
    assert_eq!(
        display["observation"]["claim"]["parent"],
        display["claim"]["parent"]
    );
}
#[test]
fn application_run_desktop_preserves_actual_mode_domain_and_execute_toggles() {
    let c = case("completedExchangeAndAdd");
    let h = history_from(&c["history"]);
    for (before, executable, after) in [
        (0o751, false, 0o640),
        (0o600, false, 0o600),
        (0o640, true, 0o740),
    ] {
        let mut s = c["steps"]["entries"][0].clone();
        s["claim"]["original"]["mode"] = json!(before);
        s["claim"]["after"]["executable"] = json!(executable);
        s["claim"]["installedMode"] = json!(after);
        s["observation"]["claim"] = s["claim"].clone();
        assert_eq!(
            map_step(step_from(&s), &h)
                .unwrap()
                .claim
                .unwrap()
                .installed_mode
                .0,
            Some(after)
        );
    }
}
#[test]
fn application_run_desktop_preserves_synthetic_independent_observation_slot() {
    // Adversarial display compatibility only: the current core recursively
    // authenticates the claim and does not emit this independent-slot shape.
    let c = case("completedExchangeAndAdd");
    let h = history_from(&c["history"]);
    let mut s = c["steps"]["entries"][0].clone();
    s["claim"] = Value::Null;
    s["issues"] = json!(["unverifiableClaim"]);
    let mapped = map_step(step_from(&s), &h).unwrap();
    assert!(mapped.claim.is_none() && mapped.observation.is_some());
    s["observation"]["claim"]["operationId"] = json!(Uuid::new_v4());
    assert!(map_step(step_from(&s), &h).is_err());
}
#[test]
fn application_run_desktop_rejects_unknown_or_conflicting_step_schema() {
    let c = case("completedExchangeAndAdd");
    let h = history_from(&c["history"]);
    let original = c["steps"]["entries"][0].clone();
    for key in ["authority", "rawXattrs", "extra"] {
        let mut s = original.clone();
        s["claim"][key] = json!(true);
        assert!(map_step(step_from(&s), &h).is_err());
    }
    let mut s = original.clone();
    s["observation"]["claim"]["path"] = json!("different.txt");
    assert!(map_step(step_from(&s), &h).is_err());
    let mut s = original.clone();
    s["claim"]["installedMode"] = json!(0o1000);
    assert!(map_step(step_from(&s), &h).is_err());
    let mut s = original;
    s["observation"]["directoryCreationIdentityProven"] = json!(true);
    assert!(map_step(step_from(&s), &h).is_err());
}
#[test]
fn application_run_desktop_full_history_comparison_detects_same_counter_changes() {
    let c = case("reservedNoClaims");
    let h = history_from(&c["history"]);
    for field in [
        "stopRequested",
        "writerReconciliationRequired",
        "outcome",
        "operationId",
        "source",
    ] {
        let mut changed = c["history"].clone();
        changed[field] = match field {
            "outcome" => json!("stopped"),
            "operationId" => json!(Uuid::new_v4()),
            "source" => {
                let mut s = changed[field].clone();
                s["eventId"] = json!(Uuid::new_v4().to_string());
                s
            }
            _ => json!(!changed[field].as_bool().unwrap()),
        };
        let changed = history_from(&changed);
        assert_eq!(h.revision, changed.revision);
        assert!(!same(&h, &changed).unwrap(), "{field}");
    }
}
#[test]
fn application_run_desktop_maximum_escaped_step_pages_fit_twenty_mib() {
    let c = case("completedExchangeAndAdd");
    let mut h = history_from(&c["history"]);
    h.claim_count = 128;
    h.observation_count = 128;
    h.revision = 257;
    let mut entries = Vec::new();
    for sequence in 0..128 {
        let mut s = c["steps"]["entries"][0].clone();
        s["sequence"] = json!(sequence);
        s["claim"]["sequence"] = json!(sequence);
        s["claim"]["path"] = json!("\u{1}".repeat(4096));
        s["claim"]["retainedName"] = json!("\u{1}".repeat(4096));
        s["observation"]["claim"] = s["claim"].clone();
        s["observation"]["failure"] = json!("\u{1}".repeat(1365));
        // Maximum control escaping is a conservative adapter-bound oracle;
        // these paths are not asserted to be valid workspace mutation paths.
        let claim = serde_json::to_vec(&s["claim"]).unwrap();
        let observation = serde_json::to_vec(&s["observation"]).unwrap();
        assert!(claim.len() <= 64 * 1024 && observation.len() <= 64 * 1024);
        entries.push(map_step(step_from(&s), &h).unwrap());
    }
    let page = RunStepPage {
        request: h.request.clone(),
        read_id: Uuid::new_v4(),
        history_read_id: Uuid::new_v4(),
        after: 0,
        head_revision: h.revision,
        claimed_steps: 128,
        entries,
        next_after: None,
        can_resume: false,
        application_available: false,
    };
    output_bound(&page, STEP_PAGE_BYTES).unwrap();
    assert!(serde_json::to_vec(&page).unwrap().len() > 8 * 1024 * 1024);
    assert!(output_bound(&json!("x".repeat(STEP_PAGE_BYTES)), STEP_PAGE_BYTES).is_err());
}
#[test]
fn application_run_desktop_authenticates_saved_review_even_when_journal_absent() {
    let f = Fixture::new();
    let request = candidate(&f);
    let (p, _shutdown) = parent();
    let held = f.held();
    assert!(actual_history(&held, &request).is_err());
    let ready = saved(&p, &f, &request);
    assert_eq!(ready.phase, OperationPhase::Ready);
    let sample = actual_history(&held, &request).unwrap();
    assert!(sample.history.is_none());
    assert_eq!(sample.receipt.phase, ApplicationReviewPhase::Ready);
    let mut other = request.clone();
    other.command_id = Uuid::new_v4();
    assert!(actual_history(&held, &other).is_err());
    let rows = serde_json::to_value(
        f.store
            .replay(&request.project_id.to_string(), 0, 1000)
            .unwrap(),
    )
    .unwrap();
    let reread = actual_history(&held, &request).unwrap();
    assert!(reread.history.is_none());
    assert_eq!(
        rows,
        serde_json::to_value(
            f.store
                .replay(&request.project_id.to_string(), 0, 1000)
                .unwrap()
        )
        .unwrap()
    );
}
#[test]
fn application_run_desktop_original_history_pin_and_core_generation_are_required() {
    let f = Fixture::new();
    let request = candidate(&f);
    let (p, _shutdown) = parent();
    saved(&p, &f, &request);
    let held = f.held();
    let id = Uuid::new_v4();
    let view = read_now(
        &p,
        &held,
        ReviewReadRequest {
            request: request.clone(),
            read_id: id,
        },
        ReadKind::RunHistory,
        None,
    );
    assert_eq!(view.phase, ReadPhase::Complete);
    let binding = p.reviews.run_binding(&held, &request, id).unwrap();
    p.reviews.authenticate_run_binding(&held, &binding).unwrap();
    assert!(p
        .reviews
        .run_binding(&held, &request, Uuid::new_v4())
        .is_err());
    let other = Held {
        session: Arc::new(f.service.begin_execution_lifecycle().unwrap()),
        ..f.held()
    };
    assert!(p.reviews.run_binding(&other, &request, id).is_err());
}
#[test]
fn application_run_desktop_exact_read_retry_keeps_original_pins_and_stop() {
    let (p, _shutdown) = parent();
    let r = ReviewReadRequest {
        request: decode(&case("readyNoRun")["request"]),
        read_id: Uuid::new_v4(),
    };
    let pins = RunPins {
        history_read_id: Uuid::new_v4(),
        after: Some(0),
    };
    let BeginRead::Work(work) =
        begin_read_with_pins(&p, r.clone(), ReadKind::RunSteps, None, Some(pins.clone())).unwrap()
    else {
        panic!("work")
    };
    assert!(matches!(
        begin_read_with_pins(&p, r.clone(), ReadKind::RunSteps, None, Some(pins.clone())).unwrap(),
        BeginRead::Cached(_)
    ));
    let changed = RunPins {
        after: Some(1),
        ..pins
    };
    assert!(begin_read_with_pins(&p, r.clone(), ReadKind::RunSteps, None, Some(changed)).is_err());
    let first = p.reviews.stop_read(&r).unwrap();
    let second = p.reviews.stop_read(&r).unwrap();
    assert_eq!(first.revision, second.revision);
    assert!(work.deadline.stop.is_cancelled());
    assert!(check_read(&work).is_err());
    p.reviews.finish_work(work, Err(FAILED.into())).unwrap();
}
#[test]
fn application_run_desktop_abandoned_await_keeps_original_worker_permits_and_lock() {
    use std::os::fd::AsRawFd;
    let f = Fixture::new();
    let runtime = f.runtime();
    let lock_fd = runtime.lock().unwrap()._application_lock.as_raw_fd();
    assert_eq!(
        unsafe { libc::flock(lock_fd, libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    let held = Held::capture(&runtime).unwrap();
    drop(runtime);
    let probe = f.held()._app_lock;
    assert_ne!(
        unsafe { libc::flock(probe.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    // The actual retained clone survives dropping the awaiting JoinHandle.
    let (p, _shutdown) = parent();
    let r = ReviewReadRequest {
        request: decode(&case("readyNoRun")["request"]),
        read_id: Uuid::new_v4(),
    };
    let BeginRead::Work(work) = begin_read_with_pins(
        &p,
        r.clone(),
        ReadKind::RunClassify,
        None,
        Some(RunPins {
            history_read_id: Uuid::new_v4(),
            after: None,
        }),
    )
    .unwrap() else {
        panic!("work")
    };
    let token = work.deadline.stop.clone();
    let (entered, started) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let (done, finished) = mpsc::sync_channel(1);
    let owner = Arc::clone(&p);
    let task = tauri::async_runtime::spawn_blocking(move || {
        let _held = held;
        entered.send(()).unwrap();
        wait.recv().unwrap();
        owner.reviews.finish_work(work, Err(FAILED.into())).unwrap();
        drop(_held);
        done.send(()).unwrap();
    });
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    drop(task);
    assert!(p.read_busy.load(Ordering::Acquire));
    assert!(p.inspection_busy.load(Ordering::Acquire));
    p.reviews.stop_read(&r).unwrap();
    assert!(token.is_cancelled());
    p.shutdown();
    assert!(p.read_busy.load(Ordering::Acquire));
    release.send(()).unwrap();
    finished.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(!p.read_busy.load(Ordering::Acquire));
    assert!(!p.inspection_busy.load(Ordering::Acquire));
    assert_eq!(
        unsafe { libc::flock(probe.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
}
