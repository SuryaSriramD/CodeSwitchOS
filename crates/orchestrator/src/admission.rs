//! Atomic inference admission and single-use transport submission.
//! All inputs are trusted-core Rust APIs, never renderer/provider authority.
//! Qualification records still require actual native evidence; none are enrolled
//! by the desktop today. Transport submission is not provider acceptance.
use crate::{
    connections,
    context_delivery::{self, ContextDeliveryService, ContextDeliveryState},
    execution::*,
    managed_workspace::{
        ManagedWorkspaceExecution, ManagedWorkspacePreflight, WorkspaceBinding, WorkspaceKind,
    },
    plans::PlanRegistry,
    Error, Result,
};
use codeswitch_providers::session::{
    OutboundFrame, OutboundOperation, SessionAccess, SessionProfile, TurnBinding,
};
use codeswitch_providers::{
    admit_inference, AuthenticationMode, BillingEvidence, ChargeExposure, ConnectionAuthMode,
    InferenceMode, InferenceRequest, TurnAcknowledgment,
};
use codeswitch_runner::{
    RunnerCommand, RunnerLaunch, RunnerPolicy, RunnerScope, MAX_CONTROL_FRAME_BYTES,
};
use codeswitch_storage::{
    CommitInventory, DispatchGuard, InventoryAttribution, InventoryOwnership, NewEvent,
    ProjectionGuard, Store,
};
use codeswitch_workspace::VolumeOperationOptions;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub(crate) const KEY: &str = "execution.admission.v1";
#[path = "conversation_admission.rs"]
pub mod conversation;
#[path = "admission_initialization.rs"]
pub mod initialization;
#[path = "reviewer_admission.rs"]
pub mod reviewer;
#[path = "supervisor_read_tools.rs"]
pub mod supervisor_read_tools;
#[path = "worker_context_reads.rs"]
pub mod worker_context_reads;
const MAX_INPUT_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AdmissionRole {
    Worker,
    Supervisor,
    LearningReview,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum AdmissionSubject {
    Conversation {
        run_id: Uuid,
        action_id: Uuid,
        generation: u64,
        purpose: conversation::ConversationPurpose,
    },
    Worker {
        run_id: Uuid,
        action_id: Uuid,
        generation: u64,
    },
    Supervisor {
        run_id: Uuid,
        action_id: Uuid,
        generation: u64,
    },
}

impl AdmissionSubject {
    pub fn run_id(&self) -> Uuid {
        match self {
            Self::Worker { run_id, .. }
            | Self::Supervisor { run_id, .. }
            | Self::Conversation { run_id, .. } => *run_id,
        }
    }
    pub fn action_id(&self) -> Uuid {
        match self {
            Self::Worker { action_id, .. }
            | Self::Supervisor { action_id, .. }
            | Self::Conversation { action_id, .. } => *action_id,
        }
    }
    pub fn generation(&self) -> u64 {
        match self {
            Self::Worker { generation, .. }
            | Self::Supervisor { generation, .. }
            | Self::Conversation { generation, .. } => *generation,
        }
    }
    fn role(&self) -> AdmissionRole {
        match self {
            Self::Worker { .. } | Self::Conversation { .. } => AdmissionRole::Worker,
            Self::Supervisor { .. } => AdmissionRole::Supervisor,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectAdmissionPolicy {
    pub project_id: Uuid,
    pub revision: u64,
    pub allowed_profiles: BTreeSet<Uuid>,
    pub allow_unattended: bool,
    pub max_active_attempts: u32,
    /// Count of admitted attempts, not a currency guarantee. Unknown attempts
    /// remain counted and active until actual reconciliation closes their run.
    pub max_total_attempts: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountAttemptLimit {
    pub connection_id: Uuid,
    pub max_active_attempts: u32,
    pub max_total_attempts: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeExecutionProfile {
    pub id: Uuid,
    pub connection: ConnectionBinding,
    pub role: AdmissionRole,
    pub profile_hash: String,
    pub charge_exposure: ChargeExposure,
    pub expires_at_ms: u64,
    pub credential_precedence_evidence: Uuid,
    pub containment_evidence: Uuid,
    pub runtime_profile_evidence: Uuid,
    pub revoked: bool,
}

/// Construct after qualified native observations for this exact connection,
/// configuration and role. No public deserialization or UI enrollment endpoint.
/// Evidence IDs are references; this service does not manufacture their facts.
#[derive(Debug, Serialize)]
pub struct NativeProfileObservation {
    profile: NativeExecutionProfile,
    working_directory: PhysicalScope,
    workspace_write: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    launch_command_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    qualification: Option<crate::qualification::QualificationReference>,
}
impl NativeProfileObservation {
    pub(crate) fn with_qualification(
        mut self,
        reference: crate::qualification::QualificationReference,
    ) -> Self {
        self.qualification = Some(reference);
        self
    }
    pub fn observed(profile: NativeExecutionProfile, protocol: &SessionProfile) -> Result<Self> {
        if profile.profile_hash != protocol.digest()
            || profile.connection.provider != protocol.provider()
            || profile.connection.runtime_version != protocol.runtime_version()
            || profile.connection.configuration_digest != protocol.configuration_digest()
            || (matches!(
                profile.role,
                AdmissionRole::Supervisor | AdmissionRole::LearningReview
            ) && protocol.access() != SessionAccess::ReadOnly)
        {
            return Err(denied(
                "Qualified observation does not match the exact native protocol configuration",
            ));
        }
        let working_directory = PhysicalScope::observe(protocol.cwd())?;
        if working_directory.canonical_path != protocol.cwd() {
            return Err(denied(
                "The protocol must use the observed canonical working directory",
            ));
        }
        Ok(Self {
            profile,
            working_directory,
            workspace_write: protocol.access() == SessionAccess::WorkspaceWrite,
            launch_command_digest: None,
            qualification: None,
        })
    }
    /// Correlate the complete explicit native command/environment and watchdog
    /// policy to an observed profile. This pins configuration, not executable
    /// contents, live credential precedence, containment or provider behavior.
    pub fn observed_launch(
        profile: NativeExecutionProfile,
        protocol: &SessionProfile,
        command: &RunnerCommand,
        policy: &RunnerPolicy,
    ) -> Result<Self> {
        if command.working_directory != protocol.cwd() {
            return Err(denied(
                "Observed launch and protocol working directories differ",
            ));
        }
        let digest = launch_command_digest(command, policy)?;
        let mut observed = Self::observed(profile, protocol)?;
        observed.launch_command_digest = Some(digest);
        Ok(observed)
    }
}

/// Persisted observation data, never an execution capability. The selected
/// protocol's directory and access mode must also match at each admission.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegisteredExecutionProfile {
    pub profile: NativeExecutionProfile,
    pub working_directory: PhysicalScope,
    pub workspace_write: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_command_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qualification: Option<crate::qualification::QualificationReference>,
}
impl std::ops::Deref for RegisteredExecutionProfile {
    type Target = NativeExecutionProfile;
    fn deref(&self) -> &Self::Target {
        &self.profile
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerSlot {
    pub team_id: Uuid,
    pub assignment_id: Uuid,
    pub worker_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DirectedTurnAcknowledgment {
    pub id: Uuid,
    pub subject: AdmissionSubject,
    pub project_id: Uuid,
    pub profile_id: Uuid,
    pub policy_revision: u64,
    pub request_hash: String,
    pub expires_at_ms: u64,
    pub consumed_by: Option<Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AdmissionState {
    Reserved,
    Claimed,
    Reconciled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdmittedAttempt {
    pub dispatch_id: Uuid,
    pub subject: AdmissionSubject,
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub profile_id: Uuid,
    pub profile_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_command_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_policy: Option<crate::runtime_policy::PolicyBinding>,
    pub connection: ConnectionBinding,
    pub policy_revision: u64,
    pub request_hash: String,
    pub request_bytes: usize,
    pub context_hash: String,
    pub input_hash: String,
    /// A digest is durable evidence only; loading it never recreates a permit.
    pub intent_digest: String,
    pub worker_slot: Option<WorkerSlot>,
    /// Durable identity/revision evidence, never a replacement for the borrowed handle.
    #[serde(default)]
    pub managed_workspace: Option<ManagedWorkspaceAdmission>,
    pub runner_instance: Uuid,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub mode: InferenceMode,
    pub acknowledged_by: Option<Uuid>,
    pub state: AdmissionState,
    pub request_digest: String,
    /// Atomic trigger association, never a replacement for fresh admission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supervisor_trigger: Option<crate::supervisor_triggers::SupervisorTriggerAdmission>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdmissionSnapshot {
    pub revision: u64,
    #[serde(default)]
    pub last_command_digest: String,
    pub policies: BTreeMap<Uuid, ProjectAdmissionPolicy>,
    pub account_limits: BTreeMap<Uuid, AccountAttemptLimit>,
    pub profiles: BTreeMap<Uuid, RegisteredExecutionProfile>,
    pub acknowledgments: BTreeMap<Uuid, DirectedTurnAcknowledgment>,
    pub attempts: BTreeMap<Uuid, AdmittedAttempt>,
    /// Account/project totals only. Exact reviewer originals live in bounded
    /// job records; reconnect cannot move their historical account attribution.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub reviewer_capacity: BTreeMap<String, reviewer::ReviewerCapacity>,
}

/// User-only settings/acknowledgments. The broker supplies the actor; supervisor
/// commands cannot invoke these operations. Inputs are never deserialized.
#[derive(Debug, Serialize)]
pub enum AdmissionSetting {
    SetProjectPolicy(ProjectAdmissionPolicy),
    SetAccountLimit(AccountAttemptLimit),
    Acknowledge(DirectedTurnAcknowledgment),
    RevokeProfile { profile_id: Uuid },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdmitRequest {
    pub command_id: String,
    pub expected_revision: u64,
    pub subject: AdmissionSubject,
    pub profile_id: Uuid,
    pub dispatch_id: Uuid,
    pub mode: InferenceMode,
    pub acknowledgment_id: Option<Uuid>,
}

/// Non-Clone, private-field, single-use capability. Never returned on duplicate
/// admission or reconstructed from durable receipts. It is consumed at submission.
pub struct DispatchPermit {
    dispatch_id: Uuid,
    core_instance: Uuid,
    core_generation: u64,
    request_digest: String,
    supervisor_trigger: Option<crate::supervisor_triggers::SupervisorTriggerAdmission>,
}
pub struct AdmissionReceipt {
    pub record: AdmittedAttempt,
    pub duplicate: bool,
    pub permit: Option<DispatchPermit>,
}
/// Exact protocol input/correlation to construct a provider frame. This is not
/// admission; the completed typed frame must subsequently pass `admit`.
pub struct PreparedTurnContext {
    pub binding: TurnBinding,
    pub input: String,
    pub profile_hash: String,
}

pub struct AdmissionService<'a> {
    store: &'a Store,
    runtime_policy_trust: crate::runtime_policy::NativePolicyTrust,
}
/// Historical managed-workspace evidence. Deserializing it grants no capability.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManagedWorkspaceAdmission {
    pub binding: WorkspaceBinding,
    pub volume_id: Uuid,
    pub volume_uuid: String,
    pub snapshot_id: String,
    pub capture_digest: String,
    pub guards: [ProjectionGuard; 3],
}

/// Core-only worker authority that retains the live prepared workspace/mount
/// borrow and its bounded verification options through claim, writes and
/// reconciliation. A pathname or serialized record cannot construct this type.
/// The caller must retain it until the active runner has been reconciled.
pub struct ManagedWorkerAdmission<'store, 'workspace> {
    service: AdmissionService<'store>,
    workspace: ManagedWorkspaceExecution<'workspace>,
    options: VolumeOperationOptions,
}

#[derive(Clone, Copy)]
enum DispatchPhase {
    Prepared,
    Reserved(Uuid),
    Claimed(Uuid),
}
impl DispatchPhase {
    fn dispatch_id(self) -> Option<Uuid> {
        match self {
            Self::Prepared => None,
            Self::Reserved(id) | Self::Claimed(id) => Some(id),
        }
    }
    fn permits_context(self, state: ContextDeliveryState, dispatch_id: Option<Uuid>) -> bool {
        match state {
            ContextDeliveryState::Queued => dispatch_id.is_none(),
            ContextDeliveryState::Included
            | ContextDeliveryState::ProviderAccepted
            | ContextDeliveryState::Acknowledged => {
                matches!(self, Self::Claimed(_)) && dispatch_id == self.dispatch_id()
            }
        }
    }
}
impl<'store, 'workspace> ManagedWorkerAdmission<'store, 'workspace> {
    pub fn workspace(&self) -> &ManagedWorkspaceExecution<'workspace> {
        &self.workspace
    }
    pub(crate) fn store(&self) -> &Store {
        self.service.store
    }
    /// Check exact launch configuration before inference admission. A matching
    /// digest is configuration correlation, not new native qualification. This
    /// does not launch, admit, claim, or provide a transport write capability.
    pub fn verify_launch(
        &self,
        session: &CoreSession,
        request: &AdmitRequest,
        launch: &RunnerLaunch,
    ) -> Result<()> {
        launch.validate().map_err(persistence)?;
        let preflight = self.workspace.preflight(&self.options)?;
        self.verify_prepared_launch(session, request, launch, &preflight)
    }

    /// Current authority for one bounded non-inference initialization write.
    /// Native observers finish before the gate; only local identity/projection
    /// checks run beneath it. This does not admit or claim a model turn and must
    /// never be used for StartTurn or approval replies.
    pub(crate) fn prepared_control_guard(
        &self,
        session: &CoreSession,
        request: &AdmitRequest,
        launch: &RunnerLaunch,
    ) -> Result<DispatchGuard<'_>> {
        launch.validate().map_err(persistence)?;
        let preflight = self.workspace.preflight(&self.options)?;
        let guard = self.store().dispatch_guard().map_err(persistence)?;
        self.verify_prepared_launch(session, request, launch, &preflight)?;
        Ok(guard)
    }

    fn verify_prepared_launch(
        &self,
        session: &CoreSession,
        request: &AdmitRequest,
        launch: &RunnerLaunch,
        preflight: &ManagedWorkspacePreflight<'_, '_>,
    ) -> Result<()> {
        let current = self.service.current_run(
            session,
            &request.subject,
            DispatchPhase::Prepared,
            Some(self),
            Some(preflight),
        )?;
        let snapshot = self.service.snapshot()?;
        let profile = eligible_profile(
            self.store(),
            &snapshot,
            request.profile_id,
            &current.connection,
            AdmissionRole::Worker,
        )?;
        validate_profile_scope(profile, &current)?;
        let policy = eligible_policy(
            &snapshot,
            current.project_id,
            current.policy_revision,
            request.profile_id,
            request.mode,
        )?;
        check_capacity(&snapshot, policy, &current.connection)?;
        let expected = profile.launch_command_digest.as_deref().ok_or_else(|| {
            denied("Managed native execution requires a registered exact launch configuration")
        })?;
        let binding = intent_binding(
            session,
            &request.subject,
            request.dispatch_id,
            profile,
            &current,
        )?;
        if expected != launch_command_digest(&launch.command, &launch.policy)?
            || launch.command.working_directory != profile.working_directory.canonical_path
            || launch.binding.core_instance != session.instance()
            || launch.binding.core_generation != session.generation()
            || launch.binding.run_id != request.subject.run_id()
            || launch.binding.action_id != request.subject.action_id()
            || launch.binding.dispatch_id != request.dispatch_id
            || launch.binding.runner_instance != current.runner_instance
            || launch.binding.scope
                != (RunnerScope::ProjectWriter {
                    generation: request.subject.generation(),
                })
            || launch.binding.authority_digest != binding.authority_digest
        {
            return Err(denied(
                "Native launch differs from the exact registered command, policy or worker binding",
            ));
        }
        self.verify_current(&current, preflight)?;
        if profile.expires_at_ms <= now_ms() {
            return Err(denied("Native profile expired before initialization"));
        }
        Ok(())
    }
    pub fn prepare_turn(
        &self,
        session: &CoreSession,
        request: &AdmitRequest,
    ) -> Result<PreparedTurnContext> {
        self.service
            .prepare_turn_inner(session, request, Some(self))
    }
    pub fn admit(
        &self,
        session: &CoreSession,
        request: &AdmitRequest,
        frame: &OutboundFrame,
    ) -> Result<AdmissionReceipt> {
        self.service
            .admit_with_workspace(session, request, frame, Some(self))
    }
    /// Claim once, retaining the managed descriptor through the callback. A
    /// streaming dispatcher queues the exact frame here, then obtains a fresh
    /// claimed_write_guard for each bounded actual write after this returns.
    /// The callback must not recursively acquire the store's dispatch gate.
    pub fn submit_once(
        &self,
        session: &CoreSession,
        permit: DispatchPermit,
        frame: &OutboundFrame,
        submit: impl FnOnce(&[u8]) -> Result<()>,
    ) -> Result<()> {
        self.service
            .submit_once_inner(session, permit, frame, Some(self), submit)
    }
    /// Revalidate an already claimed turn immediately before one bounded native
    /// write. Keep the returned guard through the actual write, then drop it
    /// before polling or recording output. The borrowed managed directory stays
    /// held through this wrapper; no path reopening recreates its authority.
    ///
    /// Context may have progressed for this same dispatch since claim. This
    /// does not issue another permit, queue another turn, or reconcile an attempt.
    pub fn claimed_write_guard(
        &self,
        session: &CoreSession,
        dispatch_id: Uuid,
    ) -> Result<DispatchGuard<'_>> {
        self.claimed_guard(session, dispatch_id, true)
    }
    /// Retained owner inspection/negative-control path. This grants no input
    /// authority: callers must validate the original typed denial themselves.
    pub(crate) fn claimed_owner_guard(
        &self,
        session: &CoreSession,
        dispatch_id: Uuid,
    ) -> Result<DispatchGuard<'_>> {
        self.claimed_guard(session, dispatch_id, false)
    }
    pub(crate) fn check_runtime_policy(
        &self,
        guard: &DispatchGuard<'_>,
        record: &AdmittedAttempt,
    ) -> Result<()> {
        self.service.recheck_runtime_policy(guard, record)
    }
    fn claimed_guard(
        &self,
        session: &CoreSession,
        dispatch_id: Uuid,
        inference: bool,
    ) -> Result<DispatchGuard<'_>> {
        // Native observers can block; they must finish before the shared gate.
        // The exact held handle and revisions are checked again beneath it.
        let preflight = self.workspace.preflight(&self.options)?;
        let guard = self.store().dispatch_guard().map_err(persistence)?;
        let snapshot = self.service.snapshot()?;
        let record = snapshot
            .attempts
            .get(&dispatch_id)
            .ok_or_else(|| invalid("Unknown claimed admission"))?;
        if record.state != AdmissionState::Claimed
            || record.core_instance != session.instance()
            || record.core_generation != session.generation()
        {
            return Err(denied(
                "Native writes require this core's already claimed admission",
            ));
        }
        let current = self.service.current_run(
            session,
            &record.subject,
            DispatchPhase::Claimed(dispatch_id),
            Some(self),
            Some(&preflight),
        )?;
        let profile = eligible_profile(
            self.store(),
            &snapshot,
            record.profile_id,
            &current.connection,
            AdmissionRole::Worker,
        )?;
        validate_profile_scope(profile, &current)?;
        validate_admitted_context(session, record, profile, &current)?;
        eligible_policy(
            &snapshot,
            current.project_id,
            current.policy_revision,
            record.profile_id,
            record.mode,
        )?;
        check_reserved_capacity(&snapshot, record)?;
        validate_claimed_ack(&snapshot, record)?;
        // Verification includes the held FD and current directory ancestry. The
        // dispatch gate prevents cooperating revision changes through the write.
        self.verify_current(&current, &preflight)?;
        if profile.expires_at_ms <= now_ms() {
            return Err(denied(
                "Native profile expired before the next transport write",
            ));
        }
        validate_claimed_ack(&snapshot, record)?;
        if inference {
            self.service.recheck_runtime_policy(&guard, record)?;
        }
        Ok(guard)
    }
    fn validate_subject(&self, subject: &AdmissionSubject) -> Result<()> {
        if !matches!(subject, AdmissionSubject::Worker { .. }) {
            return Err(denied(
                "Managed worker authority cannot submit a supervisor turn",
            ));
        }
        Ok(())
    }
    fn evidence(&self) -> ManagedWorkspaceAdmission {
        ManagedWorkspaceAdmission {
            binding: self.workspace.binding().clone(),
            volume_id: self.workspace.volume_id(),
            volume_uuid: self.workspace.volume_uuid().into(),
            snapshot_id: self.workspace.snapshot_id().into(),
            capture_digest: self.workspace.capture_digest().into(),
            guards: self.workspace.projection_guards(),
        }
    }
    fn verify_current(
        &self,
        current: &CurrentRun,
        preflight: &ManagedWorkspacePreflight<'_, '_>,
    ) -> Result<[ProjectionGuard; 3]> {
        let slot = current
            .worker_slot
            .as_ref()
            .ok_or_else(|| denied("Managed workspace has no current worker assignment"))?;
        let workspace_id = current
            .context_workspace_id
            .as_deref()
            .and_then(|value| Uuid::parse_str(value).ok())
            .ok_or_else(|| {
                denied("Managed worker context requires the exact workspace identity")
            })?;
        let expected = WorkspaceBinding {
            workspace_id,
            project_id: current.project_id.to_string(),
            assignment_id: Some(slot.assignment_id.to_string()),
            kind: WorkspaceKind::Worker,
        };
        self.workspace.verify_scope_current(
            preflight,
            self.store(),
            &expected,
            current
                .physical_scope
                .as_ref()
                .ok_or_else(|| denied("Managed worker has no physical writer scope"))?,
            &self.options,
        )
    }
}

struct CurrentRun {
    project_id: Uuid,
    conversation_id: Uuid,
    connection: ConnectionBinding,
    policy_revision: u64,
    runner_instance: Uuid,
    context_hash: String,
    input_hash: String,
    context_input: String,
    execution_revision: u64,
    guards: Vec<ProjectionGuard>,
    worker_slot: Option<WorkerSlot>,
    physical_scope: Option<PhysicalScope>,
    context_workspace_id: Option<String>,
    managed_workspace: Option<ManagedWorkspaceAdmission>,
}

impl<'a> AdmissionService<'a> {
    pub(crate) fn store_ref(&self) -> &'a Store {
        self.store
    }
    pub fn new(store: &'a Store) -> Self {
        Self {
            store,
            runtime_policy_trust: crate::runtime_policy::PRODUCTION_TRUST,
        }
    }
    /// Explicit native composition; trust keys are never deserialized from IPC
    /// or a profile. Application services use the compiled production keyring.
    pub fn with_runtime_policy_trust(
        store: &'a Store,
        trust: crate::runtime_policy::NativePolicyTrust,
    ) -> Self {
        Self {
            store,
            runtime_policy_trust: trust,
        }
    }
    pub fn managed_worker<'workspace>(
        &self,
        workspace: ManagedWorkspaceExecution<'workspace>,
        options: VolumeOperationOptions,
    ) -> Result<ManagedWorkerAdmission<'a, 'workspace>> {
        if !workspace.belongs_to_store(self.store)
            || workspace.binding().kind != WorkspaceKind::Worker
        {
            return Err(denied(
                "Managed worker requires this store's live worker workspace",
            ));
        }
        workspace.verify(&options)?;
        Ok(ManagedWorkerAdmission {
            service: Self::with_runtime_policy_trust(self.store, self.runtime_policy_trust),
            workspace,
            options,
        })
    }
    pub fn snapshot(&self) -> Result<AdmissionSnapshot> {
        self.positive_snapshot()?.ok_or_else(|| {
            denied("Admission is unavailable until native initialization completes. Missing history cannot recreate policy or attempt limits.")
        })
    }

    pub fn update_setting(
        &self,
        session: &CoreSession,
        command_id: &str,
        expected_revision: u64,
        actor: &crate::Actor,
        setting: AdmissionSetting,
    ) -> Result<AdmissionSnapshot> {
        if *actor != crate::Actor::User {
            return Err(denied(
                "Only the user may change admission policy or acknowledge charges",
            ));
        }
        let execution = self.current_core(session)?;
        let digest = hash(
            &serde_json::to_vec(&(
                session.instance(),
                session.generation(),
                command_id,
                expected_revision,
                actor,
                &setting,
            ))
            .map_err(persistence)?,
        );
        if let Some(previous) = self.original_snapshot(command_id, &digest)? {
            return Ok(previous);
        }
        let mut next = self.snapshot()?;
        if expected_revision != next.revision {
            if let Some(previous) = self.original_snapshot(command_id, &digest)? {
                return Ok(previous);
            }
            return Err(Error::StaleRevision {
                expected: expected_revision,
                actual: next.revision,
            });
        }
        match setting {
            AdmissionSetting::SetProjectPolicy(policy) => {
                if policy.project_id.is_nil()
                    || policy.revision
                        != next
                            .policies
                            .get(&policy.project_id)
                            .map_or(1, |p| p.revision.saturating_add(1))
                    || policy.allowed_profiles.len() > 64
                    || policy.allowed_profiles.iter().any(Uuid::is_nil)
                {
                    return Err(invalid("Policy identity/revision/profiles are invalid"));
                }
                // An empty allowlist is a finite deny-all policy. Explicit profile
                // authorization can later add only its approved exact template.
                validate_limits(policy.max_active_attempts, policy.max_total_attempts)?;
                next.policies.insert(policy.project_id, policy);
            }
            AdmissionSetting::SetAccountLimit(limit) => {
                if limit.connection_id.is_nil() {
                    return Err(invalid("Account binding is required"));
                }
                validate_limits(limit.max_active_attempts, limit.max_total_attempts)?;
                next.account_limits.insert(limit.connection_id, limit);
            }
            AdmissionSetting::Acknowledge(ack) => {
                if ack.id.is_nil()
                    || ack.project_id.is_nil()
                    || ack.profile_id.is_nil()
                    || ack.policy_revision == 0
                    || ack.consumed_by.is_some()
                    || !hash_valid(&ack.request_hash)
                    || ack.expires_at_ms <= now_ms()
                    || next.acknowledgments.contains_key(&ack.id)
                {
                    return Err(invalid(
                        "A new, bounded directed-turn acknowledgment is required",
                    ));
                }
                next.acknowledgments.insert(ack.id, ack);
            }
            AdmissionSetting::RevokeProfile { profile_id } => {
                next.profiles
                    .get_mut(&profile_id)
                    .ok_or_else(|| invalid("Unknown profile"))?
                    .profile
                    .revoked = true;
            }
        }
        next.last_command_digest = digest;
        self.commit_snapshot(
            session,
            command_id,
            expected_revision,
            next,
            vec![ProjectionGuard {
                key: crate::execution::KEY.into(),
                expected_revision: execution.revision,
            }],
            "admissionPolicyChanged",
        )
    }

    pub fn record_profile(
        &self,
        session: &CoreSession,
        command_id: &str,
        expected_revision: u64,
        observation: NativeProfileObservation,
    ) -> Result<AdmissionSnapshot> {
        let execution = self.current_core(session)?;
        let digest = hash(
            &serde_json::to_vec(&(
                session.instance(),
                session.generation(),
                command_id,
                expected_revision,
                &observation,
            ))
            .map_err(persistence)?,
        );
        if let Some(previous) = self.original_snapshot(command_id, &digest)? {
            return Ok(previous);
        }
        let mut next = self.snapshot()?;
        if expected_revision != next.revision {
            if let Some(previous) = self.original_snapshot(command_id, &digest)? {
                return Ok(previous);
            }
            return Err(Error::StaleRevision {
                expected: expected_revision,
                actual: next.revision,
            });
        }
        let profile = observation.profile;
        #[cfg(test)]
        let mut profile_now_ms = None;
        if profile.id.is_nil()
            || profile.revoked
            || !hash_valid(&profile.profile_hash)
            || profile.expires_at_ms <= {
                #[cfg(test)]
                {
                    let now = now_ms();
                    profile_now_ms = Some(now);
                    now
                }
                #[cfg(not(test))]
                {
                    now_ms()
                }
            }
            || [
                profile.credential_precedence_evidence,
                profile.containment_evidence,
                profile.runtime_profile_evidence,
            ]
            .iter()
            .any(Uuid::is_nil)
            || next.profiles.contains_key(&profile.id)
        {
            #[cfg(test)]
            {
                let _ = std::io::Write::write_fmt(
                    &mut std::io::stderr(),
                    format_args!(
                        concat!(
                            "admission profile rejection: stage=1 clock_compared={} ",
                            "compared_now_ms={} expires_at_ms={} nil_id={} revoked={} ",
                            "invalid_hash={} expired={} nil_evidence={} duplicate_id={}\n"
                        ),
                        profile_now_ms.is_some(),
                        profile_now_ms.unwrap_or(0),
                        profile.expires_at_ms,
                        profile.id.is_nil(),
                        profile.revoked,
                        !hash_valid(&profile.profile_hash),
                        profile_now_ms.is_some_and(|now| profile.expires_at_ms <= now),
                        [
                            profile.credential_precedence_evidence,
                            profile.containment_evidence,
                            profile.runtime_profile_evidence,
                        ]
                        .iter()
                        .any(Uuid::is_nil),
                        next.profiles.contains_key(&profile.id),
                    ),
                );
            }
            return Err(invalid(
                "A new exact qualified profile observation is required",
            ));
        }
        let registry = self.validate_connection(&profile.connection)?;
        observation.working_directory.verify()?;
        let profile_id_for_qualification = profile.id;
        next.profiles.insert(
            profile.id,
            RegisteredExecutionProfile {
                profile,
                working_directory: observation.working_directory,
                workspace_write: observation.workspace_write,
                launch_command_digest: observation.launch_command_digest,
                qualification: observation.qualification,
            },
        );
        let mut guards = vec![
            ProjectionGuard {
                key: crate::execution::KEY.into(),
                expected_revision: execution.revision,
            },
            registry,
        ];
        if let Some(profile) = next.profiles.get(&profile_id_for_qualification) {
            guards.extend(crate::qualification::profile_guard(self.store, profile)?);
        }
        next.last_command_digest = digest;
        self.commit_snapshot(
            session,
            command_id,
            expected_revision,
            next,
            guards,
            "executionProfileObserved",
        )
    }

    pub fn prepare_turn(
        &self,
        session: &CoreSession,
        request: &AdmitRequest,
    ) -> Result<PreparedTurnContext> {
        self.prepare_turn_inner(session, request, None)
    }

    fn prepare_turn_inner(
        &self,
        session: &CoreSession,
        request: &AdmitRequest,
        managed: Option<&ManagedWorkerAdmission<'_, '_>>,
    ) -> Result<PreparedTurnContext> {
        let preflight = managed
            .map(|m| m.workspace.preflight(&m.options))
            .transpose()?;
        let current = self.current_run(
            session,
            &request.subject,
            DispatchPhase::Prepared,
            managed,
            preflight.as_ref(),
        )?;
        let snapshot = self.snapshot()?;
        let profile = eligible_profile(
            self.store,
            &snapshot,
            request.profile_id,
            &current.connection,
            request.subject.role(),
        )?;
        validate_profile_scope(profile, &current)?;
        if request.dispatch_id.is_nil() {
            return Err(invalid("Dispatch identity is required"));
        }
        Ok(PreparedTurnContext {
            binding: intent_binding(
                session,
                &request.subject,
                request.dispatch_id,
                profile,
                &current,
            )?,
            input: current.context_input,
            profile_hash: profile.profile_hash.clone(),
        })
    }

    pub fn admit(
        &self,
        session: &CoreSession,
        request: &AdmitRequest,
        frame: &OutboundFrame,
    ) -> Result<AdmissionReceipt> {
        self.admit_with_workspace(session, request, frame, None)
    }

    /// Bind a trusted exact trigger selection inside the ordinary admission
    /// transaction. This follows every existing spending/profile/context check.
    pub fn admit_triggered_review(
        &self,
        session: &CoreSession,
        request: &AdmitRequest,
        frame: &OutboundFrame,
        selection: &crate::supervisor_triggers::SupervisorTriggerSelection<'_>,
    ) -> Result<AdmissionReceipt> {
        selection.check_owner(self.store, session)?;
        self.admit_with_selection(session, request, frame, None, Some(selection))
    }

    fn admit_with_workspace(
        &self,
        session: &CoreSession,
        request: &AdmitRequest,
        frame: &OutboundFrame,
        managed: Option<&ManagedWorkerAdmission<'_, '_>>,
    ) -> Result<AdmissionReceipt> {
        self.admit_with_selection(session, request, frame, managed, None)
    }

    fn admit_with_selection(
        &self,
        session: &CoreSession,
        request: &AdmitRequest,
        frame: &OutboundFrame,
        managed: Option<&ManagedWorkerAdmission<'_, '_>>,
        trigger: Option<&crate::supervisor_triggers::SupervisorTriggerSelection<'_>>,
    ) -> Result<AdmissionReceipt> {
        if let Some(managed) = managed {
            managed.validate_subject(&request.subject)?;
            managed.workspace.verify(&managed.options)?;
        }
        let managed_evidence = managed.map(ManagedWorkerAdmission::evidence);
        let result = self.admit_inner(session, request, frame, managed, trigger);
        if result.is_err() {
            self.current_core(session)?;
            let digest = bind_trigger_digest(
                admission_digest(session, request, frame, managed_evidence.as_ref())?,
                trigger,
            )?;
            if let Some(record) = self.original_attempt(&request.command_id, &digest)? {
                return Ok(AdmissionReceipt {
                    record,
                    duplicate: true,
                    permit: None,
                });
            }
        }
        result
    }

    fn admit_inner(
        &self,
        session: &CoreSession,
        request: &AdmitRequest,
        frame: &OutboundFrame,
        managed: Option<&ManagedWorkerAdmission<'_, '_>>,
        trigger: Option<&crate::supervisor_triggers::SupervisorTriggerSelection<'_>>,
    ) -> Result<AdmissionReceipt> {
        let input = frame.bytes();
        validate_command(&request.command_id)?;
        if input.is_empty() || input.len() > MAX_INPUT_BYTES || request.dispatch_id.is_nil() {
            return Err(invalid(
                "Bounded exact input and dispatch identity are required",
            ));
        }
        self.current_core(session)?;
        let request_hash = hash(input);
        let managed_evidence = managed.map(ManagedWorkerAdmission::evidence);
        let digest = bind_trigger_digest(
            admission_digest(session, request, frame, managed_evidence.as_ref())?,
            trigger,
        )?;
        if let Some(record) = self.original_attempt(&request.command_id, &digest)? {
            return Ok(AdmissionReceipt {
                record,
                duplicate: true,
                permit: None,
            });
        }
        let mut next = self.snapshot()?;
        if next.revision != request.expected_revision {
            if let Some(record) = self.original_attempt(&request.command_id, &digest)? {
                return Ok(AdmissionReceipt {
                    record,
                    duplicate: true,
                    permit: None,
                });
            }
            return Err(Error::StaleRevision {
                expected: request.expected_revision,
                actual: next.revision,
            });
        }
        if next.attempts.contains_key(&request.dispatch_id)
            || next.attempts.values().any(|a| a.subject == request.subject)
        {
            return Err(denied("This attempt already has dispatch admission"));
        }
        let preflight = managed
            .map(|m| m.workspace.preflight(&m.options))
            .transpose()?;
        let current = self.current_run(
            session,
            &request.subject,
            DispatchPhase::Prepared,
            managed,
            preflight.as_ref(),
        )?;
        let profile = eligible_profile(
            self.store,
            &next,
            request.profile_id,
            &current.connection,
            request.subject.role(),
        )?
        .clone();
        validate_profile_scope(&profile, &current)?;
        let _directory =
            crate::admission_workspace::HeldAdmissionDirectory::hold(&profile.working_directory)?;
        let intent_binding = intent_binding(
            session,
            &request.subject,
            request.dispatch_id,
            &profile,
            &current,
        )?;
        validate_frame(frame, &intent_binding, &profile, &current.input_hash)?;
        let policy = eligible_policy(
            &next,
            current.project_id,
            current.policy_revision,
            profile.id,
            request.mode,
        )?;
        check_capacity(&next, policy, &current.connection)?;
        if let Some(slot) = &current.worker_slot {
            if next
                .attempts
                .values()
                .filter(|a| a.state != AdmissionState::Reconciled)
                .filter_map(|a| a.worker_slot.as_ref())
                .any(|used| {
                    used.worker_id == slot.worker_id
                        || (used.team_id == slot.team_id
                            && used.assignment_id == slot.assignment_id)
                })
            {
                return Err(denied(
                    "This worker or assignment already has an unreconciled attempt",
                ));
            }
        }
        let acknowledgment = matching_ack(&next, request, &current, &request_hash)?;
        admit_inference(
            &InferenceRequest {
                provider: current.connection.provider,
                turn_id: request.subject.action_id().to_string(),
                account_id: current.connection.id.to_string(),
                binding_revision: current.connection.generation,
                mode: request.mode,
                now_ms: now_ms(),
                acknowledgment: acknowledgment.as_ref().map(|a| TurnAcknowledgment {
                    id: a.id.to_string(),
                    turn_id: a.subject.action_id().to_string(),
                    account_id: current.connection.id.to_string(),
                    binding_revision: current.connection.generation,
                    expires_at_ms: a.expires_at_ms,
                    consumed: false,
                }),
            },
            &BillingEvidence {
                provider: current.connection.provider,
                account_id: current.connection.id.to_string(),
                binding_revision: current.connection.generation,
                authentication: AuthenticationMode::ProviderSubscription,
                charge_exposure: profile.charge_exposure,
                credential_precedence_verified: true,
                native_profile_qualified: true,
            },
        )
        .map_err(|e| denied(&e.to_string()))?;
        let acknowledged_by = if profile.charge_exposure == ChargeExposure::Unknown {
            acknowledgment.map(|a| a.id)
        } else {
            None
        };
        let (runtime_policy, runtime_policy_guard) = {
            // Snapshot the authenticated original under the shared gate. The
            // existing guarded commit below compares the returned revision.
            let policy_gate = self.store.dispatch_guard().map_err(persistence)?;
            crate::runtime_policy::storage::bind_guarded(
                self.store,
                &policy_gate,
                self.runtime_policy_trust,
                current.connection.provider,
                &current.connection.runtime_version,
                crate::runtime_policy::PolicyAuthMode::ProviderSubscription,
            )?
        };
        if let Some(id) = acknowledged_by {
            next.acknowledgments
                .get_mut(&id)
                .ok_or_else(|| invalid("Acknowledgment disappeared"))?
                .consumed_by = Some(request.dispatch_id);
        }
        let record = AdmittedAttempt {
            dispatch_id: request.dispatch_id,
            subject: request.subject.clone(),
            project_id: current.project_id,
            conversation_id: current.conversation_id,
            profile_id: profile.id,
            profile_hash: profile.profile_hash.clone(),
            launch_command_digest: profile.launch_command_digest.clone(),
            runtime_policy: Some(runtime_policy),
            connection: current.connection.clone(),
            policy_revision: current.policy_revision,
            request_hash,
            request_bytes: input.len(),
            context_hash: current.context_hash,
            input_hash: current.input_hash,
            intent_digest: hash(&serde_json::to_vec(&intent_binding).map_err(persistence)?),
            worker_slot: current.worker_slot,
            managed_workspace: current.managed_workspace,
            runner_instance: current.runner_instance,
            core_instance: session.instance(),
            core_generation: session.generation(),
            mode: request.mode,
            acknowledged_by,
            state: AdmissionState::Reserved,
            request_digest: digest.clone(),
            supervisor_trigger: trigger.map(|selection| selection.binding().clone()),
        };
        let (trigger_updates, trigger_guards) = trigger
            .map(|selection| {
                crate::supervisor_triggers::SupervisorTriggerService::new(self.store)
                    .admission_companions(session, request, &record, &next, selection)
            })
            .transpose()?
            .unwrap_or_default();
        next.attempts.insert(record.dispatch_id, record.clone());
        next.revision = next
            .revision
            .checked_add(1)
            .ok_or_else(|| invalid("Admission revision exhausted"))?;
        next.last_command_digest = digest.clone();
        let operation = match request.subject {
            AdmissionSubject::Conversation { .. } => {
                return Err(denied("Conversation requires its original native owner"))
            }
            AdmissionSubject::Worker {
                run_id,
                action_id,
                generation,
            } => ExecutionOperation::MarkDispatched {
                run_id,
                action_id,
                writer_generation: generation,
                dispatch_id: request.dispatch_id,
            },
            AdmissionSubject::Supervisor {
                run_id,
                action_id,
                generation,
            } => ExecutionOperation::MarkSupervisorDispatched {
                run_id,
                action_id,
                generation,
                dispatch_id: request.dispatch_id,
            },
        };
        let (update, event) = ExecutionAuthority::new(self.store).dispatch_update(
            session,
            &ExecutionCommand {
                command_id: request.command_id.clone(),
                expected_revision: current.execution_revision,
                operation,
            },
        )?;
        let value = serde_json::to_value(&next).map_err(persistence)?;
        let mut guards = current.guards;
        guards.push(runtime_policy_guard);
        guards.extend(crate::qualification::profile_guard(self.store, &profile)?);
        for guard in trigger_guards {
            // The dispatch companion already compares the execution revision;
            // shared authority guards must agree rather than appear twice in
            // Store's deliberately disjoint update/guard sets.
            if guard.key == update.key {
                if guard.expected_revision != update.expected_revision {
                    return Err(invalid("Trigger execution authority changed"));
                }
            } else if let Some(existing) = guards.iter().find(|g| g.key == guard.key) {
                if existing.expected_revision != guard.expected_revision {
                    return Err(invalid("Trigger shared authority changed"));
                }
            } else {
                guards.push(guard);
            }
        }
        let mut updates = vec![update];
        updates.extend(trigger_updates);
        #[cfg(test)]
        if trigger.is_some() {
            crate::supervisor_triggers::before_admission_commit(self.store);
        }
        let project_inventory = InventoryAttribution::project(record.project_id.to_string());
        let mut inventory =
            admission_inventory(vec![application_attribution(), project_inventory.clone()]);
        for update in &updates {
            inventory.companions.insert(
                update.key.clone(),
                if update.key == crate::execution::KEY {
                    application_attribution()
                } else {
                    project_inventory.clone()
                },
            );
        }
        let result = self.store.commit_with_inventory(KEY, request.expected_revision, &request.command_id, &value, &[event, NewEvent::new(record.project_id.to_string(), "inferenceAdmitted", serde_json::json!({"dispatchId":record.dispatch_id,"subject":record.subject,"contextHash":record.context_hash}))], &updates, &guards, &inventory);
        #[cfg(test)]
        if trigger.is_some() && result.is_ok() && crate::supervisor_triggers::lose_admission_reply()
        {
            return Err(Error::Persistence(
                "Injected lost trigger admission reply".into(),
            ));
        }
        match result {
            Ok(result) if !result.duplicate => Ok(AdmissionReceipt {
                record,
                duplicate: false,
                permit: Some(DispatchPermit {
                    dispatch_id: request.dispatch_id,
                    core_instance: session.instance(),
                    core_generation: session.generation(),
                    request_digest: digest,
                    supervisor_trigger: trigger.map(|selection| selection.binding().clone()),
                }),
            }),
            Ok(_) => Ok(AdmissionReceipt {
                record: self
                    .original_attempt(&request.command_id, &digest)?
                    .ok_or_else(|| invalid("Missing admission receipt"))?,
                duplicate: true,
                permit: None,
            }),
            Err(error) => {
                self.current_core(session)?;
                if let Some(record) = self.original_attempt(&request.command_id, &digest)? {
                    return Ok(AdmissionReceipt {
                        record,
                        duplicate: true,
                        permit: None,
                    });
                }
                Err(persistence(error))
            }
        }
    }

    /// Consumes a fresh in-memory permit and revalidates immediately before one
    /// trusted transport call. Claim commits before IO; a crash/error never
    /// recreates this permit. The callback must submit only these exact bytes.
    /// Its return means transport submission, not provider acceptance/completion.
    pub fn submit_once(
        &self,
        session: &CoreSession,
        permit: DispatchPermit,
        frame: &OutboundFrame,
        submit: impl FnOnce(&[u8]) -> Result<()>,
    ) -> Result<()> {
        self.submit_once_inner(session, permit, frame, None, submit)
    }

    fn submit_once_inner(
        &self,
        session: &CoreSession,
        permit: DispatchPermit,
        frame: &OutboundFrame,
        managed: Option<&ManagedWorkerAdmission<'_, '_>>,
        submit: impl FnOnce(&[u8]) -> Result<()>,
    ) -> Result<()> {
        let input = frame.bytes();
        if permit.core_instance != session.instance()
            || permit.core_generation != session.generation()
        {
            return Err(denied("Dispatch permit is fenced"));
        }
        let preflight = managed
            .map(|m| m.workspace.preflight(&m.options))
            .transpose()?;
        // Every cooperating database mutation uses this same gate. A revocation
        // either precedes our final checks or follows this short submission;
        // the SQLite claim itself still commits before any transport IO.
        let dispatch_guard = self.store.dispatch_guard().map_err(persistence)?;
        let mut next = self.snapshot()?;
        let expected = next.revision;
        let record = next
            .attempts
            .get(&permit.dispatch_id)
            .ok_or_else(|| invalid("Unknown admission"))?
            .clone();
        self.recheck_runtime_policy(&dispatch_guard, &record)?;
        if record.supervisor_trigger != permit.supervisor_trigger {
            return Err(denied("Trigger association changed after admission"));
        }
        if record.state != AdmissionState::Reserved
            || record.request_digest != permit.request_digest
            || record.request_hash != hash(input)
            || record.request_bytes != input.len()
        {
            return Err(denied(
                "Permit or exact input does not match its unused admission",
            ));
        }
        let current = self.current_run(
            session,
            &record.subject,
            DispatchPhase::Reserved(record.dispatch_id),
            managed,
            preflight.as_ref(),
        )?;
        let profile = eligible_profile(
            self.store,
            &next,
            record.profile_id,
            &current.connection,
            record.subject.role(),
        )?;
        let profile_expiry = profile.expires_at_ms;
        validate_profile_scope(profile, &current)?;
        let directory =
            crate::admission_workspace::HeldAdmissionDirectory::hold(&profile.working_directory)?;
        let binding = intent_binding(
            session,
            &record.subject,
            record.dispatch_id,
            profile,
            &current,
        )?;
        validate_frame(frame, &binding, profile, &current.input_hash)?;
        validate_admitted_context(session, &record, profile, &current)?;
        eligible_policy(
            &next,
            current.project_id,
            current.policy_revision,
            record.profile_id,
            record.mode,
        )?;
        // Count this reservation when rechecking reduced concurrency/total limits.
        check_reserved_capacity(&next, &record)?;
        let acknowledgment_expiry = validate_claimed_ack(&next, &record)?;
        crate::supervisor_triggers::SupervisorTriggerService::new(self.store)
            .validate_before_submit(&record)?;
        next.attempts
            .get_mut(&record.dispatch_id)
            .ok_or_else(|| invalid("Admission disappeared"))?
            .state = AdmissionState::Claimed;
        next.last_command_digest =
            hash(&serde_json::to_vec(&("claim", &record)).map_err(persistence)?);
        let mut guards = current.guards.clone();
        guards.push(ProjectionGuard {
            key: crate::execution::KEY.into(),
            expected_revision: current.execution_revision,
        });
        next.revision = expected
            .checked_add(1)
            .ok_or_else(|| invalid("Admission revision exhausted"))?;
        let committed = self.store.commit_with_inventory_with_dispatch(&dispatch_guard, KEY, expected, &format!("admission-claim-{}", record.dispatch_id), &serde_json::to_value(&next).map_err(persistence)?, &[NewEvent::new(record.project_id.to_string(), "transportSubmissionClaimed", serde_json::json!({"dispatchId":record.dispatch_id,"coreGeneration":session.generation()}))], &[], &guards, &admission_inventory(vec![InventoryAttribution::project(record.project_id.to_string())])).map_err(persistence)?;
        if committed.duplicate {
            return Err(denied("A transport claim cannot be replayed"));
        }
        directory.verify()?;
        if let Some(managed) = managed {
            managed.verify_current(
                &current,
                preflight
                    .as_ref()
                    .ok_or_else(|| denied("Fresh managed preflight is required"))?,
            )?;
        }
        // The durable claim may involve fsync; wall-clock deadlines can pass
        // while database authority remains unchanged under the dispatch gate.
        let submission_time = now_ms();
        if profile_expiry <= submission_time
            || acknowledgment_expiry.is_some_and(|expiry| expiry <= submission_time)
        {
            return Err(denied(
                "Profile or acknowledgment expired while claiming transport submission",
            ));
        }
        self.recheck_runtime_policy(&dispatch_guard, &record)?;
        submit(input)
    }

    fn recheck_runtime_policy(
        &self,
        guard: &DispatchGuard<'_>,
        record: &AdmittedAttempt,
    ) -> Result<()> {
        crate::runtime_policy::storage::recheck(
            self.store,
            guard,
            self.runtime_policy_trust,
            record.runtime_policy.as_ref(),
            record.connection.provider,
            &record.connection.runtime_version,
            crate::runtime_policy::PolicyAuthMode::ProviderSubscription,
        )
    }

    /// Release only after execution has independently reconciled and closed the
    /// exact worker/supervisor run. Completed inference alone does not free it.
    pub fn reconcile_reservation(
        &self,
        session: &CoreSession,
        command_id: &str,
        expected_revision: u64,
        dispatch_id: Uuid,
    ) -> Result<AdmissionSnapshot> {
        let execution = self.current_core(session)?;
        let digest = hash(
            &serde_json::to_vec(&(
                session.instance(),
                session.generation(),
                command_id,
                expected_revision,
                dispatch_id,
                "reconcile",
            ))
            .map_err(persistence)?,
        );
        if let Some(previous) = self.original_snapshot(command_id, &digest)? {
            return Ok(previous);
        }
        let mut next = self.snapshot()?;
        if expected_revision != next.revision {
            if let Some(previous) = self.original_snapshot(command_id, &digest)? {
                return Ok(previous);
            }
            return Err(Error::StaleRevision {
                expected: expected_revision,
                actual: next.revision,
            });
        }
        let record = next
            .attempts
            .get_mut(&dispatch_id)
            .ok_or_else(|| invalid("Unknown admitted attempt"))?;
        let closed = match record.subject {
            AdmissionSubject::Conversation {
                run_id, generation, ..
            } => execution.direct_chat_runs.get(&run_id).is_some_and(|run| {
                run.finished
                    && run.leases.iter().all(|lease| {
                        lease.generation == generation && lease.state == LeaseState::Released
                    })
            }),
            AdmissionSubject::Worker {
                run_id, generation, ..
            } => execution.runs.get(&run_id).is_some_and(|run| {
                run.lease.generation == generation && run.lease.state == LeaseState::Released
            }),
            AdmissionSubject::Supervisor {
                run_id, generation, ..
            } => execution.supervisor_runs.get(&run_id).is_some_and(|run| {
                run.generation == generation && run.state == SupervisorRunState::Closed
            }),
        };
        if !closed || record.state == AdmissionState::Reconciled {
            return Err(denied(
                "An unreleased or unresolved run cannot free its reservation",
            ));
        }
        record.state = AdmissionState::Reconciled;
        next.last_command_digest = digest;
        self.commit_snapshot(
            session,
            command_id,
            expected_revision,
            next,
            vec![ProjectionGuard {
                key: crate::execution::KEY.into(),
                expected_revision: execution.revision,
            }],
            "admissionReservationReconciled",
        )
    }

    fn current_core(&self, session: &CoreSession) -> Result<ExecutionSnapshot> {
        let execution = ExecutionAuthority::new(self.store).snapshot()?;
        if execution.core_instance != Some(session.instance())
            || execution.core_generation != session.generation()
        {
            return Err(denied("Admission belongs to a fenced core"));
        }
        Ok(execution)
    }

    fn validate_connection(&self, binding: &ConnectionBinding) -> Result<ProjectionGuard> {
        let registry = connections::load_registry(self.store)?;
        if !registry.connections.iter().any(|c| {
            c.id == binding.id.to_string()
                && c.generation == binding.generation
                && c.provider == binding.provider
                && c.account_fingerprint == binding.account_fingerprint
                && c.version == binding.runtime_version
                && c.status == connections::ConnectionStatus::Connected
                && c.auth_mode == ConnectionAuthMode::Subscription
        }) {
            return Err(denied(
                "Current subscription account/runtime binding does not match this attempt",
            ));
        }
        Ok(ProjectionGuard {
            key: connections::KEY.into(),
            expected_revision: registry.revision,
        })
    }

    fn current_run(
        &self,
        session: &CoreSession,
        subject: &AdmissionSubject,
        phase: DispatchPhase,
        managed: Option<&ManagedWorkerAdmission<'_, '_>>,
        preflight: Option<&ManagedWorkspacePreflight<'_, '_>>,
    ) -> Result<CurrentRun> {
        if let Some(managed) = managed {
            managed.validate_subject(subject)?;
        }
        let dispatched = phase.dispatch_id();
        let execution = self.current_core(session)?;
        let context = ContextDeliveryService::new(self.store);
        let plans = PlanRegistry::new(self.store);
        let mut worker_slot = None;
        let mut physical_scope = None;
        let mut context_workspace_id = None;
        let mut dependency_guards = Vec::new();
        let (
            project_id,
            conversation_id,
            connection,
            policy_revision,
            runner_instance,
            context_hash,
            context_input,
            context_guard,
            plan_guard,
            action,
        ) = match *subject {
            AdmissionSubject::Conversation { .. } => {
                return Err(denied("Conversation requires its original native owner"))
            }
            AdmissionSubject::Worker {
                run_id,
                action_id,
                generation,
            } => {
                let run = execution
                    .runs
                    .get(&run_id)
                    .ok_or_else(|| invalid("Unknown worker run"))?;
                if run.lease.state != LeaseState::Held
                    || run.lease.generation != generation
                    || run.lease.admitted_core_generation != session.generation()
                {
                    return Err(denied(
                        "Worker authority is stale or requires reconciliation",
                    ));
                }
                run.lease.scope.verify()?;
                let delivery = context
                    .snapshot(run_id, action_id)?
                    .ok_or_else(|| denied("Exact startup context must be queued first"))?;
                validate_context_package(&delivery.record.package)?;
                if delivery.recovery_required
                    || !phase.permits_context(delivery.record.state, delivery.record.dispatch_id)
                    || delivery.record.package.manifest.binding.simulation
                {
                    return Err(denied("Context is not an eligible queued execution input"));
                }
                let binding = &delivery.record.package.manifest.binding;
                let project_id = Uuid::parse_str(&binding.project_id)
                    .map_err(|_| invalid("Project identity must match the durable plan"))?;
                let conversation_id = Uuid::parse_str(&binding.conversation_id)
                    .map_err(|_| invalid("Conversation identity must match the durable plan"))?;
                let guard =
                    plans.validate_worker_binding(project_id, conversation_id, &run.bindings)?;
                let team = run
                    .bindings
                    .supervisor
                    .as_ref()
                    .ok_or_else(|| denied("Worker has no team binding"))?
                    .team_id;
                let plan = plans
                    .snapshot(team)?
                    .ok_or_else(|| denied("No current team plan"))?;
                let assignment = plan
                    .approved
                    .as_ref()
                    .and_then(|p| {
                        p.assignments
                            .iter()
                            .find(|a| a.id == run.bindings.assignment_id)
                    })
                    .ok_or_else(|| denied("Assignment is not approved"))?;
                if plan.revision != guard.expected_revision
                    || binding.recipient_id != assignment.worker_id.to_string()
                    || delivery.record.binding.execution != run.bindings
                    || delivery.record.binding.writer_generation != generation
                    || delivery.record.binding.physical_workspace != run.lease.scope
                {
                    return Err(denied("Queued worker recipient, plan or workspace changed"));
                }
                // Same dispatch gate/transaction as writer and model authority.
                // A changed edge fences initial claim and every active turn tick;
                // the caller requests Stop/drain, without proving quiescence.
                if !assignment.depends_on.is_empty() {
                    let workspace = binding
                        .workspace_id
                        .as_deref()
                        .and_then(|id| Uuid::parse_str(id).ok())
                        .ok_or_else(|| denied("Dependent worker has no exact workspace"))?;
                    let lifecycle =
                        crate::workspace_lifecycle::WorkspaceLifecycleService::new(self.store)
                            .snapshot()?;
                    let allocation = lifecycle
                        .allocations
                        .get(&workspace)
                        .ok_or_else(|| denied("Dependency consumption allocation is missing"))?;
                    if allocation.workspace_scope != run.lease.scope {
                        return Err(denied("Dependency input physical workspace changed"));
                    }
                    let input = crate::worker_repository_input::require_assignment(
                        self.store, allocation, None, assignment,
                    )?;
                    dependency_guards.extend(input.require_current(self.store)?);
                    let expected =
                        crate::worker_request::dependency_context_pins(input.consumption.as_ref())?;
                    let envelope: serde_json::Value =
                        serde_json::from_str(&delivery.record.package.provider_input)
                            .map_err(|_| denied("Dependent context envelope is invalid"))?;
                    if envelope
                        .get("authority")
                        .and_then(|a| a.get("artifactPins"))
                        != Some(&serde_json::to_value(expected).map_err(persistence)?)
                    {
                        return Err(denied(
                            "Exact consumed artifact was not included in this queued context",
                        ));
                    }
                }
                worker_slot = Some(WorkerSlot {
                    team_id: team,
                    assignment_id: assignment.id,
                    worker_id: assignment.worker_id,
                });
                physical_scope = Some(run.lease.scope.clone());
                context_workspace_id = binding.workspace_id.clone();
                (
                    project_id,
                    conversation_id,
                    run.bindings.connection.clone(),
                    run.bindings.policy_revision,
                    run.bindings.runner_instance,
                    delivery.record.package.manifest.content_hash.clone(),
                    delivery.record.package.provider_input.clone(),
                    ProjectionGuard {
                        key: context_delivery::key(run_id, action_id),
                        expected_revision: delivery.record.revision,
                    },
                    guard,
                    run.actions.get(&action_id),
                )
            }
            AdmissionSubject::Supervisor {
                run_id,
                action_id,
                generation,
            } => {
                let run = execution
                    .supervisor_runs
                    .get(&run_id)
                    .ok_or_else(|| invalid("Unknown supervisor run"))?;
                if run.state != SupervisorRunState::Active
                    || run.generation != generation
                    || run.admitted_core_generation != session.generation()
                {
                    return Err(denied(
                        "Supervisor authority is stale or requires reconciliation",
                    ));
                }
                let delivery =
                    context
                        .supervisor_snapshot(run_id, action_id)?
                        .ok_or_else(|| {
                            denied("Exact supervisor startup context must be queued first")
                        })?;
                validate_context_package(&delivery.record.package)?;
                if delivery.recovery_required
                    || !phase.permits_context(delivery.record.state, delivery.record.dispatch_id)
                    || delivery.record.binding.execution != run.bindings
                    || delivery.record.binding.run_generation != generation
                    || delivery.record.package.manifest.binding.simulation
                {
                    return Err(denied("Supervisor input is stale or not queued"));
                }
                (
                    run.bindings.project_id,
                    run.bindings.conversation_id,
                    run.bindings.connection.clone(),
                    run.bindings.policy_revision,
                    run.bindings.runner_instance,
                    delivery.record.package.manifest.content_hash.clone(),
                    delivery.record.package.provider_input.clone(),
                    ProjectionGuard {
                        key: context_delivery::supervisor_key(run_id, action_id),
                        expected_revision: delivery.record.revision,
                    },
                    plans.validate_supervisor_binding(&run.bindings)?,
                    run.actions.get(&action_id),
                )
            }
        };
        let action = action.ok_or_else(|| invalid("No prepared model attempt"))?;
        let expected_state = if dispatched.is_some() {
            ExecutionActionState::Dispatched
        } else {
            ExecutionActionState::Prepared
        };
        if action.kind != ActionKind::ModelAttempt
            || action.state != expected_state
            || action.dispatch_id != dispatched
        {
            return Err(denied("Model attempt is not in the exact dispatch phase"));
        }
        let connection_guard = self.validate_connection(&connection)?;
        let input_hash = hash(context_input.as_bytes());
        let mut current = CurrentRun {
            project_id,
            conversation_id,
            connection,
            policy_revision,
            runner_instance,
            context_hash,
            input_hash,
            context_input,
            execution_revision: execution.revision,
            guards: vec![context_guard, plan_guard, connection_guard],
            worker_slot,
            physical_scope,
            context_workspace_id,
            managed_workspace: None,
        };
        current.guards.extend(dependency_guards);
        if let Some(managed) = managed {
            current.guards.extend(managed.verify_current(
                &current,
                preflight.ok_or_else(|| denied("Fresh managed preflight is required"))?,
            )?);
            current.managed_workspace = Some(managed.evidence());
        }
        if let Some(scope) = &current.physical_scope {
            current
                .guards
                .push(crate::workspace_lifecycle::writer_guard(self.store, scope)?);
        }
        current.guards = crate::worker_repository_input::unique_guards(current.guards)?;
        Ok(current)
    }

    fn original_snapshot(
        &self,
        command_id: &str,
        digest: &str,
    ) -> Result<Option<AdmissionSnapshot>> {
        validate_command(command_id)?;
        let Some(value) = self
            .store
            .read_admission_original(KEY, command_id)
            .map_err(persistence)?
        else {
            return Ok(None);
        };
        let previous: AdmissionSnapshot =
            serde_json::from_value(value.value).map_err(persistence)?;
        if previous.last_command_digest != digest {
            return Err(invalid(
                "Admission command identity was reused with different input",
            ));
        }
        Ok(Some(previous))
    }
    fn original_attempt(&self, command_id: &str, digest: &str) -> Result<Option<AdmittedAttempt>> {
        let Some(previous) = self.original_snapshot(command_id, digest)? else {
            return Ok(None);
        };
        let record = previous
            .attempts
            .values()
            .find(|a| a.request_digest == digest)
            .cloned()
            .ok_or_else(|| invalid("Command is not an admission receipt"))?;
        crate::supervisor_triggers::SupervisorTriggerService::new(self.store)
            .authenticate_admitted(&record)?;
        Ok(Some(record))
    }
    fn commit_snapshot(
        &self,
        session: &CoreSession,
        command_id: &str,
        expected_revision: u64,
        mut next: AdmissionSnapshot,
        guards: Vec<ProjectionGuard>,
        kind: &str,
    ) -> Result<AdmissionSnapshot> {
        validate_command(command_id)?;
        next.revision = expected_revision
            .checked_add(1)
            .ok_or_else(|| invalid("Admission revision exhausted"))?;
        let result = self.store.commit_with_inventory(
            KEY,
            expected_revision,
            command_id,
            &serde_json::to_value(&next).map_err(persistence)?,
            &[NewEvent::new(
                "application:admission",
                kind,
                serde_json::json!({"coreGeneration":session.generation(),"revision":next.revision}),
            )],
            &[],
            &guards,
            &admission_inventory(vec![application_attribution()]),
        );
        self.current_core(session)?;
        match result {
            Ok(result) if result.duplicate => self
                .original_snapshot(command_id, &next.last_command_digest)?
                .ok_or_else(|| invalid("Missing original admission receipt")),
            Ok(_) => Ok(next),
            Err(error) => {
                if let Some(previous) =
                    self.original_snapshot(command_id, &next.last_command_digest)?
                {
                    Ok(previous)
                } else {
                    Err(persistence(error))
                }
            }
        }
    }
}

fn eligible_profile<'a>(
    store: &Store,
    snapshot: &'a AdmissionSnapshot,
    id: Uuid,
    connection: &ConnectionBinding,
    role: AdmissionRole,
) -> Result<&'a RegisteredExecutionProfile> {
    let profile = snapshot
        .profiles
        .get(&id)
        .ok_or_else(|| denied("Native execution profile has not been qualified"))?;
    #[cfg(test)]
    let mut profile_now_ms = None;
    if profile.revoked
        || profile.expires_at_ms <= {
            #[cfg(test)]
            {
                let now = now_ms();
                profile_now_ms = Some(now);
                now
            }
            #[cfg(not(test))]
            {
                now_ms()
            }
        }
        || profile.connection != *connection
        || profile.role != role
    {
        #[cfg(test)]
        {
            let _ = std::io::Write::write_fmt(
                &mut std::io::stderr(),
                format_args!(
                    concat!(
                        "admission profile rejection: stage=2 clock_compared={} ",
                        "compared_now_ms={} expires_at_ms={} revoked={} expired={} ",
                        "connection_mismatch={} role_mismatch={}\n"
                    ),
                    profile_now_ms.is_some(),
                    profile_now_ms.unwrap_or(0),
                    profile.expires_at_ms,
                    profile.revoked,
                    profile_now_ms.is_some_and(|now| profile.expires_at_ms <= now),
                    profile.connection != *connection,
                    profile.role != role,
                ),
            );
        }
        return Err(denied(
            "Execution profile is revoked, expired or bound to another runtime/role",
        ));
    }
    crate::qualification::validate_registered_profile(store, profile)?;
    Ok(profile)
}
fn validate_admitted_context(
    session: &CoreSession,
    record: &AdmittedAttempt,
    profile: &RegisteredExecutionProfile,
    current: &CurrentRun,
) -> Result<()> {
    let binding = intent_binding(
        session,
        &record.subject,
        record.dispatch_id,
        profile,
        current,
    )?;
    if current.context_hash != record.context_hash
        || current.input_hash != record.input_hash
        || current.runner_instance != record.runner_instance
        || current.project_id != record.project_id
        || current.conversation_id != record.conversation_id
        || current.policy_revision != record.policy_revision
        || current.connection != record.connection
        || profile.profile_hash != record.profile_hash
        || profile.launch_command_digest != record.launch_command_digest
        || record.intent_digest != hash(&serde_json::to_vec(&binding).map_err(persistence)?)
        || current.worker_slot != record.worker_slot
        || current.managed_workspace != record.managed_workspace
    {
        return Err(denied("Admitted input/runtime context changed"));
    }
    Ok(())
}
fn validate_claimed_ack(
    snapshot: &AdmissionSnapshot,
    record: &AdmittedAttempt,
) -> Result<Option<u64>> {
    let Some(id) = record.acknowledged_by else {
        return Ok(None);
    };
    let ack = snapshot
        .acknowledgments
        .get(&id)
        .ok_or_else(|| denied("Acknowledgment no longer exists"))?;
    let expected_request_hash = if matches!(record.subject, AdmissionSubject::Conversation { .. }) {
        conversation::acknowledgment_hash(
            snapshot,
            record.project_id,
            &record.connection,
            &record.request_hash,
        )?
    } else {
        record.request_hash.clone()
    };
    if ack.consumed_by != Some(record.dispatch_id)
        || ack.expires_at_ms <= now_ms()
        || ack.subject != record.subject
        || ack.project_id != record.project_id
        || ack.profile_id != record.profile_id
        || ack.policy_revision != record.policy_revision
        || ack.request_hash != expected_request_hash
    {
        return Err(denied(
            "Directed-turn acknowledgment expired or changed before submission",
        ));
    }
    Ok(Some(ack.expires_at_ms))
}
fn intent_binding(
    session: &CoreSession,
    subject: &AdmissionSubject,
    dispatch_id: Uuid,
    profile: &RegisteredExecutionProfile,
    current: &CurrentRun,
) -> Result<TurnBinding> {
    Ok(TurnBinding {
        core_instance: session.instance().to_string(),
        core_generation: session.generation(),
        run_id: subject.run_id().to_string(),
        action_id: subject.action_id().to_string(),
        dispatch_id: dispatch_id.to_string(),
        authority_digest: bind_launch_digest(
            bind_managed_digest(
                hash(
                    &serde_json::to_vec(&(
                        "admissionIntentV1",
                        session.instance(),
                        session.generation(),
                        subject,
                        dispatch_id,
                        profile.id,
                        &profile.profile_hash,
                        &current.connection,
                        current.policy_revision,
                        &current.context_hash,
                        &profile.working_directory,
                        profile.workspace_write,
                        &current.worker_slot,
                    ))
                    .map_err(persistence)?,
                ),
                current.managed_workspace.as_ref(),
            )?,
            profile.launch_command_digest.as_deref(),
        )?,
    })
}
pub(crate) fn launch_command_digest(
    command: &RunnerCommand,
    policy: &RunnerPolicy,
) -> Result<String> {
    command.validate_policy(policy).map_err(persistence)?;
    let bytes =
        serde_json::to_vec(&("nativeLaunchCommandV1", command, policy)).map_err(persistence)?;
    if bytes.len() > MAX_CONTROL_FRAME_BYTES {
        return Err(invalid(
            "Native launch configuration exceeds its serialized byte bound",
        ));
    }
    Ok(hash(&bytes))
}
fn bind_launch_digest(base: String, launch: Option<&str>) -> Result<String> {
    match launch {
        Some(digest) => Ok(hash(
            &serde_json::to_vec(&(base, digest)).map_err(persistence)?,
        )),
        None => Ok(base),
    }
}
fn admission_digest(
    session: &CoreSession,
    request: &AdmitRequest,
    frame: &OutboundFrame,
    managed: Option<&ManagedWorkspaceAdmission>,
) -> Result<String> {
    bind_managed_digest(
        hash(
            &serde_json::to_vec(&(
                session.instance(),
                session.generation(),
                request,
                hash(frame.bytes()),
                frame.bytes().len(),
            ))
            .map_err(persistence)?,
        ),
        managed,
    )
}
fn bind_trigger_digest(
    base: String,
    trigger: Option<&crate::supervisor_triggers::SupervisorTriggerSelection<'_>>,
) -> Result<String> {
    match trigger {
        Some(selection) => Ok(hash(
            &serde_json::to_vec(&("supervisorTriggerV1", base, selection.binding()))
                .map_err(persistence)?,
        )),
        None => Ok(base),
    }
}
fn bind_managed_digest(
    base: String,
    managed: Option<&ManagedWorkspaceAdmission>,
) -> Result<String> {
    match managed {
        Some(evidence) => Ok(hash(
            &serde_json::to_vec(&(base, evidence)).map_err(persistence)?,
        )),
        None => Ok(base),
    }
}
pub(crate) fn validate_context_package(package: &crate::context::ContextPackage) -> Result<()> {
    let manifest = &package.manifest;
    let expected = hash(
        &serde_json::to_vec(&(
            &package.provider_input,
            &manifest.omissions,
            manifest.max_bytes,
        ))
        .map_err(persistence)?,
    );
    let envelope: serde_json::Value =
        serde_json::from_str(&package.provider_input).map_err(persistence)?;
    if manifest.content_hash != expected
        || manifest.schema_version != crate::context::CONTEXT_SCHEMA_VERSION
        || manifest.actual_bytes != package.provider_input.len()
        || manifest.actual_bytes > manifest.max_bytes
        || envelope.get("binding")
            != Some(&serde_json::to_value(&manifest.binding).map_err(persistence)?)
    {
        return Err(denied(
            "Stored context bytes, binding or omission decisions do not match their manifest",
        ));
    }
    Ok(())
}

fn validate_frame(
    frame: &OutboundFrame,
    binding: &TurnBinding,
    profile: &RegisteredExecutionProfile,
    input_hash: &str,
) -> Result<()> {
    if frame.operation() != OutboundOperation::StartTurn
        || frame.binding() != Some(binding)
        || frame.input_digest() != Some(input_hash)
        || frame.profile_digest() != Some(profile.profile_hash.as_str())
    {
        return Err(denied(
            "Native turn frame does not contain the exact admitted context/profile/binding",
        ));
    }
    let protocol = frame
        .profile()
        .ok_or_else(|| denied("Native turn has no sealed protocol profile"))?;
    if protocol.cwd() != profile.working_directory.canonical_path
        || (protocol.access() == SessionAccess::WorkspaceWrite) != profile.workspace_write
        || protocol.provider() != profile.connection.provider
        || protocol.runtime_version() != profile.connection.runtime_version
        || protocol.configuration_digest() != profile.connection.configuration_digest
    {
        return Err(denied(
            "Native request configuration or physical working directory changed",
        ));
    }
    Ok(())
}
fn validate_profile_scope(
    profile: &RegisteredExecutionProfile,
    current: &CurrentRun,
) -> Result<()> {
    profile.working_directory.verify()?;
    if let Some(scope) = &current.physical_scope {
        if scope != &profile.working_directory {
            return Err(denied(
                "Qualified protocol profile belongs to another physical workspace",
            ));
        }
    } else if profile.workspace_write {
        return Err(denied("Supervisor cannot use a workspace-write profile"));
    }
    Ok(())
}
fn eligible_policy(
    snapshot: &AdmissionSnapshot,
    project: Uuid,
    revision: u64,
    profile: Uuid,
    mode: InferenceMode,
) -> Result<&ProjectAdmissionPolicy> {
    let policy = snapshot
        .policies
        .get(&project)
        .ok_or_else(|| denied("Project has no current admission policy"))?;
    if policy.revision != revision
        || !policy.allowed_profiles.contains(&profile)
        || (mode == InferenceMode::Unattended && !policy.allow_unattended)
    {
        return Err(denied(
            "Current project policy does not authorize this attempt",
        ));
    }
    Ok(policy)
}
fn usage(
    snapshot: &AdmissionSnapshot,
    project: Option<Uuid>,
    connection: Option<&ConnectionBinding>,
) -> Result<(u64, u64)> {
    // Connection IDs may change on reconnect. Old unresolved attempts still
    // consume the same provider account's shared capacity.
    let mut active = 0u64;
    let mut total = 0u64;
    for attempt in snapshot.attempts.values().filter(|a| {
        project.is_none_or(|p| a.project_id == p)
            && connection.is_none_or(|c| {
                a.connection.provider == c.provider
                    && a.connection.account_fingerprint == c.account_fingerprint
            })
    }) {
        total = total
            .checked_add(1)
            .ok_or_else(|| denied("Attempt counters overflowed"))?;
        if attempt.state != AdmissionState::Reconciled {
            active = active
                .checked_add(1)
                .ok_or_else(|| denied("Attempt counters overflowed"))?;
        }
    }
    for (key, count) in &snapshot.reviewer_capacity {
        count.validate(key)?;
        if project.is_none_or(|p| count.project_id == p)
            && connection.is_none_or(|c| {
                count.provider == c.provider && count.account_fingerprint == c.account_fingerprint
            })
        {
            active = active
                .checked_add(count.active)
                .ok_or_else(|| denied("Reviewer counters overflowed"))?;
            total = total
                .checked_add(count.total)
                .ok_or_else(|| denied("Reviewer counters overflowed"))?;
        }
    }
    Ok((active, total))
}
pub(crate) fn check_capacity(
    snapshot: &AdmissionSnapshot,
    policy: &ProjectAdmissionPolicy,
    connection: &ConnectionBinding,
) -> Result<()> {
    let limits = snapshot
        .account_limits
        .get(&connection.id)
        .ok_or_else(|| denied("Account has no shared attempt budget"))?;
    let (pa, pt) = usage(snapshot, Some(policy.project_id), None)?;
    let (aa, at) = usage(snapshot, None, Some(connection))?;
    if pa >= policy.max_active_attempts as u64
        || pt >= policy.max_total_attempts as u64
        || aa >= limits.max_active_attempts as u64
        || at >= limits.max_total_attempts as u64
    {
        return Err(denied(
            "Shared project/account attempt capacity is exhausted",
        ));
    }
    Ok(())
}
fn check_reserved_capacity(snapshot: &AdmissionSnapshot, record: &AdmittedAttempt) -> Result<()> {
    let policy = snapshot
        .policies
        .get(&record.project_id)
        .ok_or_else(|| denied("Project policy missing"))?;
    let limits = snapshot
        .account_limits
        .get(&record.connection.id)
        .ok_or_else(|| denied("Account budget missing"))?;
    let (pa, pt) = usage(snapshot, Some(record.project_id), None)?;
    let (aa, at) = usage(snapshot, None, Some(&record.connection))?;
    if pa > policy.max_active_attempts as u64
        || pt > policy.max_total_attempts as u64
        || aa > limits.max_active_attempts as u64
        || at > limits.max_total_attempts as u64
    {
        return Err(denied("Reserved capacity exceeds the current limits"));
    }
    Ok(())
}
fn matching_ack(
    snapshot: &AdmissionSnapshot,
    request: &AdmitRequest,
    current: &CurrentRun,
    request_hash: &str,
) -> Result<Option<DirectedTurnAcknowledgment>> {
    let Some(id) = request.acknowledgment_id else {
        return Ok(None);
    };
    let ack = snapshot
        .acknowledgments
        .get(&id)
        .ok_or_else(|| denied("Directed-turn acknowledgment is missing"))?;
    if ack.subject != request.subject
        || ack.project_id != current.project_id
        || ack.profile_id != request.profile_id
        || ack.policy_revision != current.policy_revision
        || ack.request_hash != request_hash
        || ack.consumed_by.is_some()
        || ack.expires_at_ms <= now_ms()
    {
        return Err(denied(
            "Directed-turn acknowledgment is stale, consumed or bound to another attempt",
        ));
    }
    Ok(Some(ack.clone()))
}

fn invalid(message: &str) -> Error {
    Error::InvalidInput(message.into())
}
fn denied(message: &str) -> Error {
    Error::Permission(message.into())
}
fn persistence(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}
fn now_ms() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn hash_valid(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn validate_command(value: &str) -> Result<()> {
    if value.is_empty() || value.len() > 128 || value.contains('\0') {
        Err(invalid("Bounded command identity required"))
    } else {
        Ok(())
    }
}
fn validate_limits(active: u32, total: u32) -> Result<()> {
    if active == 0 || active > 64 || total == 0 || total > 1_000_000 || active > total {
        Err(invalid("Attempt limits are invalid"))
    } else {
        Ok(())
    }
}

#[path = "supervisor_admission.rs"]
pub(crate) mod supervisor_admission;

fn application_attribution() -> InventoryAttribution {
    InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    }
}
fn admission_inventory(events: Vec<InventoryAttribution>) -> CommitInventory {
    CommitInventory {
        primary: application_attribution(),
        command: application_attribution(),
        events,
        companions: BTreeMap::new(),
    }
}

#[cfg(test)]
#[path = "admission_policy_tests.rs"]
mod policy_tests;
