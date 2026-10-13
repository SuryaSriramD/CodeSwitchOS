//! Durable zero-model managed runtime inspection. It grants no model admission,
//! writer, runtime enrollment, containment proof, or lifecycle release.
use crate::{
    admission::{self, AdmissionRole},
    execution::{self, CoreSession, ExecutionAuthority, PhysicalScope},
    managed_workspace::{ManagedWorkspaceExecution, ManagedWorkspacePreflight, WorkspaceBinding},
    native_worker::WorkerLaunchConfiguration,
    qualification::{QualificationService, QualificationTarget},
    qualification_desktop::{WorkerQualificationBinding, WorkerQualificationRequest},
    service::CoordinatorService,
    workspace_lifecycle::{
        LifecycleKind, LifecyclePermit, LifecycleRequest, LifecycleTarget,
        WorkspaceLifecycleService,
    },
    Error, Result,
};
use codeswitch_providers::{
    connection::{
        inspection::MeasuredExecutable,
        probe::{CodexProbeFacts, CodexProbeProtocol, ProbeRequestKind, ProbeResponseKind},
    },
    qualification::{measure_launch_files, verify_file_identity},
    ProviderKind,
};
use codeswitch_runner::{
    CleanupObservation, ClientPoll, RunnerBinding, RunnerClient, RunnerIoMode, RunnerLaunch,
    RunnerScope, RuntimeProbePurpose, StopReason, StreamObservation,
    RUNTIME_PROBE_PROTOCOL_VERSION,
};
use codeswitch_storage::{
    CommitInventory, DispatchGuard, InventoryResource, InventoryResourceKind, NewEvent,
    ProjectionGuard, Store,
};
use codeswitch_workspace::VolumeOperationOptions;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};
use uuid::Uuid;
use zeroize::Zeroize;

const COVERAGE: &str = "Fixed zero-model Codex account/configuration observations in an exact held managed directory. Configuration is partial; file measurements do not prove executed bytes, credential precedence, billing, effective permissions, startup containment, descendants or effects. No qualification gate or runtime enrollment is granted. Lifecycle uncertainty remains fenced.";
const MAX_REVISIONS: u64 = 64;

/// Trusted core selection; deliberately no Deserialize/renderer endpoint.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareRuntimeProbe {
    pub command_id: String,
    pub probe_id: Uuid,
    pub expected_job_revision: u64,
    pub target: QualificationTarget,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeProbeBinding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explicit_authorization: Option<crate::managed_runtime_probe::ExplicitProbeAuthorization>,
    pub job: WorkerQualificationBinding,
    pub connection: crate::execution::ConnectionBinding,
    pub profile_id: Uuid,
    pub policy_revision: u64,
    pub workspace: WorkspaceBinding,
    pub physical_scope: PhysicalScope,
    pub volume_id: Uuid,
    pub volume_uuid: String,
    pub snapshot_id: String,
    pub capture_digest: String,
    pub runtime: MeasuredExecutable,
    pub helper: MeasuredExecutable,
    pub launch_digest: String,
    pub protocol_digest: String,
    pub app_version: String,
    pub timeout_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RuntimeProbePhase {
    Intent,
    LaunchClaimed,
    Started,
    Stopping,
    Observed,
    Uncertain,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProbeWriteReceipt {
    pub kind: ProbeRequestKind,
    pub bytes: usize,
    pub digest: String,
    pub control_sequence: Option<u64>,
    pub written_sequence: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProbeTerminal {
    pub reason: StopReason,
    pub process_id: Option<u32>,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub cleanup: CleanupObservation,
    pub stream: Option<StreamObservation>,
    pub descendant_quiescence_verified: bool,
    pub workspace_reconciled: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeProbeRecord {
    pub revision: u64,
    pub probe_id: Uuid,
    pub command_id: String,
    pub last_command: String,
    pub request_digest: String,
    pub binding: RuntimeProbeBinding,
    pub runner: RunnerBinding,
    pub lifecycle_id: Option<Uuid>,
    pub phase: RuntimeProbePhase,
    pub process_id: Option<u32>,
    pub writes: Vec<ProbeWriteReceipt>,
    pub responses: Vec<ProbeResponseKind>,
    pub close_input_control: Option<u64>,
    pub input_closed_sequence: Option<u64>,
    pub stdout_bytes: u64,
    pub stderr_bytes: u64,
    pub facts: Option<CodexProbeFacts>,
    pub files_remeasured_equal: bool,
    pub terminal: Option<ProbeTerminal>,
    pub fault: Option<RuntimeProbeFault>,
    pub execution_available: bool,
    pub coverage: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RuntimeProbeFault {
    AuthorityChanged,
    FilesChanged,
    ProtocolRejected,
    TransportFailed,
    DeadlineExpired,
    StopRequested,
    PersistenceFailed,
    IncompleteTerminal,
    AccountChanged,
}

pub struct RuntimeProbePreparation<'a, 'w> {
    pub record: RuntimeProbeRecord,
    pub owner: Option<RuntimeProbeOwner<'a, 'w>>,
}
/// The original live owner only. No Clone, Deserialize or constructor from history.
/// Dropping RunnerClient stops the private helper; its durable lifecycle fence remains.
pub struct RuntimeProbeOwner<'a, 'w> {
    coordinator: &'a CoordinatorService,
    session: &'a CoreSession,
    workspace: ManagedWorkspaceExecution<'w>,
    options: VolumeOperationOptions,
    launch: WorkerLaunchConfiguration,
    lifecycle: LifecyclePermit<'a>,
    runner: Option<RunnerClient>,
    protocol: Option<CodexProbeProtocol>,
    staged: RuntimeProbeRecord,
    persisted_revision: u64,
    persisted: RuntimeProbeRecord,
    pending_commit: Option<RuntimeProbeRecord>,
    deadline: Instant,
    finish_deadline: Option<Instant>,
    fenced: bool,
    terminal_seen: bool,
}
impl CoordinatorService {
    pub fn runtime_probe_history(&self, probe_id: Uuid) -> Result<Option<RuntimeProbeRecord>> {
        history(&self.store, probe_id)
    }
    pub fn prepare_runtime_probe<'a, 'w>(
        &'a self,
        session: &'a CoreSession,
        request: &PrepareRuntimeProbe,
        workspace: &'w ManagedWorkspaceExecution<'_>,
        launch: WorkerLaunchConfiguration,
        options: VolumeOperationOptions,
    ) -> Result<RuntimeProbePreparation<'a, 'w>> {
        self.prepare_runtime_probe_authorized(session, request, workspace, launch, options, None)
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare_runtime_probe_authorized<'a, 'w>(
        &'a self,
        session: &'a CoreSession,
        request: &PrepareRuntimeProbe,
        workspace: &'w ManagedWorkspaceExecution<'_>,
        launch: WorkerLaunchConfiguration,
        options: VolumeOperationOptions,
        authorization: Option<crate::managed_runtime_probe::ExplicitProbeAuthorization>,
    ) -> Result<RuntimeProbePreparation<'a, 'w>> {
        validate_command(&request.command_id)?;
        current_core(&self.store, session)?;
        crate::qualification::validate_target(&request.target, &launch)?;
        validate_launch(&request.target, &launch)?;
        if request.probe_id.is_nil()
            || request.expected_job_revision == 0
            || launch.command.working_directory != workspace.root()
        {
            return Err(invalid());
        }
        let request_digest = digest(&(
            request,
            admission::launch_command_digest(&launch.command, &launch.policy)?,
            launch.profile.digest(),
            &launch.helper_path,
            &launch.app_version,
            launch.handshake_timeout.as_millis(),
        ))?;
        let request_digest = match &authorization {
            Some(binding) => digest(&("explicitRuntimeProbeV1", request_digest, binding))?,
            None => request_digest,
        };
        if let Some(record) = history(&self.store, request.probe_id)? {
            if record.request_digest != request_digest || record.command_id != request.command_id {
                return Err(invalid());
            }
            current_core(&self.store, session)?;
            return Ok(RuntimeProbePreparation {
                record,
                owner: None,
            });
        }
        let job_request = WorkerQualificationRequest {
            job_id: request.target.job_id,
            expected_job_revision: request.expected_job_revision,
            after: None,
            limit: 1,
        };
        let job = self.qualification_job_binding(session, &job_request)?;
        self.assignment_workspaces()
            .validate_owner(session, job.job_id)?;
        if job.project_id != request.target.project_id || job.provider != ProviderKind::Codex {
            return Err(invalid());
        }
        let files = measure_launch_files(&launch.command.program, &launch.helper_path)
            .map_err(|_| denied("Runtime probe files could not be measured"))?;
        let binding = RuntimeProbeBinding {
            explicit_authorization: authorization,
            job,
            connection: request.target.connection.clone(),
            profile_id: request.target.profile_id,
            policy_revision: request.target.policy_revision,
            workspace: workspace.binding().clone(),
            physical_scope: PhysicalScope::observe(workspace.root())?,
            volume_id: workspace.volume_id(),
            volume_uuid: workspace.volume_uuid().into(),
            snapshot_id: workspace.snapshot_id().into(),
            capture_digest: workspace.capture_digest().into(),
            runtime: files.runtime().clone(),
            helper: files.helper().clone(),
            launch_digest: admission::launch_command_digest(&launch.command, &launch.policy)?,
            protocol_digest: launch.profile.digest(),
            app_version: launch.app_version.clone(),
            timeout_ms: launch.policy.max_runtime_ms,
        };
        let preflight = workspace.preflight(&options)?;
        let guards = authority(self, session, &binding, workspace, &preflight, &options)?;
        let runner = RunnerBinding {
            core_instance: session.instance(),
            core_generation: session.generation(),
            run_id: Uuid::nil(),
            action_id: Uuid::nil(),
            dispatch_id: Uuid::nil(),
            runner_instance: Uuid::new_v4(),
            scope: RunnerScope::RuntimeProbe {
                probe_id: request.probe_id,
                purpose: RuntimeProbePurpose::CodexAccountConfigurationV1,
            },
            authority_digest: digest(&binding)?,
        };
        let record = RuntimeProbeRecord {
            revision: 1,
            probe_id: request.probe_id,
            command_id: request.command_id.clone(),
            last_command: request.command_id.clone(),
            request_digest,
            binding,
            runner,
            lifecycle_id: None,
            phase: RuntimeProbePhase::Intent,
            process_id: None,
            writes: vec![],
            responses: vec![],
            close_input_control: None,
            input_closed_sequence: None,
            stdout_bytes: 0,
            stderr_bytes: 0,
            facts: None,
            files_remeasured_equal: false,
            terminal: None,
            fault: None,
            execution_available: false,
            coverage: COVERAGE.into(),
        };
        let inventory = record_inventory(&record)?;
        let result = self.store.commit_with_inventory(
            &key(record.probe_id),
            0,
            &record.command_id,
            &value(&record)?,
            &[event(&record)?],
            &[],
            &guards,
            &inventory,
        );
        let fresh = result.as_ref().is_ok_and(|r| !r.duplicate);
        if !fresh {
            if let Some(saved) = history(&self.store, record.probe_id)? {
                if saved.request_digest == record.request_digest {
                    return Ok(RuntimeProbePreparation {
                        record: saved,
                        owner: None,
                    });
                }
            }
            result.map_err(persist)?;
            return Err(invalid());
        }
        // Persisted intent precedes the independent lifecycle fence and any launch.
        // A failure here leaves history only; no retry can re-mint this owner.
        let lifecycle_service = WorkspaceLifecycleService::new(&self.store);
        let lifecycle = lifecycle_service.begin(
            session,
            &LifecycleRequest {
                command_id: format!("runtime-probe-fence-{}", record.probe_id),
                expected_revision: lifecycle_service.snapshot()?.revision,
                target: LifecycleTarget::Workspace {
                    workspace_id: record.binding.job.workspace_id,
                },
                kind: LifecycleKind::RuntimeProbe,
                operation_digest: digest(&record)?,
            },
        )?;
        let protocol = CodexProbeProtocol::new(
            workspace.root(),
            &launch.app_version,
            launch.profile.runtime_version(),
        )
        .map_err(|_| invalid())?;
        let deadline = Instant::now() + Duration::from_millis(record.binding.timeout_ms);
        let mut owner = RuntimeProbeOwner {
            coordinator: self,
            session,
            workspace: workspace.reborrow(),
            options,
            launch,
            lifecycle,
            runner: None,
            protocol: Some(protocol),
            persisted_revision: 1,
            persisted: record.clone(),
            pending_commit: None,
            staged: record,
            deadline,
            finish_deadline: None,
            fenced: false,
            terminal_seen: false,
        };
        owner.staged.lifecycle_id = Some(owner.lifecycle.operation_id());
        owner.save_current()?;
        Ok(RuntimeProbePreparation {
            record: owner.persisted.clone(),
            owner: Some(owner),
        })
    }
}
impl RuntimeProbeOwner<'_, '_> {
    pub fn terminal_observed(&self) -> bool {
        self.terminal_seen
    }
    pub fn has_pending_persistence(&self) -> bool {
        self.pending_commit.is_some() || self.staged != self.persisted
    }
    pub fn record(&self) -> &RuntimeProbeRecord {
        &self.persisted
    }
    pub fn start(&mut self) -> Result<()> {
        if self.fenced || self.runner.is_some() || self.staged.phase != RuntimeProbePhase::Intent {
            return Err(invalid());
        }
        let result = self.start_inner();
        if result.is_err() {
            self.fence(RuntimeProbeFault::AuthorityChanged);
        }
        result
    }
    fn start_inner(&mut self) -> Result<()> {
        self.lifecycle.start_runtime_probe()?;
        self.staged.phase = RuntimeProbePhase::LaunchClaimed;
        self.save_current()?;
        let preflight = self.workspace.preflight(&self.options)?;
        let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
        self.current(&preflight)?;
        let runner = RunnerClient::launch_anchored(
            &self.launch.helper_path,
            RunnerLaunch {
                protocol_version: RUNTIME_PROBE_PROTOCOL_VERSION,
                binding: self.staged.runner.clone(),
                command: self.launch.command.clone(),
                policy: self.launch.policy.clone(),
            },
            self.workspace.directory_fd(),
        )
        .map_err(|_| denied("Runtime probe managed helper could not launch"))?;
        self.runner = Some(runner);
        Ok(())
    }
    /// One bounded, nonblocking owner step. Authority is checked before polling
    /// because RunnerClient services its private control pipe while polling.
    pub fn poll(&mut self) -> Result<&RuntimeProbeRecord> {
        if self.pending_commit.is_some() {
            self.save_current()?;
        }
        if self.terminal_seen {
            self.save_current()?;
            return Ok(&self.persisted);
        }
        if self.runner.is_none() {
            return Err(invalid());
        }
        if Instant::now() >= self.deadline {
            self.fence(RuntimeProbeFault::DeadlineExpired);
        }
        if self.options.cancellation.is_cancelled() {
            self.fence(RuntimeProbeFault::StopRequested);
        }
        if self.finish_deadline.is_some_and(|d| Instant::now() >= d) {
            self.fence(RuntimeProbeFault::DeadlineExpired);
        }
        if self.fenced {
            self.poll_stopping()?;
            return Ok(&self.persisted);
        }
        let result = self.poll_current();
        if result.is_err() {
            self.fence(RuntimeProbeFault::AuthorityChanged);
        }
        result?;
        Ok(&self.persisted)
    }
    fn poll_current(&mut self) -> Result<()> {
        let preflight = self.workspace.preflight(&self.options)?;
        let store = &self.coordinator.store;
        let gate = store.dispatch_guard().map_err(persist)?;
        self.current(&preflight)?;
        let observed = self
            .runner
            .as_mut()
            .ok_or_else(invalid)?
            .poll(Duration::ZERO);
        drop(gate);
        match observed {
            Ok(item) => {
                self.observe(item)?;
                if self.staged.phase == RuntimeProbePhase::Observed {
                    let equal = measure_launch_files(
                        &self.staged.binding.runtime.path,
                        &self.staged.binding.helper.path,
                    )
                    .is_ok_and(|files| {
                        files.runtime() == &self.staged.binding.runtime
                            && files.helper() == &self.staged.binding.helper
                    });
                    if equal {
                        self.staged.files_remeasured_equal = true;
                    } else {
                        self.staged.facts = None;
                        self.fence(RuntimeProbeFault::FilesChanged);
                    }
                }
            }
            Err(_) => {
                self.fence(RuntimeProbeFault::TransportFailed);
                self.terminal_seen = true;
            }
        }
        if self.should_commit_progress() {
            self.save_current()?;
        }
        if self.fenced || self.terminal_seen || self.staged.process_id.is_none() {
            return Ok(());
        }
        // A new short gate for each fixed frame; response processing and native
        // workspace preflight never hold the dispatch gate.
        if let Some(frame) = self
            .protocol
            .as_mut()
            .ok_or_else(invalid)?
            .next_frame()
            .map_err(|_| invalid())?
        {
            self.staged.writes.push(ProbeWriteReceipt {
                kind: frame.kind(),
                bytes: frame.bytes().len(),
                digest: hash(frame.bytes()),
                control_sequence: None,
                written_sequence: None,
            });
            self.save_current()?; // exact outbound intent is durable before writing
            let preflight = self.workspace.preflight(&self.options)?;
            let gate = store.dispatch_guard().map_err(persist)?;
            let guards = self.current(&preflight)?;
            let sequence = self
                .runner
                .as_mut()
                .ok_or_else(invalid)?
                .write_input(frame.bytes())
                .map_err(|_| denied("Runtime probe fixed frame could not be written"))?;
            self.staged
                .writes
                .last_mut()
                .ok_or_else(invalid)?
                .control_sequence = Some(sequence);
            self.save_with_gate(&gate, &guards)?;
        } else if self
            .protocol
            .as_ref()
            .is_some_and(CodexProbeProtocol::responses_complete)
            && self.staged.close_input_control.is_none()
        {
            self.staged.phase = RuntimeProbePhase::Stopping;
            self.save_current()?;
            let preflight = self.workspace.preflight(&self.options)?;
            let gate = store.dispatch_guard().map_err(persist)?;
            let guards = self.current(&preflight)?;
            self.staged.close_input_control = Some(
                self.runner
                    .as_mut()
                    .ok_or_else(invalid)?
                    .close_input()
                    .map_err(|_| invalid())?,
            );
            self.finish_deadline = Some(Instant::now() + Duration::from_secs(1));
            self.save_with_gate(&gate, &guards)?;
        }
        Ok(())
    }
    fn observe(&mut self, item: ClientPoll) -> Result<()> {
        match item {
            ClientPoll::Pending => {}
            ClientPoll::Started { process_id } => {
                self.staged.process_id = Some(process_id);
                if !self.fenced {
                    self.staged.phase = RuntimeProbePhase::Started;
                }
            }
            ClientPoll::Output {
                stream, mut bytes, ..
            } => {
                let protocol = self.protocol.as_mut().ok_or_else(invalid)?;
                let result = match stream {
                    codeswitch_runner::OutputStream::Stdout => {
                        self.staged.stdout_bytes += bytes.len() as u64;
                        protocol.accept_stdout(&bytes)
                    }
                    codeswitch_runner::OutputStream::Stderr => {
                        self.staged.stderr_bytes += bytes.len() as u64;
                        protocol.accept_stderr(bytes.len()).map(|_| vec![])
                    }
                };
                bytes.fill(0);
                match result {
                    Ok(responses) => self.staged.responses.extend(responses),
                    Err(_) => self.fence(RuntimeProbeFault::ProtocolRejected),
                }
            }
            ClientPoll::InputWritten {
                sequence,
                control_sequence,
                byte_count,
            } => {
                let entry = self
                    .staged
                    .writes
                    .iter_mut()
                    .find(|w| w.control_sequence == Some(control_sequence))
                    .ok_or_else(invalid)?;
                if entry.bytes != byte_count || entry.written_sequence.is_some() {
                    return Err(invalid());
                }
                entry.written_sequence = Some(sequence);
            }
            ClientPoll::InputClosed {
                sequence,
                control_sequence,
            } => {
                if self.staged.close_input_control != Some(control_sequence)
                    || self.staged.input_closed_sequence.is_some()
                {
                    return Err(invalid());
                }
                self.staged.input_closed_sequence = Some(sequence);
            }
            ClientPoll::Terminal(mut terminal) => {
                self.terminal_seen = true;
                terminal.output.stdout_base64.zeroize();
                terminal.output.stderr_base64.zeroize();
                let valid = terminal.binding.as_ref() == Some(&self.staged.runner)
                    && terminal.exit_code == Some(0)
                    && terminal.signal.is_none()
                    && terminal.reason == StopReason::ProcessExited
                    && terminal
                        .stream
                        .as_ref()
                        .is_some_and(|s| s.complete && s.input_closed)
                    && self.staged.writes.len() == 5
                    && self
                        .staged
                        .writes
                        .iter()
                        .all(|w| w.written_sequence.is_some())
                    && self.staged.input_closed_sequence.is_some();
                self.staged.terminal = Some(ProbeTerminal {
                    reason: terminal.reason,
                    process_id: terminal.process_id,
                    exit_code: terminal.exit_code,
                    signal: terminal.signal,
                    cleanup: terminal.cleanup,
                    stream: terminal.stream,
                    descendant_quiescence_verified: false,
                    workspace_reconciled: false,
                });
                if valid && !self.fenced {
                    match self.protocol.take().ok_or_else(invalid)?.finish() {
                        Ok(facts)
                            if facts.account_fingerprint
                                == Some(
                                    self.staged.binding.connection.account_fingerprint.clone(),
                                ) =>
                        {
                            self.staged.facts = Some(facts);
                            self.staged.phase = RuntimeProbePhase::Observed;
                        }
                        Ok(_) => self.fence(RuntimeProbeFault::AccountChanged),
                        Err(_) => self.fence(RuntimeProbeFault::ProtocolRejected),
                    }
                } else {
                    self.fence(RuntimeProbeFault::IncompleteTerminal);
                }
            }
        }
        Ok(())
    }
    /// Stop needs no positive execution authority. It cannot send provider frames.
    pub fn stop(&mut self) -> Result<&RuntimeProbeRecord> {
        if self.terminal_seen {
            self.save_current()?;
            return Ok(&self.persisted);
        }
        self.fence(RuntimeProbeFault::StopRequested);
        self.save_current()?;
        Ok(&self.persisted)
    }
    fn fence(&mut self, fault: RuntimeProbeFault) {
        self.staged.fault.get_or_insert(fault);
        self.fenced = true;
        self.staged.phase = RuntimeProbePhase::Uncertain;
        if let Some(runner) = self.runner.as_mut() {
            let _ = runner.cancel();
        }
    }
    fn poll_stopping(&mut self) -> Result<()> {
        match self
            .runner
            .as_mut()
            .ok_or_else(invalid)?
            .poll(Duration::ZERO)
        {
            Ok(item) => {
                let _ = self.observe(item);
            }
            Err(_) => {
                self.terminal_seen = true;
            }
        }
        // Changed core cannot persist new observations. The durable intent and
        // fence still truthfully retain uncertainty; no stale authority is restored.
        if self.should_commit_progress() {
            self.save_current()?;
        }
        Ok(())
    }
    fn should_commit_progress(&self) -> bool {
        if self.terminal_seen
            || self.pending_commit.is_some()
            || self
                .staged
                .stdout_bytes
                .saturating_sub(self.persisted.stdout_bytes)
                >= 16 * 1024
            || self
                .staged
                .stderr_bytes
                .saturating_sub(self.persisted.stderr_bytes)
                >= 16 * 1024
        {
            return true;
        }
        let mut compared = self.staged.clone();
        compared.stdout_bytes = self.persisted.stdout_bytes;
        compared.stderr_bytes = self.persisted.stderr_bytes;
        compared != self.persisted
    }
    fn current(
        &self,
        preflight: &ManagedWorkspacePreflight<'_, '_>,
    ) -> Result<Vec<ProjectionGuard>> {
        if Instant::now() >= self.deadline {
            return Err(denied("Runtime probe deadline expired"));
        }
        let mut guards = authority(
            self.coordinator,
            self.session,
            &self.staged.binding,
            &self.workspace,
            preflight,
            &self.options,
        )?;
        if self.staged.phase != RuntimeProbePhase::Intent {
            guards.extend(self.lifecycle.runtime_probe_guards()?);
        }
        unique_guards(guards)
    }
    fn save_current(&mut self) -> Result<()> {
        let store = &self.coordinator.store;
        let gate = store.dispatch_guard().map_err(persist)?;
        // Persistence of historical observations requires only the originating
        // current core; it cannot authorize a future process write or release.
        let guards = vec![current_core(store, self.session)?];
        self.save_with_gate(&gate, &guards)?;
        drop(gate);
        if self.terminal_seen {
            let _ = self
                .lifecycle
                .finish_runtime_probe_uncertain(&digest(&self.staged)?);
        }
        Ok(())
    }
    fn save_with_gate(
        &mut self,
        gate: &DispatchGuard<'_>,
        guards: &[ProjectionGuard],
    ) -> Result<()> {
        let store = &self.coordinator.store;
        // At most one retained failed commit and one subsequent state change.
        // Stop/terminal updates never replace the exact payload of an uncertain
        // earlier transaction, even if its successful acknowledgment was lost.
        for _ in 0..2 {
            if self.pending_commit.is_none() {
                let saved = history(store, self.staged.probe_id)?.ok_or_else(invalid)?;
                if saved != self.persisted {
                    return Err(invalid());
                }
                let mut comparison = self.staged.clone();
                comparison.revision = saved.revision;
                comparison.last_command = saved.last_command.clone();
                if comparison == saved {
                    return Ok(());
                }
                if self.persisted_revision >= MAX_REVISIONS {
                    return Err(invalid());
                }
                comparison.revision = self.persisted_revision + 1;
                comparison.last_command = format!(
                    "runtime-probe-{}-{}",
                    comparison.probe_id, comparison.revision
                );
                self.pending_commit = Some(comparison);
            }
            let pending = self.pending_commit.as_ref().ok_or_else(invalid)?;
            let encoded = value(pending)?;
            let inventory = record_inventory(pending)?;
            let result = store.commit_with_inventory_with_dispatch(
                gate,
                &key(pending.probe_id),
                self.persisted_revision,
                &pending.last_command,
                &encoded,
                &[event(pending)?],
                &[],
                guards,
                &inventory,
            );
            #[cfg(test)]
            if lose_transition_reply() {
                return Err(denied("Injected unavailable commit acknowledgment"));
            }
            if result.is_err()
                && store
                    .load_command_projection(&key(pending.probe_id), &pending.last_command)
                    .map_err(persist)?
                    != Some(encoded)
            {
                return Err(persist(result.err().unwrap()));
            }
            let saved = history(store, pending.probe_id)?.ok_or_else(invalid)?;
            if saved != *pending {
                return Err(invalid());
            }
            self.persisted = self.pending_commit.take().ok_or_else(invalid)?;
            self.persisted_revision = self.persisted.revision;
            self.staged.revision = self.persisted.revision;
            self.staged.last_command = self.persisted.last_command.clone();
        }
        Ok(())
    }
}
fn authority(
    coordinator: &CoordinatorService,
    session: &CoreSession,
    binding: &RuntimeProbeBinding,
    workspace: &ManagedWorkspaceExecution<'_>,
    preflight: &ManagedWorkspacePreflight<'_, '_>,
    options: &VolumeOperationOptions,
) -> Result<Vec<ProjectionGuard>> {
    let current = coordinator.qualification_job_binding(
        session,
        &WorkerQualificationRequest {
            job_id: binding.job.job_id,
            expected_job_revision: binding.job.job_revision,
            after: None,
            limit: 1,
        },
    )?;
    if current != binding.job
        || binding.workspace.workspace_id != binding.job.workspace_id
        || binding.workspace.project_id != binding.job.project_id.to_string()
        || binding.workspace.assignment_id.as_deref()
            != Some(binding.job.assignment_id.to_string().as_str())
        || workspace.binding() != &binding.workspace
        || workspace.volume_id() != binding.volume_id
        || workspace.volume_uuid() != binding.volume_uuid
        || workspace.snapshot_id() != binding.snapshot_id
        || workspace.capture_digest() != binding.capture_digest
        || !workspace.belongs_to_store(&coordinator.store)
    {
        return Err(invalid());
    }
    coordinator
        .assignment_workspaces()
        .validate_owner(session, current.job_id)?;
    verify_file_identity(&binding.runtime)
        .and_then(|_| verify_file_identity(&binding.helper))
        .map_err(|_| denied("Runtime probe measured files changed"))?;
    let lifecycle = WorkspaceLifecycleService::new(&coordinator.store).snapshot()?;
    let allocation = lifecycle
        .allocations
        .get(&binding.workspace.workspace_id)
        .ok_or_else(invalid)?;
    if allocation.binding != binding.workspace
        || allocation.workspace_scope != binding.physical_scope
        || allocation.volume_id != binding.volume_id
        || allocation.volume_uuid != binding.volume_uuid
        || allocation.snapshot_id != binding.snapshot_id
        || allocation.capture_digest != binding.capture_digest
    {
        return Err(invalid());
    }
    let mut guards = if binding.explicit_authorization.is_some() {
        crate::managed_runtime_probe::current_authorization(coordinator, session, binding)?
    } else {
        QualificationService::new(&coordinator.store).current_binding(
            &binding.connection,
            binding.job.project_id,
            binding.policy_revision,
            binding.profile_id,
        )?
    };
    guards.extend(workspace.verify_scope_current(
        preflight,
        &coordinator.store,
        &binding.workspace,
        &binding.physical_scope,
        options,
    )?);
    let job = coordinator
        .assignment_workspaces()
        .get(session, current.job_id)?;
    guards.extend(coordinator.selected_plan_bounded(&job.request.selection)?.1);
    guards.push(ProjectionGuard {
        key: crate::plans::projection_key(current.team_id),
        expected_revision: current.team_revision,
    });
    guards.push(ProjectionGuard {
        key: format!("workspace.preparation.v1.{}", current.job_id),
        expected_revision: current.job_revision,
    });
    guards.push(ProjectionGuard {
        key: crate::workspace_lifecycle::KEY.into(),
        expected_revision: lifecycle.revision,
    });
    guards.push(current_core(&coordinator.store, session)?);
    unique_guards(guards)
}
fn validate_launch(target: &QualificationTarget, launch: &WorkerLaunchConfiguration) -> Result<()> {
    if target.role != AdmissionRole::Worker
        || target.connection.provider != ProviderKind::Codex
        || launch.profile.provider() != ProviderKind::Codex
        || launch.policy.io_mode != RunnerIoMode::Duplex
        || launch.policy.max_runtime_ms > 10_000
        || launch.policy.max_runtime_ms < 100
        || launch.policy.max_output_bytes > 64 * 1024
        || launch.command.arguments != ["app-server", "--stdio", "-c", "analytics.enabled=false"]
        || launch.command.environment.keys().any(|name| {
            ![
                "HOME",
                "PATH",
                "USER",
                "LOGNAME",
                "TMPDIR",
                "LANG",
                "LC_ALL",
                "CODEX_HOME",
                "CODEX_API_KEY",
                "CODEX_ACCESS_TOKEN",
                "OPENAI_API_KEY",
                "OPENAI_BASE_URL",
                "OPENAI_ORG_ID",
                "OPENAI_PROJECT_ID",
            ]
            .contains(&name.as_str())
        })
    {
        return Err(denied(
            "Unsupported runtime probe launch; only the fixed Codex status invocation is supported",
        ));
    }
    Ok(())
}
fn history(store: &Store, id: Uuid) -> Result<Option<RuntimeProbeRecord>> {
    if id.is_nil() {
        return Err(invalid());
    }
    let Some(saved) = store.load_projection(&key(id)).map_err(persist)? else {
        return Ok(None);
    };
    let record: RuntimeProbeRecord =
        serde_json::from_value(saved.value.clone()).map_err(persist)?;
    if record.probe_id != id
        || record.revision != saved.revision
        || record.revision == 0
        || record.revision > MAX_REVISIONS
        || record.writes.len() > 5
        || record.responses.len() > 4
        || record.execution_available
        || record.coverage != COVERAGE
        || record.runner.authority_digest != digest(&record.binding)?
        || record.runner.scope
            != (RunnerScope::RuntimeProbe {
                probe_id: id,
                purpose: RuntimeProbePurpose::CodexAccountConfigurationV1,
            })
        || !record.runner.run_id.is_nil()
        || !record.runner.action_id.is_nil()
        || !record.runner.dispatch_id.is_nil()
    {
        return Err(invalid());
    }
    for command in [&record.command_id, &record.last_command] {
        let proof = store
            .load_command_evidence(&key(id), command)
            .map_err(persist)?
            .ok_or_else(invalid)?;
        let proof_record: RuntimeProbeRecord =
            serde_json::from_value(proof.projection.clone()).map_err(persist)?;
        if proof.events.len() != 1
            || proof.events[0].kind != "runtimeProbeObserved"
            || proof.events[0].project_id != record.binding.job.project_id.to_string()
            || proof.events[0].payload != proof.projection
            || proof_record.binding != record.binding
            || proof_record.runner != record.runner
            || proof_record.request_digest != record.request_digest
            || proof_record.command_id != record.command_id
            || proof_record.probe_id != id
            || proof.result.revision != proof_record.revision
            || (command == &record.command_id
                && (proof_record.revision != 1 || proof_record.phase != RuntimeProbePhase::Intent))
            || (command == &record.last_command && proof.projection != saved.value)
        {
            return Err(invalid());
        }
    }
    Ok(Some(record))
}
fn current_core(store: &Store, session: &CoreSession) -> Result<ProjectionGuard> {
    let state = ExecutionAuthority::new(store).snapshot()?;
    if state.core_instance != Some(session.instance())
        || state.core_generation != session.generation()
    {
        return Err(denied("Runtime probe core is fenced"));
    }
    Ok(ProjectionGuard {
        key: execution::KEY.into(),
        expected_revision: state.revision,
    })
}
fn unique_guards(guards: Vec<ProjectionGuard>) -> Result<Vec<ProjectionGuard>> {
    let mut result: Vec<ProjectionGuard> = vec![];
    for guard in guards {
        if let Some(old) = result.iter().find(|g| g.key == guard.key) {
            if old.expected_revision != guard.expected_revision {
                return Err(invalid());
            }
        } else {
            result.push(guard);
        }
    }
    Ok(result)
}
fn event(record: &RuntimeProbeRecord) -> Result<NewEvent> {
    Ok(NewEvent::new(
        record.binding.job.project_id.to_string(),
        "runtimeProbeObserved",
        value(record)?,
    ))
}
fn key(id: Uuid) -> String {
    format!("runtime.probe.v1.{id}")
}
fn value(v: &impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(v).map_err(persist)
}
fn digest(v: &impl Serialize) -> Result<String> {
    Ok(hash(&serde_json::to_vec(v).map_err(persist)?))
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn validate_command(s: &str) -> Result<()> {
    if s.is_empty() || s.len() > 128 || s.chars().any(char::is_control) {
        Err(invalid())
    } else {
        Ok(())
    }
}
fn persist(e: impl std::fmt::Display) -> Error {
    Error::Persistence(e.to_string())
}
fn invalid() -> Error {
    denied("Runtime probe binding or original receipt is invalid")
}
fn denied(message: &str) -> Error {
    Error::Permission(message.into())
}

#[cfg(test)]
thread_local! { static LOSE_TRANSITION_REPLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
#[cfg(test)]
fn lose_transition_reply() -> bool {
    LOSE_TRANSITION_REPLY.with(|c| c.replace(false))
}

// Logical native references only. These existing record keys contain no file
// paths and do not establish physical reachability, deletion or probe authority.
pub(crate) fn probe_inventory(
    project: Uuid,
    workspace: Uuid,
    volume: Option<Uuid>,
) -> Result<CommitInventory> {
    if project.is_nil() || workspace.is_nil() || volume.is_some_and(|id| id.is_nil()) {
        return Err(invalid());
    }
    let mut inventory = CommitInventory::project(&project.to_string(), 1);
    let mut resources = vec![InventoryResource {
        kind: InventoryResourceKind::ManagedResource,
        identity: format!("workspace.managed.repository.v1:{workspace}"),
        bytes: None,
    }];
    if let Some(volume) = volume {
        resources.push(InventoryResource {
            kind: InventoryResourceKind::ManagedResource,
            identity: format!("workspace.storage.volume.v1:{volume}"),
            bytes: None,
        });
    }
    inventory.primary.resources = resources.clone();
    inventory.command.resources = resources.clone();
    inventory.events[0].resources = resources;
    Ok(inventory)
}
fn record_inventory(record: &RuntimeProbeRecord) -> Result<CommitInventory> {
    let binding = &record.binding;
    if binding.workspace.project_id != binding.job.project_id.to_string()
        || binding.workspace.workspace_id != binding.job.workspace_id
    {
        return Err(invalid());
    }
    probe_inventory(
        binding.job.project_id,
        binding.workspace.workspace_id,
        Some(binding.volume_id),
    )
}

#[cfg(test)]
#[path = "runtime_probe_tests.rs"]
pub(crate) mod tests;
