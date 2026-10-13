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
use crate::{
    managed_workspace::WorkspaceMountBackend,
    plan_desktop::ProductionSelectionRequest,
    workspace_jobs::{
        PrepareAssignmentWorkspaceRequest, WorkspacePreparationStage, WorkspacePreparationView,
    },
    workspace_storage::{KeyVaultFailure, WorkspaceKeyVault, WorkspaceVolumeBackend},
    Actor,
};
use codeswitch_providers::ProviderKind;
use codeswitch_storage::BlobStore;
use codeswitch_storage::Store;
use codeswitch_workspace::{VolumeLifecycleState, VolumeReconciliation, VolumeStatus};
use std::path::{Path, PathBuf};
use std::{
    collections::HashMap,
    fs,
    os::unix::fs::PermissionsExt,
    process::Command as Process,
    sync::{Arc, Mutex},
};
use zeroize::Zeroizing;

const KEY: [u8; 32] = [19; 32];
pub(crate) struct Fixture {
    pub(crate) _temp: tempfile::TempDir,
    _provider_lock: codeswitch_storage::RetainedApplicationLock,
    pub(crate) service: CoordinatorService,
    pub(crate) session: CoreSession,
    blobs: BlobStore,
    source: PathBuf,
    root: PathBuf,
    pub(crate) database: PathBuf,
    requests: Vec<PrepareAssignmentWorkspaceRequest>,
}
impl Fixture {
    pub(crate) fn new() -> Self {
        Self::with_service(|mut service| {
            service.runtime_policy_trust = crate::runtime_policy::PRODUCTION_TRUST;
            service
        })
    }

    fn with_service(configure: impl FnOnce(CoordinatorService) -> CoordinatorService) -> Self {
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
        let database = temp.path().join("projects.db");
        let (service, session, provider_lock) =
            crate::connections::current::tests::fixture_service(temp.path(), &KEY);
        let service = configure(service);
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
            .filter(|assignment| assignment.provider == ProviderKind::Codex)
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
        let record: serde_json::Value = serde_json::from_value(
            store
                .load_projection(&format!("workspace.preparation.v1.{}", self.job))
                .unwrap()
                .unwrap()
                .value,
        )
        .unwrap();
        serde_json::from_value(record["view"]["stage"].clone()).unwrap()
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
            Err(denied("Synthetic mount is gone"))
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

fn synthetic_configuration(
    f: &Fixture,
    workspace: &ManagedWorkspaceExecution<'_>,
) -> TrustedWorkerConfiguration {
    synthetic_configuration_for(&f.service, &f.session, f._temp.path(), workspace)
}
pub(crate) fn synthetic_configuration_for(
    service: &CoordinatorService,
    session: &CoreSession,
    temp: &Path,
    workspace: &ManagedWorkspaceExecution<'_>,
) -> TrustedWorkerConfiguration {
    synthetic_configuration_for_scenario(service, session, temp, workspace, "normal")
}
pub(crate) fn synthetic_configuration_for_scenario(
    service: &CoordinatorService,
    session: &CoreSession,
    temp: &Path,
    workspace: &ManagedWorkspaceExecution<'_>,
    scenario: &str,
) -> TrustedWorkerConfiguration {
    use crate::admission::{
        AccountAttemptLimit, AdmissionSetting, NativeExecutionProfile, NativeProfileObservation,
        ProjectAdmissionPolicy,
    };
    use crate::connections::{ConnectionCommand, ConnectionOperation};
    use codeswitch_providers::{
        session::{SessionAccess, SessionProfile},
        AuthenticationState, BillingSource, ChargeExposure, ConnectionObservation,
    };
    use codeswitch_runner::{RunnerCommand, RunnerIoMode, RunnerPolicy, MAX_CAPTURE_BYTES};
    let observed = ConnectionObservation {
        provider: ProviderKind::Codex,
        installed: true,
        version: Some("0.153.4".into()),
        authentication: AuthenticationState::Authenticated,
        auth_mode: ConnectionAuthMode::Subscription,
        account_fingerprint: Some("a".repeat(64)),
        account_label: Some("synthetic@example.invalid".into()),
        observed_at: chrono::Utc::now().to_rfc3339(),
        billing_source: BillingSource::Unknown,
        credential_precedence_verified: false,
        execution_eligible: false,
        detail: "Synthetic fixture only".into(),
    };
    let registry = service
        .update_connection(
            &ConnectionCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: service.connections().unwrap().revision,
                actor: Actor::User,
                operation: ConnectionOperation::Connect {
                    provider: ProviderKind::Codex,
                    expected_fingerprint: "a".repeat(64),
                    expected_runtime_version: "0.153.4".into(),
                },
            },
            Some(&observed),
        )
        .unwrap();
    let connection = &registry.connections[0];
    let binding = crate::execution::ConnectionBinding {
        id: connection.id.parse().unwrap(),
        generation: connection.generation,
        provider: ProviderKind::Codex,
        account_fingerprint: connection.account_fingerprint.clone(),
        runtime_version: connection.version.clone(),
        configuration_digest: "b".repeat(64),
    };
    let profile = SessionProfile::new(
        ProviderKind::Codex,
        binding.runtime_version.clone(),
        binding.configuration_digest.clone(),
        workspace.root().into(),
        "synthetic-model".into(),
        SessionAccess::ReadOnly,
    )
    .unwrap();
    let provider = temp.join("native-child.py");
    fs::write(
        &provider,
        include_bytes!("../tests/fixtures/native_transport_helper.py"),
    )
    .unwrap();
    let marker = temp.join("native-turns");
    let command = RunnerCommand {
        program: "/usr/bin/python3".into(),
        arguments: vec![
            provider.to_str().unwrap().into(),
            "provider".into(),
            scenario.into(),
            marker.to_str().unwrap().into(),
        ],
        working_directory: workspace.root().into(),
        environment: Default::default(),
    };
    let policy = RunnerPolicy {
        heartbeat_timeout_ms: 2_000,
        max_runtime_ms: 10_000,
        stop_grace_ms: 50,
        max_output_bytes: MAX_CAPTURE_BYTES,
        io_mode: RunnerIoMode::Duplex,
    };
    let helper_path = std::env::var_os("CODESWITCH_RUNNER_TEST_HELPER")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::current_exe()
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("codeswitch-runner")
        });
    let profile_id = Uuid::new_v4();
    let admission = AdmissionService::new(&service.store);
    admission
        .record_profile(
            session,
            &Uuid::new_v4().to_string(),
            admission.snapshot().unwrap().revision,
            NativeProfileObservation::observed_launch(
                NativeExecutionProfile {
                    id: profile_id,
                    connection: binding.clone(),
                    role: AdmissionRole::Worker,
                    profile_hash: profile.digest(),
                    charge_exposure: ChargeExposure::Unknown,
                    expires_at_ms: now() + 60_000,
                    credential_precedence_evidence: Uuid::new_v4(),
                    containment_evidence: Uuid::new_v4(),
                    runtime_profile_evidence: Uuid::new_v4(),
                    revoked: false,
                },
                &profile,
                &command,
                &policy,
            )
            .unwrap(),
        )
        .unwrap();
    for setting in [
        AdmissionSetting::SetProjectPolicy(ProjectAdmissionPolicy {
            project_id: workspace.binding().project_id.parse().unwrap(),
            revision: 1,
            allowed_profiles: BTreeSet::from([profile_id]),
            allow_unattended: false,
            max_active_attempts: 2,
            max_total_attempts: 4,
        }),
        AdmissionSetting::SetAccountLimit(AccountAttemptLimit {
            connection_id: binding.id,
            max_active_attempts: 2,
            max_total_attempts: 4,
        }),
    ] {
        admission
            .update_setting(
                session,
                &Uuid::new_v4().to_string(),
                admission.snapshot().unwrap().revision,
                &Actor::User,
                setting,
            )
            .unwrap();
    }
    TrustedWorkerConfiguration {
        profile_id,
        acknowledgment_capability: AcknowledgmentCapability::Unavailable,
        launch: WorkerLaunchConfiguration {
            helper_path,
            command,
            policy,
            profile,
            app_version: "0.1.0".into(),
            client_message_id: Uuid::nil(),
            handshake_timeout: std::time::Duration::from_secs(3),
        },
    }
}

fn request(f: &Fixture, job: Uuid) -> PrepareAssignmentWorkerRequest {
    PrepareAssignmentWorkerRequest {
        command_id: "prepare-native-worker".into(),
        job_id: job,
        expected_job_revision: f
            .service
            .assignment_workspaces()
            .get(&f.session, job)
            .unwrap()
            .revision,
    }
}

pub(crate) fn with_ready(f: &Fixture, run: impl FnOnce(Uuid, &ManagedWorkspaceExecution<'_>)) {
    with_ready_result(f, |job, workspace| {
        run(job, workspace);
        Ok(())
    })
    .unwrap();
}
pub(crate) fn with_ready_result(
    f: &Fixture,
    run: impl FnOnce(Uuid, &ManagedWorkspaceExecution<'_>) -> Result<()>,
) -> Result<()> {
    let job = f.create(0);
    let backend = f.fake(job.job_id);
    f.service.assignment_workspaces().with_prepared_backends(
        &f.session,
        job.job_id,
        &f.blobs,
        &VolumeOperationOptions::default(),
        (backend.clone(), backend.clone(), backend),
        |workspace| run(job.job_id, workspace),
    )
}

#[test]
fn producer_pins_plan_workspace_context_and_exact_retry_without_inference() {
    let f = Fixture::new();
    with_ready(&f, |job, workspace| {
        let config = synthetic_configuration(&f, workspace);
        fs::remove_dir_all(&f.source).unwrap();
        let command = request(&f, job);
        let prepared = f
            .service
            .prepare_assignment_worker(
                &f.session,
                &command,
                workspace,
                &config,
                &VolumeOperationOptions::default(),
            )
            .unwrap();
        assert_eq!(prepared.view().job_id, job);
        assert_worker_request_owned(
            &f.service.store,
            job,
            &command.command_id,
            prepared.view().project_id,
        );
        assert_eq!(
            prepared.view().workspace_id,
            workspace.binding().workspace_id
        );
        assert!(!prepared.view().client_message_id.is_nil());
        assert!(!prepared.view().execution_available);
        let state = ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap();
        assert_eq!(state.runs.len(), 1);
        assert_eq!(state.runs[&prepared.view().run_id].actions.len(), 1);
        let context = ContextDeliveryService::new(&f.service.store)
            .snapshot(prepared.view().run_id, prepared.view().action_id)
            .unwrap()
            .unwrap();
        assert_eq!(context.record.state, ContextDeliveryState::Queued);
        assert!(!context.recovery_required);
        assert_eq!(
            context.record.package.manifest.binding.workspace_id,
            Some(workspace.binding().workspace_id.to_string())
        );
        let shared = TeamContextService::new(&f.service.store)
            .snapshot(prepared.view().run_id, prepared.view().action_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            shared.recipient.assignment_id,
            Some(prepared.view().assignment_id)
        );
        assert_eq!(
            value(&shared.package).unwrap(),
            value(&context.record.package).unwrap()
        );
        assert!(
            !shared.entries.is_empty(),
            "Worker preparation must ingest committed production evidence without a UI refresh"
        );
        assert!(shared.entries.iter().all(|entry| !entry.update.instruction));
        assert!(context.record.package.manifest.binding.evidence_watermark > 0);
        assert!(context
            .record
            .package
            .provider_input
            .contains("Working implementation"));
        let recipients = f
            .service
            .team_inbox_recipients(&f.session, prepared.view().team_id)
            .unwrap();
        assert_eq!(recipients.recipients.len(), 3);
        for recipient in &recipients.recipients {
            assert!(context
                .record
                .package
                .provider_input
                .contains(&recipient.agent_id.to_string()));
        }
        let inbox = f
            .service
            .team_inbox(
                &f.session,
                &crate::team_inbox::RecipientInboxQuery {
                    recipient: shared.recipient.clone(),
                    after: None,
                    limit: 16,
                },
            )
            .unwrap();
        assert_eq!(inbox.included_through, 0);
        assert_eq!(inbox.provider_accepted_through, 0);
        assert_eq!(inbox.acknowledged_through, 0);
        let retry = f
            .service
            .prepare_assignment_worker(
                &f.session,
                &command,
                workspace,
                &config,
                &VolumeOperationOptions::default(),
            )
            .unwrap();
        assert_eq!(
            value(retry.view()).unwrap(),
            value(prepared.view()).unwrap()
        );
        assert_eq!(
            value(retry.request()).unwrap(),
            value(prepared.request()).unwrap()
        );
        assert_eq!(
            value(
                &TeamContextService::new(&f.service.store)
                    .snapshot(prepared.view().run_id, prepared.view().action_id)
                    .unwrap()
                    .unwrap()
            )
            .unwrap(),
            value(&shared).unwrap(),
        );
        assert_eq!(
            ExecutionAuthority::new(&f.service.store)
                .snapshot()
                .unwrap()
                .revision,
            state.revision
        );
        let admission = AdmissionService::new(&f.service.store).snapshot().unwrap();
        assert_eq!(admission.profiles.len(), 1);
        assert!(admission.attempts.is_empty() && admission.acknowledgments.is_empty());
        assert!(!f._temp.path().join("native-turns").exists());
        let mut wrong = command;
        wrong.job_id = Uuid::new_v4();
        assert!(f
            .service
            .prepare_assignment_worker(
                &f.session,
                &wrong,
                workspace,
                &config,
                &VolumeOperationOptions::default()
            )
            .is_err());
    });
}

#[test]
fn producer_settles_original_sealed_context_after_partial_commit_without_new_grants() {
    let f = Fixture::new();
    with_ready(&f, |job, workspace| {
        let config = synthetic_configuration(&f, workspace);
        let command = request(&f, job);
        crate::team_context::fixture_fail_next_after_seal();
        assert!(f
            .service
            .prepare_assignment_worker(
                &f.session,
                &command,
                workspace,
                &config,
                &VolumeOperationOptions::default(),
            )
            .is_err());
        let original = f.service.worker_request_record(job).unwrap().unwrap();
        assert_eq!(original.revision, 1);
        let shared = TeamContextService::new(&f.service.store)
            .snapshot(original.view.run_id, original.view.action_id)
            .unwrap()
            .unwrap();
        assert!(ContextDeliveryService::new(&f.service.store)
            .snapshot(original.view.run_id, original.view.action_id)
            .unwrap()
            .is_none());
        let execution = value(
            &ExecutionAuthority::new(&f.service.store)
                .snapshot()
                .unwrap(),
        )
        .unwrap();
        let resumed = f
            .service
            .prepare_assignment_worker(
                &f.session,
                &command,
                workspace,
                &config,
                &VolumeOperationOptions::default(),
            )
            .unwrap();
        assert_eq!(resumed.view().run_id, original.view.run_id);
        assert_eq!(resumed.view().action_id, original.view.action_id);
        assert_eq!(resumed.view().dispatch_id, original.view.dispatch_id);
        assert_eq!(
            resumed.view().context_hash,
            shared.package.manifest.content_hash
        );
        assert_eq!(
            value(
                &TeamContextService::new(&f.service.store)
                    .snapshot(original.view.run_id, original.view.action_id)
                    .unwrap()
                    .unwrap()
            )
            .unwrap(),
            value(&shared).unwrap()
        );
        assert_eq!(
            value(
                &ExecutionAuthority::new(&f.service.store)
                    .snapshot()
                    .unwrap()
            )
            .unwrap(),
            execution
        );
        assert!(crate::native_worker::setup_snapshot(
            &f.service.store,
            original.view.run_id,
            original.view.action_id
        )
        .unwrap()
        .is_none());
        assert!(AdmissionService::new(&f.service.store)
            .snapshot()
            .unwrap()
            .attempts
            .is_empty());
        assert!(!f._temp.path().join("native-turns").exists());
    });
}

#[test]
fn producer_rejects_replaced_shared_snapshot_before_native_setup() {
    let f = Fixture::new();
    with_ready(&f, |job, workspace| {
        let config = synthetic_configuration(&f, workspace);
        let prepared = f
            .service
            .prepare_assignment_worker(
                &f.session,
                &request(&f, job),
                workspace,
                &config,
                &VolumeOperationOptions::default(),
            )
            .unwrap();
        let shared_key = format!(
            "team.context.snapshot.v1:{}:{}",
            prepared.view().run_id,
            prepared.view().action_id
        );
        let mut projection = f
            .service
            .store
            .load_projection(&shared_key)
            .unwrap()
            .unwrap();
        projection.value["capturedAt"] = "1970-01-01T00:00:00Z".into();
        f.service
            .store
            .commit(
                &shared_key,
                projection.revision,
                "replace-shared-snapshot",
                &projection.value,
                &[],
            )
            .unwrap();
        assert!(f
            .service
            .prepare_assignment_native_turn(
                &f.session,
                workspace,
                &prepared,
                &config,
                VolumeOperationOptions::default(),
                Arc::new(AtomicBool::new(false)),
            )
            .is_err());
        assert!(crate::native_worker::setup_snapshot(
            &f.service.store,
            prepared.view().run_id,
            prepared.view().action_id
        )
        .unwrap()
        .is_none());
        assert!(!f._temp.path().join("native-turns").exists());
        assert!(AdmissionService::new(&f.service.store)
            .snapshot()
            .unwrap()
            .attempts
            .is_empty());
    });
}

#[test]
fn producer_rejects_unqualified_configuration_before_reservation_or_intent() {
    for bad in ["missing", "launch", "job", "revision"] {
        let f = Fixture::new();
        with_ready(&f, |job, workspace| {
            let mut config = synthetic_configuration(&f, workspace);
            let mut command = request(&f, job);
            match bad {
                "missing" => config.profile_id = Uuid::new_v4(),
                "launch" => config.launch.command.arguments.push("unqualified".into()),
                "job" => command.job_id = Uuid::new_v4(),
                _ => command.expected_job_revision += 1,
            }
            assert!(f
                .service
                .prepare_assignment_worker(
                    &f.session,
                    &command,
                    workspace,
                    &config,
                    &VolumeOperationOptions::default()
                )
                .is_err());
            assert!(f.service.worker_request_record(job).unwrap().is_none());
            assert!(ExecutionAuthority::new(&f.service.store)
                .snapshot()
                .unwrap()
                .runs
                .is_empty());
        });
    }
}

#[test]
fn producer_guards_plan_and_profile_changes_before_reserve_and_action() {
    for (stage, change) in [
        ("before-reserve", "plan"),
        ("before-reserve", "profile"),
        ("after-reserve", "profile"),
    ] {
        let f = Fixture::new();
        with_ready(&f, |job, workspace| {
            let config = synthetic_configuration(&f, workspace);
            let command = request(&f, job);
            let path = f.database.clone();
            let session = f.session.clone();
            let team = f.requests[0].selection.expected_team_id;
            let profile = config.profile_id;
            TEST_HOOK.with(|slot| {
                *slot.borrow_mut() = Some((
                    stage,
                    Box::new(move || {
                        let store = Store::open(path, &KEY).unwrap();
                        if change == "plan" {
                            let plans = PlanRegistry::new(&store);
                            plans
                                .execute(
                                    &session,
                                    &crate::plans::PlanCommand {
                                        command_id: "racing-stop".into(),
                                        expected_revision: plans
                                            .snapshot(team)
                                            .unwrap()
                                            .unwrap()
                                            .revision,
                                        team_id: team,
                                        actor: crate::plans::PlanActor::User,
                                        operation: crate::plans::PlanOperation::Stop,
                                    },
                                )
                                .unwrap();
                        } else {
                            let service = CoordinatorService::new(store);
                            // This independent racing connection must authenticate
                            // current admission before making the real revocation.
                            crate::admission::initialization::inspect_current_fixture(
                                &service, &session,
                            );
                            let admission = AdmissionService::new(&service.store);
                            admission
                                .update_setting(
                                    &session,
                                    "racing-revoke",
                                    admission.snapshot().unwrap().revision,
                                    &Actor::User,
                                    crate::admission::AdmissionSetting::RevokeProfile {
                                        profile_id: profile,
                                    },
                                )
                                .unwrap();
                        }
                    }),
                ))
            });
            assert!(f
                .service
                .prepare_assignment_worker(
                    &f.session,
                    &command,
                    workspace,
                    &config,
                    &VolumeOperationOptions::default()
                )
                .is_err());
            let original = f.service.worker_request_record(job).unwrap().unwrap();
            assert_eq!(original.revision, 1);
            let state = ExecutionAuthority::new(&f.service.store)
                .snapshot()
                .unwrap();
            assert_eq!(state.runs.len(), usize::from(stage == "after-reserve"));
            assert!(state.runs.values().all(|run| run.actions.is_empty()));
            assert!(f
                .service
                .prepare_assignment_worker(
                    &f.session,
                    &command,
                    workspace,
                    &config,
                    &VolumeOperationOptions::default()
                )
                .is_err());
            assert_eq!(
                f.service
                    .worker_request_record(job)
                    .unwrap()
                    .unwrap()
                    .view
                    .run_id,
                original.view.run_id
            );
        });
    }
}

#[test]
fn producer_history_rejects_projection_replacement_and_renderer_authority() {
    let f = Fixture::new();
    with_ready(&f, |job, workspace| {
        let config = synthetic_configuration(&f, workspace);
        let command = request(&f, job);
        f.service
            .prepare_assignment_worker(
                &f.session,
                &command,
                workspace,
                &config,
                &VolumeOperationOptions::default(),
            )
            .unwrap();
        let mut forged = f
            .service
            .store
            .load_projection(&key(job))
            .unwrap()
            .unwrap()
            .value;
        forged["revision"] = 3.into();
        forged["view"]["runId"] = Uuid::new_v4().to_string().into();
        f.service
            .store
            .commit(&key(job), 2, "forged-latest", &forged, &[])
            .unwrap();
        assert!(f.service.worker_request_record(job).is_err());
        for forbidden in [
            "profileId",
            "runId",
            "actor",
            "configuration",
            "acknowledgmentId",
        ] {
            let mut input = value(&command).unwrap();
            input[forbidden] = "not trusted".into();
            assert!(serde_json::from_value::<PrepareAssignmentWorkerRequest>(input).is_err());
        }
    });
}

#[test]
fn producer_restart_does_not_reconstruct_an_eligible_request() {
    let f = Fixture::new();
    let job = f.create(0);
    let backend = f.fake(job.job_id);
    let result = f.service.assignment_workspaces().with_prepared_backends(
        &f.session,
        job.job_id,
        &f.blobs,
        &VolumeOperationOptions::default(),
        (backend.clone(), backend.clone(), backend),
        |workspace| {
            let config = synthetic_configuration(&f, workspace);
            let command = request(&f, job.job_id);
            f.service
                .prepare_assignment_worker(
                    &f.session,
                    &command,
                    workspace,
                    &config,
                    &VolumeOperationOptions::default(),
                )
                .unwrap();
            let restarted = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
            let session = restarted.begin_execution_lifecycle().unwrap();
            assert!(restarted
                .prepare_assignment_worker(
                    &session,
                    &command,
                    workspace,
                    &config,
                    &VolumeOperationOptions::default()
                )
                .is_err());
            assert_eq!(
                ExecutionAuthority::new(&restarted.store)
                    .snapshot()
                    .unwrap()
                    .runs
                    .len(),
                1
            );
            Ok(())
        },
    );
    assert!(
        result.is_err(),
        "the old owner must observe its fenced core"
    );
}

#[test]
fn complete_job_producer_native_confirmation_path_writes_exactly_one_synthetic_turn() {
    use crate::{
        approval_desktop::ApprovalRegistry,
        worker_turn_desktop::{
            WorkerTurnConfirmationInput, WorkerTurnRegistry, WorkerTurnWaitOptions,
        },
    };
    // This fixture reaches actual native submission. Pin and install the
    // synthetic policy on the same service retained by its nested native owner;
    // the ordinary fixture and production constructors keep empty trust.
    let f = Fixture::with_service(|service| {
        service
            .install_runtime_policy(
                Uuid::new_v4(),
                &crate::runtime_policy::tests::sign(crate::runtime_policy::tests::payload(1, true)),
            )
            .unwrap();
        service
    });
    assert!(f.service.runtime_policy_readiness().inference_enabled);
    let mut delivered_recipient = None;
    with_ready(&f, |job, workspace| {
        let config = synthetic_configuration(&f, workspace);
        assert!(
            config.launch.helper_path.is_file(),
            "Build codeswitch-runner before this synthetic helper fixture"
        );
        let command = request(&f, job);
        let prepared = f
            .service
            .prepare_assignment_worker(
                &f.session,
                &command,
                workspace,
                &config,
                &VolumeOperationOptions::default(),
            )
            .unwrap();
        let native = f
            .service
            .prepare_assignment_native_turn(
                &f.session,
                workspace,
                &prepared,
                &config,
                VolumeOperationOptions::default(),
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
        assert!(!f._temp.path().join("native-turns").exists());
        let registry = Arc::new(WorkerTurnRegistry::default());
        let approvals = ApprovalRegistry::default();
        std::thread::scope(|scope| {
            let controller = registry.clone();
            scope.spawn(move || {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                loop {
                    if let Some(view) = controller
                        .views()
                        .unwrap()
                        .into_iter()
                        .find(|v| v.confirm_available)
                    {
                        controller
                            .confirm(WorkerTurnConfirmationInput {
                                dispatch_id: view.dispatch_id,
                                expected_revision: view.revision,
                                review_digest: view.review_digest,
                                command_id: "confirm-exact-worker".into(),
                                acknowledge_charge_exposure: true,
                            })
                            .unwrap();
                        return;
                    }
                    assert!(
                        std::time::Instant::now() < deadline,
                        "confirmation was not offered"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            });
            f.service
                .drive_worker_turn(
                    &f.session,
                    native,
                    &registry,
                    &approvals,
                    WorkerTurnWaitOptions::bounded(
                        std::time::Duration::from_secs(5),
                        std::time::Duration::from_secs(2),
                    )
                    .unwrap(),
                )
                .unwrap();
        });
        assert_eq!(
            fs::read_to_string(f._temp.path().join("native-turns"))
                .unwrap()
                .lines()
                .count(),
            1
        );
        let setup = crate::native_worker::setup_snapshot(
            &f.service.store,
            prepared.view().run_id,
            prepared.view().action_id,
        )
        .unwrap()
        .unwrap();
        for stage in ["intent", "ready"] {
            assert_original_project_owned(
                &f.service.store,
                &format!(
                    "native.worker.setup.v1:{}:{}",
                    setup.run_id, setup.action_id
                ),
                &format!("native-worker-setup-{stage}.{}", setup.dispatch_id),
                setup.project_id,
            );
        }
        let admission = AdmissionService::new(&f.service.store).snapshot().unwrap();
        let attempt = &admission.attempts[&prepared.view().dispatch_id];
        assert_eq!(
            Some(attempt.request_hash.as_str()),
            setup.frame_digest.as_deref()
        );
        assert!(attempt.acknowledged_by.is_some());
        let saved = crate::native_dispatch::snapshot(
            &f.service.store,
            prepared.view().run_id,
            prepared.view().action_id,
        )
        .unwrap()
        .unwrap();
        assert!(saved.input_written && saved.provider_accepted && saved.terminal.is_some());
        for (primary, original) in [
            (
                format!("worker.turn.review.v1:{}", prepared.view().dispatch_id),
                format!("worker-turn-review.{}", prepared.view().dispatch_id),
            ),
            (
                format!(
                    "worker.turn.confirmation.v1:{}",
                    prepared.view().dispatch_id
                ),
                format!("worker-turn-confirm.{}", prepared.view().dispatch_id),
            ),
        ] {
            assert_original_project_owned(
                &f.service.store,
                &primary,
                &original,
                prepared.view().project_id,
            );
        }

        let shared = TeamContextService::new(&f.service.store)
            .snapshot(prepared.view().run_id, prepared.view().action_id)
            .unwrap()
            .unwrap();
        let captured = fs::read_to_string(f._temp.path().join("native-turns.input.jsonl")).unwrap();
        assert_eq!(captured.lines().count(), 1);
        let frame: serde_json::Value = serde_json::from_str(captured.trim()).unwrap();
        assert_eq!(frame["method"], "turn/start");
        assert_eq!(
            frame["params"]["input"][0]["text"],
            shared.package.provider_input
        );
        assert_eq!(
            format!("{:x}", Sha256::digest(captured.as_bytes())),
            saved.wire_digest
        );
        assert!(!shared.entries.is_empty());
        for entry in &shared.entries {
            assert!(shared
                .package
                .manifest
                .included_event_ids
                .contains(&entry.update.source.event_id.to_string()));
        }
        let inbox = f
            .service
            .team_inbox(
                &f.session,
                &crate::team_inbox::RecipientInboxQuery {
                    recipient: shared.recipient.clone(),
                    after: None,
                    limit: 16,
                },
            )
            .unwrap();
        let included = shared.entries.last().unwrap().sequence;
        assert_eq!(inbox.included_through, included);
        assert_eq!(inbox.provider_accepted_through, included);
        assert_eq!(
            inbox.acknowledged_through, 0,
            "The synthetic provider has no acknowledgment capability"
        );
        assert!(!inbox.execution_available);
        delivered_recipient = Some((shared.recipient, included));
        assert_eq!(saved.effects, "unknown");
        assert!(!registry.views().unwrap()[0].live);
        assert!(f
            .service
            .prepare_assignment_native_turn(
                &f.session,
                workspace,
                &prepared,
                &config,
                VolumeOperationOptions::default(),
                Arc::new(AtomicBool::new(false))
            )
            .is_err());
        assert_eq!(
            fs::read_to_string(f._temp.path().join("native-turns"))
                .unwrap()
                .lines()
                .count(),
            1
        );
    });
    let live_history = history_items(&f.service, &f.session);
    assert_eq!(live_history.len(), 3);
    assert!(live_history
        .iter()
        .all(|item| item.state != crate::worker_history::WorkerHistoryState::InvalidEvidence));
    assert!(live_history.iter().all(|item| !item.execution_available));
    let confirmation = live_history
        .iter()
        .find(|item| item.kind == crate::worker_history::WorkerHistoryKind::Confirmation)
        .unwrap();
    assert!(confirmation.acknowledgment_recorded);
    assert_eq!(
        confirmation.confirmation.as_ref().unwrap().command_id,
        "confirm-exact-worker"
    );
    let outcome = confirmation.outcome.as_ref().unwrap();
    assert!(outcome.input_written && outcome.provider_accepted && outcome.terminal_recorded);
    assert_eq!(outcome.effects, "unknown");
    assert!(live_history
        .iter()
        .filter_map(|item| item.review.as_ref())
        .all(|view| !view.live && !view.confirm_available && !view.stop_available));
    let restarted = f.service.begin_execution_lifecycle().unwrap();
    let execution_before = value(
        &ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap(),
    )
    .unwrap();
    let admission_before =
        value(&AdmissionService::new(&f.service.store).snapshot().unwrap()).unwrap();
    // A saved tail is not sufficient delivery evidence before the chain scan.
    let before = history_items(&f.service, &restarted);
    assert!(before
        .iter()
        .filter_map(|item| item.outcome.as_ref())
        .all(|outcome| !outcome.input_written && !outcome.provider_accepted));
    let recovery = finish_history_recovery(&f.service, &restarted);
    assert_eq!(recovery.reconciled_worker_histories, 3);
    assert_eq!(
        recovery.phase,
        crate::startup_recovery::RecoveryPhase::NeedsAttention
    );
    let recovered = history_items(&f.service, &restarted);
    assert_eq!(recovered.len(), 3);
    assert!(recovered
        .iter()
        .all(|item| item.state == crate::worker_history::WorkerHistoryState::RecordedOutcome));
    assert!(recovered
        .iter()
        .filter_map(|item| item.outcome.as_ref())
        .all(|outcome| outcome.input_written
            && outcome.provider_accepted
            && outcome.terminal_recorded
            && outcome.effects == "unknown"));
    assert_eq!(
        value(
            &ExecutionAuthority::new(&f.service.store)
                .snapshot()
                .unwrap()
        )
        .unwrap(),
        execution_before
    );
    assert_eq!(
        value(&AdmissionService::new(&f.service.store).snapshot().unwrap()).unwrap(),
        admission_before
    );
    assert_eq!(finish_history_recovery(&f.service, &restarted), recovery);
    let (recipient, included) = delivered_recipient.unwrap();
    let recovered_inbox = f
        .service
        .team_inbox(
            &restarted,
            &crate::team_inbox::RecipientInboxQuery {
                recipient,
                after: None,
                limit: 16,
            },
        )
        .unwrap();
    assert_eq!(recovered_inbox.included_through, included);
    assert_eq!(recovered_inbox.provider_accepted_through, included);
    assert_eq!(recovered_inbox.acknowledged_through, 0);
    assert!(!recovered_inbox.execution_available);
    assert_eq!(
        fs::read_to_string(f._temp.path().join("native-turns"))
            .unwrap()
            .lines()
            .count(),
        1
    );
}

fn history_items(
    service: &CoordinatorService,
    session: &CoreSession,
) -> Vec<crate::worker_history::WorkerHistoryItem> {
    let mut after = None;
    let mut items = vec![];
    for _ in 0..128 {
        let page = service
            .worker_history(
                session,
                &crate::worker_history::WorkerHistoryInput {
                    project_id: None,
                    after,
                    limit: 2,
                },
            )
            .unwrap();
        items.extend(page.items);
        after = page.next_cursor;
        if after.is_none() {
            return items;
        }
    }
    panic!("bounded history did not finish");
}

fn finish_history_recovery(
    service: &CoordinatorService,
    session: &CoreSession,
) -> crate::startup_recovery::StartupRecoveryView {
    for _ in 0..128 {
        let before = service.startup_recovery_status(session).unwrap();
        let command = crate::startup_recovery::RecoveryStepCommand {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: before.revision,
        };
        let result = service.advance_startup_recovery(session, &command).unwrap();
        // Model an acknowledgment lost after the durable transition. Exact
        // retry cannot inspect another source or change native/execution state.
        assert_eq!(
            service.advance_startup_recovery(session, &command).unwrap(),
            result
        );
        if matches!(
            result.phase,
            crate::startup_recovery::RecoveryPhase::Complete
                | crate::startup_recovery::RecoveryPhase::NeedsAttention
        ) {
            return result;
        }
    }
    panic!("bounded history recovery did not finish");
}

#[test]
fn worker_history_bounds_scope_cursor_and_malformed_records_without_controls() {
    let f = Fixture::new();
    assert!(history_items(&f.service, &f.session).is_empty());
    with_ready(&f, |job, workspace| {
        let config = synthetic_configuration(&f, workspace);
        f.service
            .prepare_assignment_worker(
                &f.session,
                &request(&f, job),
                workspace,
                &config,
                &VolumeOperationOptions::default(),
            )
            .unwrap();
    });
    // Schema-valid records still need their original exact command receipts.
    // The first has no receipt; the second replaces an authentic projection.
    let original = history_items(&f.service, &f.session)[0]
        .request
        .clone()
        .unwrap();
    let saved = f
        .service
        .store
        .load_projection(&key(original.job_id))
        .unwrap()
        .unwrap();
    let mut missing: Record = serde_json::from_value(saved.value).unwrap();
    let missing_id = Uuid::new_v4();
    missing.revision = 1;
    missing.command.job_id = missing_id;
    missing.view.job_id = missing_id;
    missing.view.context_hash.clear();
    f.service
        .store
        .commit(
            &key(missing_id),
            0,
            "missing-original-receipt",
            &value(&missing).unwrap(),
            &[],
        )
        .unwrap();
    let mut wrong = missing.clone();
    let wrong_id = Uuid::new_v4();
    wrong.command.job_id = wrong_id;
    wrong.view.job_id = wrong_id;
    wrong.revision = 7;
    f.service
        .store
        .commit(
            &key(wrong_id),
            0,
            "wrong-record-revision",
            &value(&wrong).unwrap(),
            &[],
        )
        .unwrap();
    let unknown = Uuid::new_v4();
    f.service
        .store
        .commit(
            &format!("worker.turn.confirmation.v1:{unknown}"),
            0,
            "malformed-confirmation",
            &serde_json::json!({"arbitrary":"bad"}),
            &[],
        )
        .unwrap();
    let before = value(
        &ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap(),
    )
    .unwrap();
    let items = history_items(&f.service, &f.session);
    assert_eq!(items.len(), 4);
    assert_eq!(
        items
            .iter()
            .filter(|item| item.state == crate::worker_history::WorkerHistoryState::InvalidEvidence)
            .count(),
        3
    );
    let invalid = items
        .iter()
        .find(|item| item.state == crate::worker_history::WorkerHistoryState::InvalidEvidence)
        .unwrap();
    assert!(
        invalid.project_id.is_none()
            && invalid.confirmation.is_none()
            && invalid.sources.is_empty()
    );
    let input = crate::worker_history::WorkerHistoryInput {
        project_id: Some(Uuid::new_v4()),
        after: None,
        limit: 1,
    };
    let filtered = f.service.worker_history(&f.session, &input).unwrap();
    assert!(filtered.items.is_empty() && filtered.next_cursor.is_some());
    let cursor = filtered.next_cursor.unwrap();
    assert!(f
        .service
        .worker_history(
            &f.session,
            &crate::worker_history::WorkerHistoryInput {
                project_id: None,
                after: Some(cursor.clone()),
                limit: 1
            }
        )
        .is_err());
    for limit in [0, 17] {
        assert!(f
            .service
            .worker_history(
                &f.session,
                &crate::worker_history::WorkerHistoryInput {
                    limit,
                    ..input.clone()
                }
            )
            .is_err());
    }
    assert!(f
        .service
        .worker_history(
            &f.session,
            &crate::worker_history::WorkerHistoryInput {
                after: Some("not-json".into()),
                ..input.clone()
            }
        )
        .is_err());
    assert_eq!(
        value(
            &ExecutionAuthority::new(&f.service.store)
                .snapshot()
                .unwrap()
        )
        .unwrap(),
        before
    );
    let restarted = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .worker_history(
            &restarted,
            &crate::worker_history::WorkerHistoryInput {
                after: Some(cursor),
                ..input
            }
        )
        .is_err());
    assert!(f
        .service
        .worker_history(
            &f.session,
            &crate::worker_history::WorkerHistoryInput {
                project_id: None,
                after: None,
                limit: 1
            }
        )
        .is_err());
    let recovery = finish_history_recovery(&f.service, &restarted);
    assert_eq!(recovery.reconciled_worker_histories, 4);
    assert!(recovery.issues.iter().any(
        |issue| issue.code == crate::startup_recovery::RecoveryIssueCode::InvalidWorkerHistory
    ));
}

#[test]
fn worker_history_preserves_interrupted_intent_and_original_identity_without_new_reservation() {
    for stage in ["before-reserve", "after-reserve"] {
        let f = Fixture::new();
        with_ready(&f, |job, workspace| {
            let config = synthetic_configuration(&f, workspace);
            let path = f.database.clone();
            let session = f.session.clone();
            let profile = config.profile_id;
            TEST_HOOK.with(|slot| {
                *slot.borrow_mut() = Some((
                    stage,
                    Box::new(move || {
                        let store = Store::open(path, &KEY).unwrap();
                        let service = CoordinatorService::new(store);
                        // This independent racing connection must authenticate
                        // current admission before making the real revocation.
                        crate::admission::initialization::inspect_current_fixture(
                            &service, &session,
                        );
                        let admission = AdmissionService::new(&service.store);
                        admission
                            .update_setting(
                                &session,
                                "interrupt-before-next-commit",
                                admission.snapshot().unwrap().revision,
                                &Actor::User,
                                crate::admission::AdmissionSetting::RevokeProfile {
                                    profile_id: profile,
                                },
                            )
                            .unwrap();
                    }),
                ))
            });
            let command = request(&f, job);
            assert!(f
                .service
                .prepare_assignment_worker(
                    &f.session,
                    &command,
                    workspace,
                    &config,
                    &VolumeOperationOptions::default()
                )
                .is_err());
            let items = history_items(&f.service, &f.session);
            assert_eq!(items.len(), 1);
            assert_eq!(
                items[0].state,
                crate::worker_history::WorkerHistoryState::Incomplete
            );
            assert_eq!(
                items[0].request_command_id.as_deref(),
                Some(command.command_id.as_str())
            );
            assert_eq!(
                items[0].sources[0].command_id,
                format!("worker-request-{job}-intent")
            );
            assert!(items[0].outcome.is_none());
        });
        let restarted = f.service.begin_execution_lifecycle().unwrap();
        let execution = value(
            &ExecutionAuthority::new(&f.service.store)
                .snapshot()
                .unwrap(),
        )
        .unwrap();
        let original = history_items(&f.service, &restarted);
        assert_eq!(
            original[0].state,
            crate::worker_history::WorkerHistoryState::ReconciliationRequired
        );
        finish_history_recovery(&f.service, &restarted);
        assert_eq!(
            value(
                &ExecutionAuthority::new(&f.service.store)
                    .snapshot()
                    .unwrap()
            )
            .unwrap(),
            execution
        );
        assert_eq!(
            value(&history_items(&f.service, &restarted)).unwrap(),
            value(&original).unwrap()
        );
    }
}

#[test]
fn worker_history_review_without_consent_expires_and_stays_read_only_after_restart() {
    use crate::{
        approval_desktop::ApprovalRegistry,
        worker_turn_desktop::{WorkerTurnRegistry, WorkerTurnWaitOptions},
    };
    let f = Fixture::new();
    with_ready(&f, |job, workspace| {
        let config = synthetic_configuration(&f, workspace);
        let prepared = f
            .service
            .prepare_assignment_worker(
                &f.session,
                &request(&f, job),
                workspace,
                &config,
                &VolumeOperationOptions::default(),
            )
            .unwrap();
        let native = f
            .service
            .prepare_assignment_native_turn(
                &f.session,
                workspace,
                &prepared,
                &config,
                VolumeOperationOptions::default(),
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
        f.service
            .drive_worker_turn(
                &f.session,
                native,
                &WorkerTurnRegistry::default(),
                &ApprovalRegistry::default(),
                WorkerTurnWaitOptions::bounded(
                    std::time::Duration::from_millis(30),
                    std::time::Duration::from_secs(1),
                )
                .unwrap(),
            )
            .unwrap();
    });
    assert!(!f._temp.path().join("native-turns").exists());
    // Synthetic crash boundary: the exact consent intent journal committed,
    // but its companion admission acknowledgment never did. This fixture writes
    // only historical bytes and cannot recreate the expired retained frame.
    let pending = history_items(&f.service, &f.session);
    let review_view = pending
        .iter()
        .find_map(|item| item.review.as_ref())
        .unwrap();
    let raw = f
        .service
        .store
        .load_projection(&format!(
            "worker.turn.review.v1:{}",
            review_view.dispatch_id
        ))
        .unwrap()
        .unwrap();
    let original: crate::worker_turn_desktop::ReviewRecord =
        serde_json::from_value(raw.value).unwrap();
    let confirmation = crate::worker_turn_desktop::ConfirmationRecord {
        revision: 1,
        request: crate::worker_turn_desktop::WorkerTurnConfirmationInput {
            dispatch_id: original.view.dispatch_id,
            expected_revision: 1,
            review_digest: original.view.review_digest.clone(),
            command_id: "original-user-consent-before-interruption".into(),
            acknowledge_charge_exposure: true,
        },
        acknowledgment: crate::admission::DirectedTurnAcknowledgment {
            id: Uuid::new_v4(),
            subject: original.subject.clone(),
            project_id: original.view.project_id,
            profile_id: original.profile_id,
            policy_revision: original.policy_revision,
            request_hash: original.view.frame_digest.clone(),
            expires_at_ms: original.view.expires_at_ms,
            consumed_by: None,
        },
        admission_command_id: format!("worker-turn-ack.{}", original.view.dispatch_id),
        expected_admission_revision: AdmissionService::new(&f.service.store)
            .snapshot()
            .unwrap()
            .revision,
    };
    let confirmation_value = value(&confirmation).unwrap();
    f.service
        .store
        .commit(
            &format!("worker.turn.confirmation.v1:{}", original.view.dispatch_id),
            0,
            &format!("worker-turn-confirm.{}", original.view.dispatch_id),
            &confirmation_value,
            &[NewEvent::new(
                original.view.project_id.to_string(),
                "workerTurnConfirmationPrepared",
                confirmation_value.clone(),
            )],
        )
        .unwrap();
    let session = f.service.begin_execution_lifecycle().unwrap();
    let items = history_items(&f.service, &session);
    assert_eq!(items.len(), 3);
    let consent = items
        .iter()
        .find(|item| item.kind == crate::worker_history::WorkerHistoryKind::Confirmation)
        .unwrap();
    assert_eq!(
        consent.confirmation.as_ref().unwrap().command_id,
        "original-user-consent-before-interruption"
    );
    assert!(!consent.acknowledgment_recorded);
    assert_eq!(consent.issue.as_deref(), Some("missingEvidence"));
    let review = items.iter().find_map(|item| item.review.as_ref()).unwrap();
    assert!(!review.live && !review.confirm_available && !review.stop_available);
    assert!(items
        .iter()
        .all(|item| !item.acknowledgment_recorded && item.outcome.is_none()));
    let state = value(
        &ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap(),
    )
    .unwrap();
    finish_history_recovery(&f.service, &session);
    assert_eq!(
        value(
            &ExecutionAuthority::new(&f.service.store)
                .snapshot()
                .unwrap()
        )
        .unwrap(),
        state
    );
    assert!(!f._temp.path().join("native-turns").exists());
}

fn assert_original_project_owned(store: &Store, primary: &str, command: &str, project: Uuid) {
    let proof = store
        .authenticated_command_projection(primary, command)
        .unwrap()
        .unwrap();
    let owner = codeswitch_storage::InventoryOwnership::project(project.to_string());
    assert_eq!(proof.ownership, owner);
    let original = store
        .load_command_evidence(primary, command)
        .unwrap()
        .unwrap();
    assert_eq!(original.events.len(), 1);
    assert_eq!(
        store.event_ownership(original.events[0].sequence).unwrap(),
        Some(owner)
    );
}
fn assert_worker_request_owned(store: &Store, job: Uuid, command: &str, project: Uuid) {
    for stage in ["intent", "ready"] {
        assert_original_project_owned(store, &key(job), &child(job, stage), project);
    }
    let gate = store.dispatch_guard().unwrap();
    let proof = store
        .authenticated_projection_from_original_primary(
            &gate,
            &key(job),
            &child(job, "intent"),
            &command_key(command),
        )
        .unwrap();
    assert_eq!(
        proof.ownership(),
        &codeswitch_storage::InventoryOwnership::project(project.to_string())
    );
    let original = store
        .authenticated_command_projection(&key(job), &child(job, "intent"))
        .unwrap()
        .unwrap();
    assert_eq!(proof.original().projection, original.projection);
    assert_eq!(proof.original().result, original.result);
    assert_eq!(proof.original().ownership, original.ownership);
}

#[test]
fn legacy_native_worker_setup_receipts_remain_history_without_inventory_adoption() {
    use crate::native_worker::{WorkerSetupRecord, WorkerSetupStage};
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("legacy-setup.db"), &[71; 32]).unwrap();
    let mut record = WorkerSetupRecord {
        revision: 1,
        project_id: Uuid::new_v4(),
        core_instance: Uuid::new_v4(),
        core_generation: 1,
        run_id: Uuid::new_v4(),
        action_id: Uuid::new_v4(),
        dispatch_id: Uuid::new_v4(),
        request_digest: "a".repeat(64),
        launch_digest: "b".repeat(64),
        stage: WorkerSetupStage::Intent,
        frame_digest: None,
        native_session_id: None,
    };
    let key = format!(
        "native.worker.setup.v1:{}:{}",
        record.run_id, record.action_id
    );
    for (revision, stage, event) in [
        (1, "intent", "nativeWorkerSetupPrepared"),
        (2, "ready", "nativeWorkerFramePrepared"),
    ] {
        if revision == 2 {
            record.revision = 2;
            record.stage = WorkerSetupStage::Ready;
            record.frame_digest = Some("c".repeat(64));
            record.native_session_id = Some("historical-session".into());
        }
        store
            .commit_guarded(
                &key,
                revision - 1,
                &format!("native-worker-setup-{stage}.{}", record.dispatch_id),
                &value(&record).unwrap(),
                &[codeswitch_storage::NewEvent::new(
                    record.project_id.to_string(),
                    event,
                    value(&record).unwrap(),
                )],
                &[],
            )
            .unwrap();
    }
    let before: Vec<_> = ["intent", "ready"]
        .into_iter()
        .map(|stage| {
            store
                .load_command_evidence(
                    &key,
                    &format!("native-worker-setup-{stage}.{}", record.dispatch_id),
                )
                .unwrap()
                .unwrap()
        })
        .collect();
    let observed = crate::native_worker::setup_snapshot(&store, record.run_id, record.action_id)
        .unwrap()
        .unwrap();
    assert_eq!(value(&observed).unwrap(), value(&record).unwrap());
    for (stage, original) in ["intent", "ready"].into_iter().zip(before) {
        let command = format!("native-worker-setup-{stage}.{}", record.dispatch_id);
        assert_eq!(
            store
                .load_command_evidence(&key, &command)
                .unwrap()
                .unwrap(),
            original
        );
        assert!(matches!(
            store.authenticated_command_projection(&key, &command),
            Err(codeswitch_storage::Error::IntegrityFailed)
        ));
    }
}
