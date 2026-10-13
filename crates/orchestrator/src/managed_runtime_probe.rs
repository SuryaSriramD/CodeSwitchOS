//! Explicit probe-only desktop intent. This ledger is never an admission policy,
//! qualified profile, spending acknowledgment or reconstructible native owner.
use crate::{
    admission::{self, AdmissionRole},
    connections::{self, ConnectionStatus},
    execution::{self, ConnectionBinding, CoreSession, ExecutionAuthority},
    managed_workspace::ManagedWorkspaceExecution,
    native_worker::WorkerLaunchConfiguration,
    qualification::QualificationTarget,
    qualification_desktop::{WorkerQualificationBinding, WorkerQualificationRequest},
    runtime_evidence::{InspectionState, RuntimeInspectionHistoryInput},
    runtime_probe::{
        PrepareRuntimeProbe, RuntimeProbeBinding, RuntimeProbePreparation, RuntimeProbeRecord,
    },
    service::CoordinatorService,
    Error, Result,
};
use codeswitch_providers::{
    connection::{inspection::MeasuredExecutable, probe::fixed_codex_probe_spec},
    qualification::measure_launch_files,
    session::{SessionAccess, SessionProfile},
    ConnectionAuthMode, ProviderKind,
};
use codeswitch_runner::{RunnerCommand, RunnerIoMode, RunnerPolicy};
use codeswitch_storage::{NewEvent, ProjectionGuard, ProjectionUpdate};
use codeswitch_workspace::VolumeOperationOptions;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, path::Path, time::Duration};
use uuid::Uuid;

const PURPOSE: &str = "fixedCodexAccountConfigurationV1";
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartManagedRuntimeProbeRequest {
    pub command_id: Uuid,
    pub probe_id: Uuid,
    pub job_id: Uuid,
    pub expected_job_revision: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StopManagedRuntimeProbeRequest {
    pub command_id: Uuid,
    pub probe_id: Uuid,
    pub job_id: Uuid,
}
/// Correlation with original authenticated intent, never a stand-alone permit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExplicitProbeAuthorization {
    pub probe_id: Uuid,
    pub command_id: Uuid,
    pub permission_digest: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Authorization {
    revision: u64,
    request: StartManagedRuntimeProbeRequest,
    core_instance: Uuid,
    core_generation: u64,
    job: WorkerQualificationBinding,
    connection: ConnectionBinding,
    inspection_command_id: Uuid,
    inspection_digest: String,
    runtime: MeasuredExecutable,
    helper: MeasuredExecutable,
    launch_digest: String,
    protocol_digest: String,
    app_version: String,
    purpose: String,
    allows_model: bool,
    stop_command: Option<Uuid>,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedRuntimeProbeHistory {
    pub request: StartManagedRuntimeProbeRequest,
    pub binding: WorkerQualificationBinding,
    pub authorization_revision: u64,
    pub originating_core: Uuid,
    pub originating_generation: u64,
    pub stop_requested: bool,
    pub stop_command_id: Option<Uuid>,
    pub record: Option<ManagedProbeObservation>,
    pub execution_available: bool,
    pub history_only: bool,
}
/// Bounded presentation only: native paths, launch metadata and environment
/// are excluded. Counts describe authenticated receipts, not comprehension.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedProbeObservation {
    pub revision: u64,
    pub probe_id: Uuid,
    pub phase: crate::runtime_probe::RuntimeProbePhase,
    pub lifecycle_id: Option<Uuid>,
    pub process_id: Option<u32>,
    pub frame_count: usize,
    pub written_frames: usize,
    pub response_count: usize,
    pub stdout_bytes: u64,
    pub stderr_bytes: u64,
    pub facts: Option<codeswitch_providers::connection::probe::CodexProbeFacts>,
    pub files_remeasured_equal: bool,
    pub terminal: Option<crate::runtime_probe::ProbeTerminal>,
    pub fault: Option<crate::runtime_probe::RuntimeProbeFault>,
    pub execution_available: bool,
}
impl From<RuntimeProbeRecord> for ManagedProbeObservation {
    fn from(r: RuntimeProbeRecord) -> Self {
        Self {
            revision: r.revision,
            probe_id: r.probe_id,
            phase: r.phase,
            lifecycle_id: r.lifecycle_id,
            process_id: r.process_id,
            frame_count: r.writes.len(),
            written_frames: r
                .writes
                .iter()
                .filter(|w| w.written_sequence.is_some())
                .count(),
            response_count: r.responses.len(),
            stdout_bytes: r.stdout_bytes,
            stderr_bytes: r.stderr_bytes,
            facts: r.facts,
            files_remeasured_equal: r.files_remeasured_equal,
            terminal: r.terminal,
            fault: r.fault,
            execution_available: false,
        }
    }
}
pub enum ManagedRuntimeProbePreparation {
    Existing(Box<ManagedRuntimeProbeHistory>),
    Start(Box<PreparedManagedRuntimeProbe>),
}
/// Only fresh acknowledged explicit intent constructs this non-serializable
/// selection. It still needs the original live managed directory to prepare.
pub struct PreparedManagedRuntimeProbe {
    authorization: Authorization,
    launch: WorkerLaunchConfiguration,
}
impl PreparedManagedRuntimeProbe {
    pub fn request(&self) -> &StartManagedRuntimeProbeRequest {
        &self.authorization.request
    }
    pub fn prepare<'a, 'w>(
        self,
        service: &'a CoordinatorService,
        session: &'a CoreSession,
        workspace: &'w ManagedWorkspaceExecution<'_>,
        options: VolumeOperationOptions,
    ) -> Result<RuntimeProbePreparation<'a, 'w>> {
        let auth = reference(&self.authorization)?;
        let request = PrepareRuntimeProbe {
            command_id: format!(
                "managed-runtime-probe-{}",
                self.authorization.request.command_id
            ),
            probe_id: self.authorization.request.probe_id,
            expected_job_revision: self.authorization.job.job_revision,
            target: QualificationTarget {
                id: self.authorization.request.command_id,
                // Purpose-specific protocol identity, never registered as a model profile.
                profile_id: self.authorization.request.probe_id,
                job_id: self.authorization.job.job_id,
                project_id: self.authorization.job.project_id,
                policy_revision: 1,
                connection: self.authorization.connection,
                role: AdmissionRole::Worker,
                enabled_surfaces: BTreeSet::new(),
                valid_for_ms: 10_000,
            },
        };
        service.prepare_runtime_probe_authorized(
            session,
            &request,
            workspace,
            self.launch,
            options,
            Some(auth),
        )
    }
}
impl CoordinatorService {
    /// Distinguishes a known replaced core from temporary storage failure.
    /// This observation is never an execution permit.
    pub fn managed_runtime_probe_owner_current(&self, session: &CoreSession) -> Result<bool> {
        let state = ExecutionAuthority::new(&self.store).snapshot()?;
        Ok(state.core_instance == Some(session.instance())
            && state.core_generation == session.generation())
    }
    /// No native provider calls. Authenticated installation data only selects a
    /// candidate; exact current files and launch are freshly measured below.
    pub fn prepare_managed_runtime_probe(
        &self,
        session: &CoreSession,
        request: &StartManagedRuntimeProbeRequest,
        helper: &Path,
        app_version: &str,
    ) -> Result<ManagedRuntimeProbePreparation> {
        validate_request(request)?;
        core(self, session)?;
        if let Some(existing) = read(self, request.probe_id)? {
            if existing.request != *request {
                return Err(invalid());
            }
            return Ok(ManagedRuntimeProbePreparation::Existing(Box::new(history(
                self, &existing,
            )?)));
        }
        let job = self.qualification_job_binding(
            session,
            &WorkerQualificationRequest {
                job_id: request.job_id,
                expected_job_revision: request.expected_job_revision,
                after: None,
                limit: 1,
            },
        )?;
        self.assignment_workspaces()
            .validate_owner(session, job.job_id)?;
        if job.provider != ProviderKind::Codex {
            return Err(invalid());
        }
        let inspection = self
            .runtime_evidence()
            .history(
                session,
                &RuntimeInspectionHistoryInput {
                    before_sequence: None,
                    limit: 1,
                },
            )?
            .items
            .into_iter()
            .next()
            .ok_or_else(invalid)?;
        if inspection.state != InspectionState::Completed {
            return Err(invalid());
        }
        let report = inspection.report.ok_or_else(invalid)?;
        if report.provider != ProviderKind::Codex
            || report.connection.auth_mode != ConnectionAuthMode::Subscription
        {
            return Err(invalid());
        }
        let registry = self.connections()?;
        let connected = registry
            .connections
            .iter()
            .find(|c| {
                c.provider == ProviderKind::Codex
                    && c.status == ConnectionStatus::Connected
                    && c.auth_mode == ConnectionAuthMode::Subscription
            })
            .ok_or_else(invalid)?;
        if Some(connected.account_fingerprint.clone()) != report.connection.account_fingerprint
            || connected.version != report.runtime_version
        {
            return Err(invalid());
        }
        let lifecycle =
            crate::workspace_lifecycle::WorkspaceLifecycleService::new(&self.store).snapshot()?;
        let allocation = lifecycle
            .allocations
            .get(&job.workspace_id)
            .ok_or_else(invalid)?;
        let cwd = allocation.workspace_scope.canonical_path.clone();
        let spec = fixed_codex_probe_spec(report.executable.path.clone(), cwd.clone())
            .map_err(|_| invalid())?;
        let command = RunnerCommand {
            program: spec.program,
            arguments: spec
                .args
                .into_iter()
                .map(|s| s.into_string().map_err(|_| invalid()))
                .collect::<Result<_>>()?,
            working_directory: cwd.clone(),
            environment: spec
                .environment
                .into_iter()
                .map(|(k, v)| {
                    Ok((
                        k.into_string().map_err(|_| invalid())?,
                        v.into_string().map_err(|_| invalid())?,
                    ))
                })
                .collect::<Result<_>>()?,
        };
        let policy = RunnerPolicy {
            heartbeat_timeout_ms: 1000,
            max_runtime_ms: 10_000,
            stop_grace_ms: 250,
            max_output_bytes: 64 * 1024,
            io_mode: RunnerIoMode::Duplex,
        };
        let configuration_digest = admission::launch_command_digest(&command, &policy)?;
        let connection = ConnectionBinding {
            id: connected.id.parse().map_err(|_| invalid())?,
            generation: connected.generation,
            provider: ProviderKind::Codex,
            account_fingerprint: connected.account_fingerprint.clone(),
            runtime_version: connected.version.clone(),
            configuration_digest: configuration_digest.clone(),
        };
        let launch = WorkerLaunchConfiguration {
            helper_path: helper.into(),
            command,
            policy,
            profile: SessionProfile::new(
                ProviderKind::Codex,
                connected.version.clone(),
                configuration_digest,
                cwd,
                "fixed-zero-model-observation".into(),
                SessionAccess::ReadOnly,
            )
            .map_err(|_| invalid())?,
            app_version: app_version.into(),
            client_message_id: Uuid::nil(),
            handshake_timeout: Duration::from_secs(3),
        };
        let files = measure_launch_files(&launch.command.program, helper).map_err(|_| invalid())?;
        if files.runtime() != &report.executable {
            return Err(invalid());
        }
        let auth = Authorization {
            revision: 1,
            request: request.clone(),
            core_instance: session.instance(),
            core_generation: session.generation(),
            job,
            connection,
            inspection_command_id: inspection.command_id,
            inspection_digest: report.inspection_digest,
            runtime: files.runtime().clone(),
            helper: files.helper().clone(),
            launch_digest: admission::launch_command_digest(&launch.command, &launch.policy)?,
            protocol_digest: launch.profile.digest(),
            app_version: launch.app_version.clone(),
            purpose: PURPOSE.into(),
            allows_model: false,
            stop_command: None,
        };
        let mut guards = current_record(self, session, &auth)?;
        guards.push(ProjectionGuard {
            key: crate::workspace_lifecycle::KEY.into(),
            expected_revision: lifecycle.revision,
        });
        let index = serde_json::json!({"probeId":request.probe_id,"jobId":request.job_id});
        let mut inventory = crate::runtime_probe::probe_inventory(
            auth.job.project_id,
            auth.job.workspace_id,
            None,
        )?;
        inventory
            .companions
            .insert(job_key(request.job_id), inventory.primary.clone());
        let result = self.store.commit_with_inventory(
            &key(request.probe_id),
            0,
            &request.command_id.to_string(),
            &value(&auth)?,
            &[event(&auth)?],
            &[ProjectionUpdate {
                key: job_key(request.job_id),
                expected_revision: 0,
                value: index,
            }],
            &guards,
            &inventory,
        );
        let fresh = result.as_ref().is_ok_and(|r| !r.duplicate);
        #[cfg(test)]
        let fresh = fresh && !LOSE_PREPARATION_REPLY.with(|flag| flag.replace(false));
        if !fresh {
            if let Some(existing) = read(self, request.probe_id)? {
                if existing.request == *request {
                    return Ok(ManagedRuntimeProbePreparation::Existing(Box::new(history(
                        self, &existing,
                    )?)));
                }
            }
            return Err(invalid());
        }
        Ok(ManagedRuntimeProbePreparation::Start(Box::new(
            PreparedManagedRuntimeProbe {
                authorization: auth,
                launch,
            },
        )))
    }
    /// Read-only absence proof for an explicit same-ID retry before any intent.
    /// A saved authorization OR job index makes the request non-retryable, even
    /// if the companion was damaged. No owner or authorization is reconstructed.
    pub fn managed_runtime_probe_absent(
        &self,
        session: &CoreSession,
        request: &StartManagedRuntimeProbeRequest,
    ) -> Result<bool> {
        validate_request(request)?;
        let _dispatch = self.store.dispatch_guard().map_err(persist)?;
        core(self, session)?;
        // Immutable command receipts survive damaged/missing projections.
        // A command collision or orphaned lower-level probe also denies retry.
        let low_key = format!("runtime.probe.v1.{}", request.probe_id);
        let receipt_absent = self
            .store
            .load_command_projection(&key(request.probe_id), &request.command_id.to_string())
            .map_err(persist)?
            .is_none()
            && self
                .store
                .load_command_projection(
                    &low_key,
                    &format!("managed-runtime-probe-{}", request.command_id),
                )
                .map_err(persist)?
                .is_none()
            && self
                .store
                .load_projection(&low_key)
                .map_err(persist)?
                .is_none();
        let absent = receipt_absent
            && self
                .store
                .load_projection(&key(request.probe_id))
                .map_err(persist)?
                .is_none()
            && self
                .store
                .load_projection(&job_key(request.job_id))
                .map_err(persist)?
                .is_none();
        core(self, session)?;
        Ok(absent)
    }
    /// Exact saved identity only. Reading never reconstructs an owner or queues work.
    pub fn managed_runtime_probe_history(
        &self,
        session: &CoreSession,
        job_id: Uuid,
    ) -> Result<Option<ManagedRuntimeProbeHistory>> {
        core(self, session)?;
        let Some(index) = self
            .store
            .load_projection(&job_key(job_id))
            .map_err(persist)?
        else {
            return Ok(None);
        };
        let probe_id: Uuid =
            serde_json::from_value(index.value["probeId"].clone()).map_err(persist)?;
        let auth = read(self, probe_id)?.ok_or_else(invalid)?;
        if index.revision != 1
            || auth.request.job_id != job_id
            || index.value != serde_json::json!({"probeId":probe_id,"jobId":job_id})
        {
            return Err(invalid());
        }
        // The original authenticated authorization names this exact job/probe.
        // Its producer commits this deterministic revision-one index in the
        // same transaction; companion projections have no separate command row.
        let result = history(self, &auth)?;
        core(self, session)?;
        Ok(Some(result))
    }
    pub fn stop_managed_runtime_probe(
        &self,
        session: &CoreSession,
        request: &StopManagedRuntimeProbeRequest,
    ) -> Result<ManagedRuntimeProbeHistory> {
        if [request.command_id, request.probe_id, request.job_id]
            .iter()
            .any(Uuid::is_nil)
        {
            return Err(invalid());
        }
        let guard = core(self, session)?;
        let mut auth = read(self, request.probe_id)?.ok_or_else(invalid)?;
        if auth.core_instance != session.instance() || auth.core_generation != session.generation()
        {
            return Err(invalid());
        }
        if auth.request.job_id != request.job_id || auth.request.command_id == request.command_id {
            return Err(invalid());
        }
        if auth.stop_command.is_none() {
            auth.revision = 2;
            auth.stop_command = Some(request.command_id);
            let inventory = crate::runtime_probe::probe_inventory(
                auth.job.project_id,
                auth.job.workspace_id,
                None,
            )?;
            let committed = self.store.commit_with_inventory(
                &key(request.probe_id),
                1,
                &request.command_id.to_string(),
                &value(&auth)?,
                &[event(&auth)?],
                &[],
                &[guard],
                &inventory,
            );
            let saved = read(self, request.probe_id)?.ok_or_else(invalid)?;
            if saved.stop_command != Some(request.command_id) {
                committed.map_err(persist)?;
                return Err(invalid());
            }
            auth = saved;
        }
        core(self, session)?;
        history(self, &auth)
    }
}
pub(crate) fn current_authorization(
    service: &CoordinatorService,
    session: &CoreSession,
    binding: &RuntimeProbeBinding,
) -> Result<Vec<ProjectionGuard>> {
    let token = binding
        .explicit_authorization
        .as_ref()
        .ok_or_else(invalid)?;
    let auth = read(service, token.probe_id)?.ok_or_else(invalid)?;
    if &reference(&auth)? != token
        || auth.job != binding.job
        || auth.connection != binding.connection
        || auth.runtime != binding.runtime
        || auth.helper != binding.helper
        || auth.launch_digest != binding.launch_digest
        || auth.protocol_digest != binding.protocol_digest
        || auth.app_version != binding.app_version
        || binding.timeout_ms != 10_000
        || binding.profile_id != auth.request.probe_id
        || binding.policy_revision != 1
    {
        return Err(invalid());
    }
    current_record(service, session, &auth)
}
fn current_record(
    service: &CoordinatorService,
    session: &CoreSession,
    auth: &Authorization,
) -> Result<Vec<ProjectionGuard>> {
    if auth.core_instance != session.instance()
        || auth.core_generation != session.generation()
        || auth.stop_command.is_some()
    {
        return Err(invalid());
    }
    let job = service.qualification_job_binding(
        session,
        &WorkerQualificationRequest {
            job_id: auth.job.job_id,
            expected_job_revision: auth.job.job_revision,
            after: None,
            limit: 1,
        },
    )?;
    if job != auth.job {
        return Err(invalid());
    }
    service
        .assignment_workspaces()
        .validate_owner(session, job.job_id)?;
    let registry = service.connections()?;
    if !registry.connections.iter().any(|c| {
        c.id == auth.connection.id.to_string()
            && c.generation == auth.connection.generation
            && c.provider == ProviderKind::Codex
            && c.status == ConnectionStatus::Connected
            && c.auth_mode == ConnectionAuthMode::Subscription
            && c.account_fingerprint == auth.connection.account_fingerprint
            && c.version == auth.connection.runtime_version
    }) {
        return Err(invalid());
    }
    let saved = service
        .store
        .load_projection(&key(auth.request.probe_id))
        .map_err(persist)?;
    if saved
        .as_ref()
        .is_some_and(|p| p.revision != auth.revision || p.value != value(auth).unwrap_or_default())
    {
        return Err(invalid());
    }
    let record = service.assignment_workspaces().get(session, job.job_id)?;
    let mut guards = service.selected_plan_bounded(&record.request.selection)?.1;
    guards.extend([
        core(service, session)?,
        ProjectionGuard {
            key: connections::KEY.into(),
            expected_revision: registry.revision,
        },
        ProjectionGuard {
            key: crate::plans::projection_key(job.team_id),
            expected_revision: job.team_revision,
        },
        ProjectionGuard {
            key: format!("workspace.preparation.v1.{}", job.job_id),
            expected_revision: job.job_revision,
        },
    ]);
    if saved.is_some() {
        guards.push(ProjectionGuard {
            key: key(auth.request.probe_id),
            expected_revision: auth.revision,
        });
    }
    Ok(guards)
}
fn read(service: &CoordinatorService, id: Uuid) -> Result<Option<Authorization>> {
    let Some(saved) = service.store.load_projection(&key(id)).map_err(persist)? else {
        return Ok(None);
    };
    let auth: Authorization = serde_json::from_value(saved.value.clone()).map_err(persist)?;
    validate_request(&auth.request)?;
    if auth.request.probe_id != id
        || auth.revision != saved.revision
        || auth.revision != if auth.stop_command.is_some() { 2 } else { 1 }
        || auth.purpose != PURPOSE
        || auth.allows_model
    {
        return Err(invalid());
    }
    let mut initial = auth.clone();
    initial.revision = 1;
    initial.stop_command = None;
    for record in [&initial, &auth] {
        let command = record
            .stop_command
            .unwrap_or(record.request.command_id)
            .to_string();
        let evidence = service
            .store
            .load_command_evidence(&key(id), &command)
            .map_err(persist)?
            .ok_or_else(invalid)?;
        let expected = event(record)?;
        if evidence.projection != value(record)?
            || evidence.result.revision != record.revision
            || evidence.events.len() != 1
            || evidence.events[0].payload != expected.payload
            || evidence.events[0].kind != expected.kind
            || evidence.events[0].project_id != expected.project_id
        {
            return Err(invalid());
        }
    }
    Ok(Some(auth))
}
fn history(
    service: &CoordinatorService,
    auth: &Authorization,
) -> Result<ManagedRuntimeProbeHistory> {
    let record = service.runtime_probe_history(auth.request.probe_id)?;
    if record.as_ref().is_some_and(|r| {
        r.binding.explicit_authorization.as_ref() != reference(auth).ok().as_ref()
            || r.binding.job != auth.job
    }) {
        return Err(invalid());
    }
    Ok(ManagedRuntimeProbeHistory {
        request: auth.request.clone(),
        binding: auth.job.clone(),
        authorization_revision: auth.revision,
        originating_core: auth.core_instance,
        originating_generation: auth.core_generation,
        stop_requested: auth.stop_command.is_some(),
        stop_command_id: auth.stop_command,
        record: record.map(ManagedProbeObservation::from),
        execution_available: false,
        history_only: true,
    })
}
fn reference(auth: &Authorization) -> Result<ExplicitProbeAuthorization> {
    let mut original = auth.clone();
    original.revision = 1;
    original.stop_command = None;
    Ok(ExplicitProbeAuthorization {
        probe_id: auth.request.probe_id,
        command_id: auth.request.command_id,
        permission_digest: format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&original).map_err(persist)?)
        ),
    })
}
fn core(service: &CoordinatorService, session: &CoreSession) -> Result<ProjectionGuard> {
    let s = ExecutionAuthority::new(&service.store).snapshot()?;
    if s.core_instance != Some(session.instance()) || s.core_generation != session.generation() {
        return Err(invalid());
    }
    Ok(ProjectionGuard {
        key: execution::KEY.into(),
        expected_revision: s.revision,
    })
}
fn event(auth: &Authorization) -> Result<NewEvent> {
    Ok(NewEvent::new(
        auth.job.project_id.to_string(),
        if auth.stop_command.is_some() {
            "managedRuntimeProbeStopped"
        } else {
            "managedRuntimeProbeAuthorized"
        },
        value(auth)?,
    ))
}
fn validate_request(r: &StartManagedRuntimeProbeRequest) -> Result<()> {
    if [r.command_id, r.probe_id, r.job_id]
        .iter()
        .any(Uuid::is_nil)
        || r.expected_job_revision == 0
    {
        Err(invalid())
    } else {
        Ok(())
    }
}
fn key(id: Uuid) -> String {
    format!("managed.runtime.probe.v1.{id}")
}
fn job_key(id: Uuid) -> String {
    format!("managed.runtime.probe.job.v1.{id}")
}
fn value(v: &impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(v).map_err(persist)
}
fn invalid() -> Error {
    Error::Permission("Explicit managed runtime probe is unavailable for this exact fresh workspace, account, inspection or intent.".into())
}
fn persist(e: impl std::fmt::Display) -> Error {
    Error::Persistence(e.to_string())
}

#[cfg(test)]
thread_local! {static LOSE_PREPARATION_REPLY: std::cell::Cell<bool> = const {std::cell::Cell::new(false)};}
#[cfg(test)]
#[path = "managed_runtime_probe_tests.rs"]
mod tests;
