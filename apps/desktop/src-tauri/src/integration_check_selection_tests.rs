// Actual encrypted candidate/catalog/selection records; volume mounting uses
// the existing synthetic test backend. These tests never execute selected checks.
use super::*;
use codeswitch_orchestrator::integration_candidate::*;
use codeswitch_orchestrator::managed_workspace::{
    HeldWorkspaceMount, ManagedWorkspaceExecution, WorkspaceMountBackend,
};
use codeswitch_orchestrator::plan_desktop::ProductionSelectionRequest;
use codeswitch_orchestrator::project_checks::{artifact_requests::ApprovedCheckPin, *};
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
use codeswitch_workspace::{VolumeCancellation, VolumeOperationOptions};
use codeswitch_workspace::{VolumeLifecycleState, VolumeReconciliation, VolumeStatus};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::{
    collections::HashMap,
    fs,
    os::unix::fs::PermissionsExt,
    sync::{Arc, Mutex},
};
use std::{sync::mpsc, time::Duration};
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

fn candidate(f: &Fixture) -> IntegrationCandidateReceipt {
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
    match f
        .service
        .integration_candidates()
        .prepare_user(&f.session, &r, &VolumeCancellation::default())
        .unwrap()
    {
        IntegrationCandidatePreparation::Prepared(mut p) => p.publish(&f.blobs).unwrap(),
        _ => panic!("fresh candidate"),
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

fn decode<T: DeserializeOwned>(v: &Value) -> T {
    serde_json::from_value(v.clone()).unwrap()
}
fn raw(kind: &str) -> Value {
    let bytes = match kind {
        "supersession" => {
            include_bytes!("../fixtures/integration-check-selection-core-supersession.json")
                .as_slice()
        }
        "revocation" => {
            include_bytes!("../fixtures/integration-check-selection-core-revocation.json")
                .as_slice()
        }
        _ => panic!("known fixture"),
    };
    serde_json::from_slice(bytes).unwrap()
}
fn receipt(v: &Value) -> IntegrationCheckSelectionReceipt {
    let r = IntegrationCheckSelectionReceipt {
        record: decode(&v["record"]),
        binding: decode(&v["binding"]),
        duplicate: v["duplicate"].as_bool().unwrap(),
    };
    assert_eq!(serde_json::to_value(&r).unwrap(), *v);
    receipt_ok(&r, None).unwrap();
    r
}
fn raw_request() -> SelectIntegrationChecks {
    decode(&raw("supersession")["firstRequest"])
}
fn catalog(f: &Fixture) -> ProjectCheckCatalogView {
    let p = f.service.project_catalog(&f.session).unwrap();
    f.service
        .project_check_catalog(
            &f.session,
            &ProjectCheckCatalogRequest {
                expected_project_id: f.requests[0].selection.expected_project_id,
                expected_project_revision: p.project_revision,
            },
        )
        .unwrap()
}
fn change(f: &Fixture, operation: ProjectCheckOperation) -> ProjectCheckReceipt {
    let c = catalog(f);
    f.service
        .change_project_check_catalog(
            &f.session,
            &ProjectCheckMutationRequest {
                command_id: Uuid::new_v4(),
                expected_project_id: c.project_id,
                expected_project_revision: c.project_revision,
                expected_catalog_revision: c.catalog_revision,
                operation,
            },
        )
        .unwrap()
}
fn checks(f: &Fixture) -> Vec<ApprovedCheckPin> {
    let mut pins = Vec::new();
    for title in ["First required test", "Second required lint"] {
        let id = Uuid::new_v4();
        let proposed = change(
            f,
            ProjectCheckOperation::Propose {
                check_id: id,
                expected_definition_revision: 0,
                definition: CheckDefinition {
                    title: title.into(),
                    purpose: "Explicit inert catalog selection".into(),
                    kind: CheckKind::Test,
                    program: "/usr/bin/true".into(),
                    args: vec![],
                    relative_cwd: ".".into(),
                    timeout_ms: 1000,
                    target: CheckTarget::Integration,
                    required_environment_names: vec![],
                    network: CheckNetwork::Denied,
                },
            },
        );
        let a = change(
            f,
            ProjectCheckOperation::Approve {
                check_id: id,
                definition_revision: proposed.definition_revision,
                definition_hash: proposed.definition_hash,
            },
        );
        pins.push(ApprovedCheckPin {
            check_id: id,
            catalog_revision: a.catalog_revision,
            definition_revision: a.definition_revision,
            definition_hash: a.definition_hash,
            authorization_generation: a.authorization_generation,
        });
    }
    let revision = catalog(f).catalog_revision;
    for pin in &mut pins {
        pin.catalog_revision = revision;
    }
    pins
}
fn request(
    f: &Fixture,
    c: &IntegrationCandidateReceipt,
    pins: Vec<ApprovedCheckPin>,
) -> SelectIntegrationChecks {
    SelectIntegrationChecks {
        command_id: Uuid::new_v4(),
        selection: c.record.request.selection.clone(),
        expected_project_revision: f
            .service
            .project_catalog(&f.session)
            .unwrap()
            .project_revision,
        expected_team_revision: PlanRegistry::new(&f.store)
            .snapshot(c.record.request.selection.expected_team_id)
            .unwrap()
            .unwrap()
            .revision,
        candidate_id: c.record.candidate_id,
        expected_candidate_revision: 1,
        expected_merge_digest: c.record.merge_digest.clone(),
        expected_selection_revision: 0,
        checks: pins,
    }
}
fn context_request(f: &Fixture, c: &IntegrationCandidateReceipt) -> CheckSelectionReadRequest {
    CheckSelectionReadRequest::Context(Box::new(CheckSelectionContextRequest {
        read_id: Uuid::new_v4(),
        candidate_request: c.record.request.clone(),
        candidate_id: c.record.candidate_id,
        expected_candidate_revision: 1,
        expected_merge_digest: c.record.merge_digest.clone(),
        expected_project_revision: f
            .service
            .project_catalog(&f.session)
            .unwrap()
            .project_revision,
    }))
}
fn save_work(p: &Arc<CandidateBroker>, r: &SelectIntegrationChecks) -> Work {
    let SaveStart::Work(w) = p.check_selection.begin_save(p, r).unwrap() else {
        panic!("fresh original worker")
    };
    w
}
fn read_work(p: &Arc<CandidateBroker>, r: &CheckSelectionReadRequest) -> Work {
    let ReadStart::Work(w) = p.check_selection.begin_read(p, r).unwrap() else {
        panic!("fresh original reader")
    };
    w
}
fn save(
    f: &Fixture,
    p: &Arc<CandidateBroker>,
    r: &SelectIntegrationChecks,
) -> CheckSelectionOperation {
    let mut w = save_work(p, r);
    w.held = Some(f.held());
    w.enter_save().unwrap();
    let h = w.held.as_ref().unwrap();
    let result = h
        .service
        .integration_candidates()
        .select_required_checks_user(&h.session, r)
        .map_err(|e| e.to_string());
    if let Ok(receipt) = &result {
        receipt_ok(receipt, Some(r)).unwrap();
    }
    w.save(result).unwrap()
}
fn historical(
    f: &Fixture,
    r: &SelectIntegrationChecks,
) -> Option<IntegrationCheckSelectionReceipt> {
    f.service
        .integration_candidates()
        .required_check_selection_receipt(
            &f.session,
            r.selection.expected_project_id,
            r.candidate_id,
            r.command_id,
        )
        .unwrap()
}
fn read_fixture_request() -> CheckSelectionReadRequest {
    CheckSelectionReadRequest::Eligibility(CheckSelectionInspectRequest {
        read_id: Uuid::new_v4(),
        binding: receipt(&raw("supersession")["firstReceipt"]).binding,
    })
}

#[test]
fn check_selection_desktop_actual_save_ack_recovery_order_and_supersession() {
    let f = Fixture::new();
    let c = candidate(&f);
    let r = request(&f, &c, checks(&f));
    let p = Arc::new(CandidateBroker::default());
    let mut w = save_work(&p, &r);
    w.held = Some(f.held());
    w.enter_save().unwrap();
    let committed = f
        .service
        .integration_candidates()
        .select_required_checks_user(&f.session, &r)
        .unwrap();
    let unknown = w
        .save(Err("lost reply after durable commit".into()))
        .unwrap();
    assert!(unknown.phase == SavePhase::Unconfirmed && unknown.receipt.is_none());
    let before = p.check_selection.operation(&r).unwrap();
    let recovered = p
        .check_selection
        .reconcile_lookup(r.clone(), &before, historical(&f, &r))
        .unwrap();
    assert!(same(
        &recovered.receipt.as_ref().unwrap().record,
        &committed.record
    )
    .unwrap());
    assert!(recovered.operation.as_ref().unwrap().phase == SavePhase::Saved);
    let SaveStart::Cached(ack) = p.check_selection.begin_save(&p, &r).unwrap() else {
        panic!("cached original")
    };
    assert_eq!(
        ack.receipt.as_ref().unwrap().record.request.checks,
        r.checks
    );
    let saved_before = p.check_selection.operation(&r).unwrap();
    assert!(p
        .check_selection
        .reconcile_lookup(r.clone(), &saved_before, None)
        .is_err());
    assert!(same(&saved_before, &p.check_selection.operation(&r).unwrap()).unwrap());
    assert!(!p.check_selection.entries.lock().unwrap().verified_absent);
    let mut next = r.clone();
    next.command_id = Uuid::new_v4();
    next.expected_selection_revision = 1;
    next.checks.reverse();
    let second = save(&f, &p, &next);
    assert_eq!(
        second.receipt.as_ref().unwrap().record.request.checks,
        next.checks
    );
    assert!(same(&historical(&f, &r).unwrap().record, &committed.record).unwrap());
    assert!(f
        .service
        .integration_candidates()
        .inspect_required_check_selection(&f.session, &committed.binding)
        .is_err());
    assert!(f
        .service
        .integration_candidates()
        .inspect_required_check_selection(&f.session, &second.receipt.unwrap().binding)
        .is_ok());
}

fn stale_absence_race(start_terminal: bool) {
    let f = Fixture::new();
    let c = candidate(&f);
    let r = request(&f, &c, checks(&f));
    let p = Arc::new(CandidateBroker::default());
    if start_terminal {
        save_work(&p, &r)
            .save(Err("initial reply missing".into()))
            .unwrap();
    }
    let before = p.check_selection.operation(&r).unwrap();
    let h = f.held();
    let b = Arc::clone(&p.check_selection);
    let original = r.clone();
    let (sampled, sample) = mpsc::sync_channel(1);
    let (release, resume) = mpsc::sync_channel(1);
    let task = std::thread::spawn(move || {
        let absent = h
            .service
            .integration_candidates()
            .required_check_selection_receipt(
                &h.session,
                original.selection.expected_project_id,
                original.candidate_id,
                original.command_id,
            )
            .unwrap();
        assert!(absent.is_none());
        sampled.send(()).unwrap();
        resume.recv().unwrap();
        b.reconcile_lookup(original, &before, absent)
    });
    sample.recv_timeout(Duration::from_secs(10)).unwrap();
    let w = save_work(&p, &r);
    w.enter_save().unwrap();
    let terminal = w
        .save(Err("newer original callback ended without a reply".into()))
        .unwrap();
    release.send(()).unwrap();
    assert!(task.join().unwrap().is_err());
    let after = p.check_selection.operation(&r).unwrap().unwrap();
    assert!(same(&after, &terminal).unwrap());
    assert!(!p.check_selection.entries.lock().unwrap().verified_absent);
    let mut other = r.clone();
    other.command_id = Uuid::new_v4();
    assert!(p.check_selection.begin_save(&p, &other).is_err());
    let fresh = p.check_selection.operation(&r).unwrap();
    p.check_selection
        .reconcile_lookup(r.clone(), &fresh, historical(&f, &r))
        .unwrap();
    assert!(p.check_selection.entries.lock().unwrap().verified_absent);
}
#[test]
fn check_selection_desktop_absent_lookup_cannot_settle_new_same_command() {
    stale_absence_race(false);
}
#[test]
fn check_selection_desktop_terminal_lookup_cannot_settle_completed_retry() {
    stale_absence_race(true);
}

#[test]
fn check_selection_desktop_shutdown_before_entry_keeps_authenticated_absence() {
    let f = Fixture::new();
    let c = candidate(&f);
    let r = request(&f, &c, checks(&f));
    let p = Arc::new(CandidateBroker::default());
    let mut w = save_work(&p, &r);
    w.held = Some(f.held());
    p.check_selection.shutdown();
    assert!(w.enter_save().is_err());
    let ended = w.save(Err("shutdown preceded entry".into())).unwrap();
    assert!(!ended.in_flight && ended.receipt.is_none());
    assert!(historical(&f, &r).is_none());
    assert!(p.check_selection.begin_save(&p, &r).is_err());
}
#[test]
fn check_selection_desktop_shutdown_after_entry_allows_original_atomic_ack() {
    let f = Fixture::new();
    let c = candidate(&f);
    let r = request(&f, &c, checks(&f));
    let p = Arc::new(CandidateBroker::default());
    let mut w = save_work(&p, &r);
    w.held = Some(f.held());
    w.enter_save().unwrap();
    p.check_selection.shutdown();
    assert!(w.enter_save().is_err());
    let receipt = f
        .service
        .integration_candidates()
        .select_required_checks_user(&f.session, &r)
        .unwrap();
    let ended = w.save(Ok(receipt)).unwrap();
    assert!(ended.phase == SavePhase::Saved && !ended.in_flight);
    assert!(same(
        &ended.receipt.unwrap().record,
        &historical(&f, &r).unwrap().record
    )
    .unwrap());
}
#[test]
fn check_selection_desktop_active_lookup_is_local_and_rejects_changed_request() {
    let p = Arc::new(CandidateBroker::default());
    let r = raw_request();
    let w = save_work(&p, &r);
    let local = p.check_selection.operation(&r).unwrap();
    let lookup = lookup_view(r.clone(), local.as_ref(), None);
    assert_eq!(lookup.attempt, "inFlight");
    assert!(lookup.receipt.is_none());
    let mut changed = r.clone();
    changed.checks.reverse();
    assert!(p.check_selection.operation(&changed).is_err());
    assert!(p.check_selection.begin_save(&p, &changed).is_err());
    assert!(ReadPermit::acquire(Arc::clone(&p.check_selection.lookup_busy)).is_ok());
    assert!(ReadPermit::acquire(Arc::clone(&p.read_busy)).is_err());
    drop(w);
    assert!(!p.check_selection.operation(&r).unwrap().unwrap().in_flight);
}
#[test]
fn check_selection_desktop_abandoned_await_keeps_permit_app_lock_through_panic() {
    use std::os::fd::AsRawFd;
    let f = Fixture::new();
    let runtime = f.runtime();
    assert_eq!(
        unsafe {
            libc::flock(
                runtime.lock().unwrap()._application_lock.as_raw_fd(),
                libc::LOCK_EX | libc::LOCK_NB,
            )
        },
        0
    );
    let held = Held::capture(&runtime).unwrap();
    drop(runtime);
    let probe = f.held()._app_lock;
    let p = Arc::new(CandidateBroker::default());
    let r = raw_request();
    let mut w = save_work(&p, &r);
    w.held = Some(held);
    let (started, start) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let (done, end) = mpsc::sync_channel(1);
    let handle = tauri::async_runtime::spawn_blocking(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _work = w;
            started.send(()).unwrap();
            wait.recv().unwrap();
            panic!("injected original worker panic");
        }));
        assert!(result.is_err());
        done.send(()).unwrap();
    });
    start.recv_timeout(Duration::from_secs(5)).unwrap();
    drop(handle);
    assert!(p.read_busy.load(Ordering::Acquire));
    assert_ne!(
        unsafe { libc::flock(probe.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    p.shutdown();
    assert!(p.read_busy.load(Ordering::Acquire));
    release.send(()).unwrap();
    end.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(!p.read_busy.load(Ordering::Acquire));
    assert_eq!(
        unsafe { libc::flock(probe.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    let view = p.check_selection.operation(&r).unwrap().unwrap();
    assert!(!view.in_flight && view.phase == SavePhase::Unconfirmed && view.receipt.is_none());
}

#[test]
fn check_selection_desktop_retired_read_recovers_only_finished_original_identity() {
    let p = Arc::new(CandidateBroker::default());
    let r = read_fixture_request();
    let w = read_work(&p, &r);
    let mut next = r.clone();
    if let CheckSelectionReadRequest::Eligibility(r) = &mut next {
        r.read_id = Uuid::new_v4();
    }
    assert!(p.check_selection.begin_read(&p, &next).is_err());
    let original = w
        .read(Ok(CheckSelectionReadResult::Eligibility {
            receipt: Box::new(receipt(&raw("supersession")["firstReceipt"])),
        }))
        .unwrap();
    assert_eq!(original.revision, 2); // Original IPC reply is deliberately discarded.
    let next_work = read_work(&p, &next);
    let retired = p.check_selection.read_status(&r).unwrap().unwrap();
    assert!(retired.phase == ReadPhase::Retired && !retired.in_flight && retired.result.is_none());
    assert_eq!(retired.revision, 3);
    let ReadStart::Cached(cached) = p.check_selection.begin_read(&p, &r).unwrap() else {
        panic!("retired read must never resample")
    };
    assert!(same(&retired, &cached).unwrap());
    assert!(
        p.check_selection
            .read_status(&next)
            .unwrap()
            .unwrap()
            .in_flight
    );
    let mut changed = r.clone();
    if let CheckSelectionReadRequest::Eligibility(r) = &mut changed {
        r.binding.digest = "f".repeat(64);
    }
    assert!(p.check_selection.read_status(&changed).is_err());
    assert!(p.check_selection.begin_read(&p, &changed).is_err());
    drop(next_work);
    assert!(
        !p.check_selection
            .read_status(&next)
            .unwrap()
            .unwrap()
            .in_flight
    );
    assert!(same(&original.request, &retired.request).unwrap());
}
#[test]
fn check_selection_desktop_retired_read_identity_budget_refuses_without_eviction() {
    let p = Arc::new(CandidateBroker::default());
    let mut r = read_fixture_request();
    let first = r.clone();
    for _ in 0..=MAX_READS {
        read_work(&p, &r)
            .read(Err("synthetic unavailable read".into()))
            .unwrap();
        if let CheckSelectionReadRequest::Eligibility(r) = &mut r {
            r.read_id = Uuid::new_v4();
        }
    }
    assert!(p.check_selection.begin_read(&p, &r).is_err());
    assert!(
        p.check_selection
            .read_status(&first)
            .unwrap()
            .unwrap()
            .phase
            == ReadPhase::Retired
    );
    assert_eq!(
        p.check_selection
            .entries
            .lock()
            .unwrap()
            .retired_reads
            .len(),
        MAX_READS
    );
}
#[test]
fn check_selection_desktop_context_authenticates_original_candidate_even_without_selection() {
    let f = Fixture::new();
    let c = candidate(&f);
    let r = context_request(&f, &c);
    let h = f.held();
    let CheckSelectionReadResult::Context { context } = perform_read(&h, &r).unwrap() else {
        panic!("context")
    };
    assert!(context.current.is_none() && context.non_atomic && !context.execution_available);
    assert!(same(&context.candidate.record, &c.record).unwrap());
    let mut wrong = r.clone();
    if let CheckSelectionReadRequest::Context(r) = &mut wrong {
        r.candidate_request.command_id = Uuid::new_v4();
    }
    assert!(perform_read(&h, &wrong).is_err());
    let mut stale = r.clone();
    if let CheckSelectionReadRequest::Context(r) = &mut stale {
        r.expected_project_revision += 1;
    }
    assert!(perform_read(&h, &stale).is_err());
    let mut altered = r;
    if let CheckSelectionReadRequest::Context(r) = &mut altered {
        r.expected_merge_digest = "f".repeat(64);
    }
    assert!(perform_read(&h, &altered).is_err());
}
#[test]
fn check_selection_desktop_context_changes_detect_catalog_and_saved_head_drift() {
    let f = Fixture::new();
    let c = candidate(&f);
    let CheckSelectionReadRequest::Context(r) = context_request(&f, &c) else {
        panic!("context")
    };
    let h = f.held();
    let before = context_once(&h, &r).unwrap();
    let pins = checks(&f);
    let after = context_once(&h, &r).unwrap();
    assert!(!same(&before, &after).unwrap());
    let request = request(&f, &c, pins);
    f.service
        .integration_candidates()
        .select_required_checks_user(&f.session, &request)
        .unwrap();
    let saved = context_once(&h, &r).unwrap();
    assert!(!same(&after, &saved).unwrap());
    assert!(same(&saved.current.unwrap().record.request, &request).unwrap());
}
#[test]
fn check_selection_desktop_exact_old_receipt_survives_disabled_catalog() {
    let f = Fixture::new();
    let c = candidate(&f);
    let r = request(&f, &c, checks(&f));
    let p = Arc::new(CandidateBroker::default());
    let saved = save(&f, &p, &r).receipt.unwrap();
    change(
        &f,
        ProjectCheckOperation::Disable {
            check_id: r.checks[0].check_id,
            definition_revision: r.checks[0].definition_revision,
            definition_hash: r.checks[0].definition_hash.clone(),
        },
    );
    let historical = historical(&f, &r).unwrap();
    assert!(same(&historical.record, &saved.record).unwrap());
    let inspect = CheckSelectionReadRequest::Eligibility(CheckSelectionInspectRequest {
        read_id: Uuid::new_v4(),
        binding: saved.binding,
    });
    assert!(perform_read(&f.held(), &inspect).is_err());
    let view = read_work(&p, &inspect)
        .read(perform_read(&f.held(), &inspect))
        .unwrap();
    assert!(
        view.phase == ReadPhase::Unavailable && view.result.is_none() && !view.execution_available
    );
}
#[test]
fn check_selection_desktop_bounds_reject_unsafe_numbers_and_preserve_opaque_strings() {
    checked_bound(
        &json!({"number":MAX_SAFE,"text":"18446744073709551615 -1 1e99 \\\""}),
        1024,
    )
    .unwrap();
    assert!(checked_bound(&json!({"number":MAX_SAFE+1}), 1024).is_err());
    assert!(checked_bound(&json!({"number":u64::MAX}), 1024).is_err());
    assert!(checked_bound(&json!({"number":-1}), 1024).is_err());
    assert!(checked_bound(&json!({"number":1.25}), 1024).is_err());
    assert!(checked_bound(&"x".repeat(OUTPUT_BYTES), OUTPUT_BYTES).is_err());
    let mut r = raw_request();
    request_ok(&r).unwrap();
    r.expected_selection_revision = MAX_SAFE;
    assert!(request_ok(&r).is_err());
}
#[test]
fn check_selection_desktop_strict_request_identity_and_pin_bounds() {
    let r = raw_request();
    let mut bad = r.clone();
    bad.checks.push(bad.checks[0].clone());
    assert!(request_ok(&bad).is_err());
    let mut bad = r.clone();
    bad.checks[1].catalog_revision += 1;
    assert!(request_ok(&bad).is_err());
    let mut bad = r.clone();
    bad.checks.clear();
    assert!(request_ok(&bad).is_err());
    let mut bad = r.clone();
    bad.expected_merge_digest = "a".repeat(REQUEST_BYTES);
    assert!(request_ok(&bad).is_err());
    let mut v = serde_json::to_value(&r).unwrap();
    v["path"] = json!("/unrequested");
    assert!(serde_json::from_value::<SelectIntegrationChecks>(v).is_err());
    let mut v = serde_json::to_value(read_fixture_request()).unwrap();
    v["extra"] = json!(true);
    assert!(serde_json::from_value::<CheckSelectionReadRequest>(v).is_err());
    let mut v = serde_json::to_value(read_fixture_request()).unwrap();
    v["request"].as_object_mut().unwrap().remove("readId");
    assert!(serde_json::from_value::<CheckSelectionReadRequest>(v).is_err());
}

// The core envelopes are actual Rust producer bytes. These adapters serialize
// the public native DTOs; mapping fixture records is not a newly executed save.
#[test]
fn check_selection_desktop_actual_core_wire_and_native_journey_export() {
    let supersession = raw("supersession");
    let revocation = raw("revocation");
    let mut mapped = serde_json::Map::new();
    for (name, source) in [("supersession", &supersession), ("revocation", &revocation)] {
        let names: &[&str] = if name == "supersession" {
            &[
                "firstReceipt",
                "secondReceipt",
                "exactDuplicateAck",
                "currentHead",
                "reopenedOldReceipt",
                "currentInspection",
            ]
        } else {
            &[
                "originalReceipt",
                "historicalAckAfterDisableAndStop",
                "savedHeadAfterDisableAndStop",
            ]
        };
        let mut cases = serde_json::Map::new();
        for key in names {
            let receipt = receipt(&source[*key]);
            let operation = CheckSelectionOperation {
                request: receipt.record.request.clone(),
                revision: 2,
                phase: SavePhase::Saved,
                in_flight: false,
                receipt: Some(receipt),
                retry_available: false,
                execution_available: false,
            };
            checked_bound(&operation, OUTPUT_BYTES).unwrap();
            cases.insert((*key).into(), serde_json::to_value(operation).unwrap());
        }
        mapped.insert(name.into(), Value::Object(cases));
    }
    let f = Fixture::new();
    let c = candidate(&f);
    let r = request(&f, &c, checks(&f));
    let p = Arc::new(CandidateBroker::default());
    let context_request = context_request(&f, &c);
    let context = read_work(&p, &context_request)
        .read(perform_read(&f.held(), &context_request))
        .unwrap();
    assert!(context.phase == ReadPhase::Complete);
    let saved = save(&f, &p, &r);
    let selection = saved.receipt.as_ref().unwrap();
    let inspect_request = CheckSelectionReadRequest::Eligibility(CheckSelectionInspectRequest {
        read_id: Uuid::new_v4(),
        binding: selection.binding.clone(),
    });
    let inspection = read_work(&p, &inspect_request)
        .read(perform_read(&f.held(), &inspect_request))
        .unwrap();
    let retired = p
        .check_selection
        .read_status(&context_request)
        .unwrap()
        .unwrap();
    assert!(retired.phase == ReadPhase::Retired);
    let before = p.check_selection.operation(&r).unwrap();
    let lookup = p
        .check_selection
        .reconcile_lookup(r.clone(), &before, historical(&f, &r))
        .unwrap();
    let envelope = json!({"schemaVersion":1,"provenance":{"mapping":"actualCoreProducerReceiptsNativeDtoSerialization","journey":"actualEncryptedServiceAndNativeBrokerWithSyntheticVolumeBackend","executionAvailable":false},
        "mapped":mapped,"journey":{"candidate":c,"contextRequest":context_request,"context":context,"request":r,"saved":saved,"lookup":lookup,"inspectRequest":inspect_request,"inspection":inspection,"retired":retired}});
    if let Some(path) = std::env::var_os("CODESWITCH_SELECTION_DESKTOP_WIRE") {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        serde_json::to_writer_pretty(&mut file, &envelope).unwrap();
        std::io::Write::write_all(&mut file, b"\n").unwrap();
        file.sync_all().unwrap();
    }
}
