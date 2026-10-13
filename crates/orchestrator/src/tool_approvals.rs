//! Durable, user-only native tool decisions. Trusted Rust core APIs, never IPC.
//!
//! A qualified ceiling is enrolled independently of a pending request. One User
//! decision authorizes its exact effect and stores the response intent atomically.
//! The live callback and single-use response claim are never deserialized. This
//! service does not poll, wait, execute tools, or replace the managed stop policy.
use crate::{
    admission::{
        launch_command_digest, AdmissionService, AdmissionState, AdmittedAttempt,
        ManagedWorkerAdmission, ManagedWorkspaceAdmission,
    },
    execution::{CoreSession, ExecutionAuthority, PhysicalScope},
    native_transport::{ChunkWrite, FrameWritten, NativeTransport, TransportError},
    Actor, Error, Result,
};
use codeswitch_providers::session::{
    ApprovalChoice, ApprovalKind, CodexSession, OutboundFrame, OutboundOperation, SessionAccess,
    SessionApproval, SessionProfile, ValidatedApprovalRequest,
};
use codeswitch_storage::{
    redact_value, CommitInventory, DispatchGuard, InventoryAttribution, InventoryOwnership,
    NewEvent, Store,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path},
    sync::Arc,
    time::{Duration, Instant},
};
use uuid::Uuid;

const POLICIES: &str = "native.tool.policies.v1";
const MAX_REQUESTS: usize = 64;
const MAX_POLICIES: usize = 256;
const MAX_EFFECTS: usize = 64;
const MAX_WAIT: Duration = Duration::from_secs(60);

/// Concrete prior user scope supplied by the trusted policy owner. This is saved
/// evidence, never a user grant reconstructed from renderer JSON or plan prose.
/// Production enrollment requires an independently established scope/qualification
/// workflow; this module does not manufacture those facts from evidence UUIDs.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PriorUserToolScope {
    pub id: Uuid,
    pub revision: u64,
    pub evidence_id: Uuid,
    pub commands: Option<WorkspaceCommandCapability>,
    pub file_changes: Option<WorkspaceFileCapability>,
}

/// Allows bounded opaque command text inside the independently enforced profile
/// boundary. There are deliberately no shell prefixes, regexes or parsed argv rules.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceCommandCapability {
    pub max_command_bytes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileMutation {
    Add,
    Update,
    Delete,
}

/// Newly proposed regular files throughout this exact managed workspace. These
/// limits classify the displayed effect; native containment independently governs
/// all actual effects, redirects and races. Narrower lexical path grants are not
/// offered because path parsing is not a filesystem sandbox.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceFileCapability {
    pub allowed: BTreeSet<FileMutation>,
    pub max_files: usize,
    pub max_total_diff_bytes: usize,
}

/// Facts established by qualification of the exact runtime/configuration. Merely
/// choosing these enum values does not establish that a provider enforces them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QualifiedToolBoundary {
    /// All tool subprocesses/descendants and host-service IPC remain confined.
    ProcessTreeAndHostServices,
    /// The profile's declared read/write scope plus fixed runtime resources;
    /// credentials and host data outside that qualified scope are inaccessible.
    ProfileFilesystemScope,
    ProtectedRepositoryMetadata,
    RedirectsAndHardlinks,
    NetworkDenied,
    PermissionEscalationDenied,
    /// The file tool applies only the exact approved list/kinds/content, without
    /// interpreting an embedded patch header as authority for another target.
    ExactApprovedFileEffects,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QualifiedWorkspaceCapabilities {
    pub version: u32,
    pub prior_user_scope: PriorUserToolScope,
    pub workspace: ManagedWorkspaceAdmission,
    pub physical_scope: PhysicalScope,
    pub workspace_write: bool,
    pub containment_evidence: Uuid,
    pub runtime_profile_evidence: Uuid,
    pub boundaries: BTreeSet<QualifiedToolBoundary>,
}

impl QualifiedWorkspaceCapabilities {
    fn validate(&self) -> Result<()> {
        let scope = &self.prior_user_scope;
        if self.version != 1
            || scope.id.is_nil()
            || scope.revision == 0
            || scope.evidence_id.is_nil()
            || self.containment_evidence.is_nil()
            || self.runtime_profile_evidence.is_nil()
            || self.workspace.binding.workspace_id.is_nil()
            || self.workspace.volume_id.is_nil()
            || self
                .workspace
                .guards
                .iter()
                .any(|g| g.expected_revision == 0)
            || (scope.commands.is_none() && scope.file_changes.is_none())
        {
            return Err(invalid("Invalid qualified workspace capability scope"));
        }
        if scope
            .commands
            .as_ref()
            .is_some_and(|c| c.max_command_bytes == 0 || c.max_command_bytes > 32 * 1024)
        {
            return Err(invalid("Invalid workspace command bound"));
        }
        if scope.file_changes.as_ref().is_some_and(|f| {
            !self.workspace_write
                || f.allowed.is_empty()
                || f.max_files == 0
                || f.max_files > 32
                || f.max_total_diff_bytes == 0
                || f.max_total_diff_bytes > 32 * 1024
        }) {
            return Err(invalid("Invalid workspace file capability"));
        }
        use QualifiedToolBoundary::*;
        if [
            ProcessTreeAndHostServices,
            ProfileFilesystemScope,
            ProtectedRepositoryMetadata,
            RedirectsAndHardlinks,
            NetworkDenied,
            PermissionEscalationDenied,
        ]
        .iter()
        .any(|b| !self.boundaries.contains(b))
            || (scope.file_changes.is_some()
                && !self.boundaries.contains(&ExactApprovedFileEffects))
        {
            return Err(denied("Required tool containment was not qualified"));
        }
        Ok(())
    }
}

/// Exact allowed effects, not command prefixes, globs, plan prose or native grants.
/// An exact command still needs qualified containment; parsing it is not a sandbox.
#[derive(Debug, Serialize)]
pub enum ToolEffect {
    Command {
        command: String,
        cwd: String,
    },
    FileChanges {
        changes: Vec<(String, String, String)>,
    },
}
impl ToolEffect {
    pub fn digest(&self) -> Result<String> {
        let bytes = serde_json::to_vec(&("toolEffectV1", self)).map_err(persist)?;
        if bytes.len() > 128 * 1024 {
            return Err(invalid("Tool effect exceeds its bound"));
        }
        Ok(hash(&bytes))
    }
}

/// Qualification input from the trusted profile/policy owner, not a user approval
/// command. Evidence references must come from actual qualification in production.
/// There is deliberately no renderer enrollment endpoint or Deserialize.
#[derive(Debug)]
pub struct QualifiedToolPolicyObservation {
    project_id: Uuid,
    profile_id: Uuid,
    profile_hash: String,
    admission_policy_revision: u64,
    effect_digests: BTreeSet<String>,
    evidence_id: Uuid,
    expires_at_ms: u64,
    workspace_capabilities: Option<QualifiedWorkspaceCapabilities>,
}
impl QualifiedToolPolicyObservation {
    pub fn observed(
        project_id: Uuid,
        profile_id: Uuid,
        profile: &SessionProfile,
        admission_policy_revision: u64,
        effects: &[ToolEffect],
        evidence_id: Uuid,
        expires_at_ms: u64,
    ) -> Result<Self> {
        if project_id.is_nil()
            || profile_id.is_nil()
            || evidence_id.is_nil()
            || admission_policy_revision == 0
            || effects.len() > MAX_EFFECTS
            || expires_at_ms <= now()
        {
            return Err(invalid("Invalid qualified tool-policy observation"));
        }
        // Empty effects is an explicit revoked/deny-all ceiling.
        Ok(Self {
            project_id,
            profile_id,
            profile_hash: profile.digest(),
            admission_policy_revision,
            effect_digests: effects
                .iter()
                .map(ToolEffect::digest)
                .collect::<Result<_>>()?,
            evidence_id,
            expires_at_ms,
            workspace_capabilities: None,
        })
    }

    /// Trusted qualification owner only, never an IPC/renderer enrollment path.
    /// A single future Approve once still authorizes only that exact live effect.
    /// Observing this Rust handle establishes correlation, not native containment
    /// or prior user consent; production must independently establish both.
    #[allow(clippy::too_many_arguments)]
    pub fn observed_workspace_capabilities(
        managed: &ManagedWorkerAdmission<'_, '_>,
        profile_id: Uuid,
        profile: &SessionProfile,
        admission_policy_revision: u64,
        prior_user_scope: PriorUserToolScope,
        boundaries: BTreeSet<QualifiedToolBoundary>,
        evidence_id: Uuid,
        expires_at_ms: u64,
    ) -> Result<Self> {
        let workspace = managed.workspace();
        // Native observation runs before record_qualified_policy takes its SQL gate.
        workspace.verify(&codeswitch_workspace::VolumeOperationOptions::default())?;
        let admission = AdmissionService::new(managed.store()).snapshot()?;
        let registered = admission
            .profiles
            .get(&profile_id)
            .ok_or_else(|| denied("Unknown qualified profile"))?;
        let project = workspace
            .binding()
            .project_id
            .parse()
            .map_err(|_| invalid("Invalid workspace project"))?;
        let mut observation = Self::observed(
            project,
            profile_id,
            profile,
            admission_policy_revision,
            &[],
            evidence_id,
            expires_at_ms,
        )?;
        let physical_scope = PhysicalScope::observe(workspace.root())?;
        if registered.profile_hash != profile.digest()
            || registered.working_directory != physical_scope
            || profile.cwd() != workspace.root()
            || registered.workspace_write != (profile.access() == SessionAccess::WorkspaceWrite)
        {
            return Err(denied(
                "Capability qualification differs from the held profile/workspace",
            ));
        }
        let capabilities = QualifiedWorkspaceCapabilities {
            version: 1,
            prior_user_scope,
            workspace: ManagedWorkspaceAdmission {
                binding: workspace.binding().clone(),
                volume_id: workspace.volume_id(),
                volume_uuid: workspace.volume_uuid().into(),
                snapshot_id: workspace.snapshot_id().into(),
                capture_digest: workspace.capture_digest().into(),
                guards: workspace.projection_guards(),
            },
            physical_scope,
            workspace_write: registered.workspace_write,
            containment_evidence: registered.containment_evidence,
            runtime_profile_evidence: registered.runtime_profile_evidence,
            boundaries,
        };
        capabilities.validate()?;
        observation.workspace_capabilities = Some(capabilities);
        Ok(observation)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolPolicyCeiling {
    pub revision: u64,
    pub project_id: Uuid,
    pub profile_id: Uuid,
    pub profile_hash: String,
    pub admission_policy_revision: u64,
    pub effect_digests: BTreeSet<String>,
    pub evidence_id: Uuid,
    pub expires_at_ms: u64,
    /// Absent on legacy exact-effect receipts. Saved evidence cannot mint authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_capabilities: Option<QualifiedWorkspaceCapabilities>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Policies {
    revision: u64,
    last_command_digest: String,
    entries: BTreeMap<String, ToolPolicyCeiling>,
}

/// Enroll/replace a previously qualified ceiling. This is not an alternate path
/// for approving a pending tool and never creates execution or response authority.
pub fn record_qualified_policy(
    store: &Store,
    session: &CoreSession,
    command_id: &str,
    expected_revision: u64,
    observation: QualifiedToolPolicyObservation,
) -> Result<ToolPolicyCeiling> {
    let gate = store.dispatch_guard().map_err(persist)?;
    current_core(store, session)?;
    let mut command_digest = digest(&json!([
        session.instance(),
        session.generation(),
        expected_revision,
        observation.project_id,
        observation.profile_id,
        observation.profile_hash,
        observation.admission_policy_revision,
        observation.effect_digests,
        observation.evidence_id,
        observation.expires_at_ms
    ]))?;
    // Preserve the byte-for-byte legacy command contract when no capability exists.
    if let Some(capabilities) = &observation.workspace_capabilities {
        capabilities.validate()?;
        command_digest = digest(&json!([
            "workspaceToolCapabilitiesV1",
            command_digest,
            capabilities
        ]))?;
    }
    let key = policy_id(observation.project_id, observation.profile_id);
    if let Some(old) = receipt::<Policies>(store, POLICIES, command_id)? {
        if old.last_command_digest != command_digest {
            return Err(invalid("Conflicting tool policy command"));
        }
        return old
            .entries
            .get(&key)
            .cloned()
            .ok_or_else(|| invalid("Missing policy receipt"));
    }
    let admission = AdmissionService::new(store).snapshot()?;
    let profile = admission
        .profiles
        .get(&observation.profile_id)
        .ok_or_else(|| denied("Unknown qualified profile"))?;
    let policy = admission
        .policies
        .get(&observation.project_id)
        .ok_or_else(|| denied("Unknown project policy"))?;
    if profile.revoked
        || observation.expires_at_ms <= now()
        || profile.profile_hash != observation.profile_hash
        || profile.expires_at_ms < observation.expires_at_ms
        || profile.launch_command_digest.is_none()
        || !policy.allowed_profiles.contains(&profile.id)
        || policy.revision != observation.admission_policy_revision
    {
        return Err(denied(
            "Tool ceiling does not match current qualified execution policy",
        ));
    }
    let guards = if let Some(capabilities) = &observation.workspace_capabilities {
        if capabilities.workspace.binding.project_id != observation.project_id.to_string()
            || capabilities.physical_scope != profile.working_directory
            || capabilities.workspace_write != profile.workspace_write
            || capabilities.containment_evidence != profile.containment_evidence
            || capabilities.runtime_profile_evidence != profile.runtime_profile_evidence
        {
            return Err(denied(
                "Workspace capability qualification is no longer current",
            ));
        }
        capabilities.physical_scope.verify()?;
        capabilities.workspace.guards.to_vec()
    } else {
        Vec::new()
    };
    let mut next: Policies = load(store, POLICIES)?.unwrap_or_default();
    revision(expected_revision, next.revision)?;
    if let (Some(previous), Some(current)) = (
        next.entries
            .get(&key)
            .and_then(|p| p.workspace_capabilities.as_ref()),
        observation.workspace_capabilities.as_ref(),
    ) {
        let old = &previous.prior_user_scope;
        let new = &current.prior_user_scope;
        if old.id == new.id
            && (new.revision < old.revision
                || (new.revision == old.revision
                    && serde_json::to_value(new).map_err(persist)?
                        != serde_json::to_value(old).map_err(persist)?))
        {
            return Err(denied(
                "Prior user scope cannot be rewritten or rolled back at the same revision",
            ));
        }
    }
    if !next.entries.contains_key(&key) && next.entries.len() >= MAX_POLICIES {
        return Err(invalid("Tool ceiling registry is full"));
    }
    let ceiling = ToolPolicyCeiling {
        revision: next.entries.get(&key).map_or(Ok(1), |p| {
            p.revision
                .checked_add(1)
                .ok_or_else(|| invalid("Policy revision exhausted"))
        })?,
        project_id: observation.project_id,
        profile_id: observation.profile_id,
        profile_hash: observation.profile_hash,
        admission_policy_revision: observation.admission_policy_revision,
        effect_digests: observation.effect_digests,
        evidence_id: observation.evidence_id,
        expires_at_ms: observation.expires_at_ms,
        workspace_capabilities: observation.workspace_capabilities,
    };
    next.entries.insert(key, ceiling.clone());
    next.revision = next
        .revision
        .checked_add(1)
        .ok_or_else(|| invalid("Policy registry revision exhausted"))?;
    next.last_command_digest = command_digest;
    // A policy original contains the entire multi-project registry. Protect it
    // as application data; only this qualification event belongs to one project.
    let mut inventory = CommitInventory::project(&ceiling.project_id.to_string(), 1);
    let application = InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    };
    inventory.primary = application.clone();
    inventory.command = application;
    store
        .commit_with_inventory_with_dispatch(
            &gate,
            POLICIES,
            expected_revision,
            command_id,
            &serde_json::to_value(next).map_err(persist)?,
            &[NewEvent::new(
                ceiling.project_id.to_string(),
                "toolPolicyQualified",
                json!({"profileId":ceiling.profile_id,"revision":ceiling.revision}),
            )],
            &[],
            &guards,
            &inventory,
        )
        .map_err(persist)?;
    Ok(ceiling)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolDecision {
    ApproveOnce,
    Deny,
    Stop,
}
impl ToolDecision {
    fn native(self) -> Result<ApprovalChoice> {
        match self {
            Self::ApproveOnce => Ok(ApprovalChoice::AcceptOnce),
            Self::Deny => Ok(ApprovalChoice::Decline),
            Self::Stop => Err(denied("Stop cancels the runner; it has no approval reply")),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RequestValidity {
    Pending,
    Invalidated,
    Interrupted,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResponseState {
    None,
    Intent,
    Claimed,
    Written,
    Uncertain,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResponseWritten {
    pub frame_id: Uuid,
    pub byte_count: usize,
    pub first_control_sequence: u64,
    pub last_control_sequence: u64,
    pub last_result_sequence: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolApprovalRecord {
    pub id: Uuid,
    pub identity_digest: String,
    pub request_digest: String,
    pub item_digest: String,
    pub native_identity_digest: String,
    pub effect_digest: String,
    pub review: Value,
    pub deadline_ms: u64,
    pub validity: RequestValidity,
    pub decision: Option<ToolDecision>,
    pub authorized_effect: Option<String>,
    pub ceiling_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_scope: Option<crate::worker_tool_scope::WorkerToolScopePin>,
    /// Original immutable User decision, never a claim or a copied current head.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_scope_command: Option<String>,
    pub response: ResponseState,
    pub claim_id: Option<Uuid>,
    pub wire_digest: Option<String>,
    pub written: Option<ResponseWritten>,
    pub native_resolved: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolApprovalSnapshot {
    pub revision: u64,
    pub last_command_digest: String,
    /// Exact admission evidence, including plan/account/context/launch/workspace
    /// generations. Persisted evidence cannot reconstruct the borrowed authority.
    pub attempt: AdmittedAttempt,
    pub requests: BTreeMap<Uuid, ToolApprovalRecord>,
}

/// Keep across same-core persistence errors. Native identity and monotonic expiry
/// cannot be rebuilt from the durable redacted view or a restarted core.
#[derive(Debug)]
pub struct LiveToolApproval {
    token: ValidatedApprovalRequest,
    seed: ToolApprovalRecord,
    deadline: Instant,
    owner: Arc<()>,
}
impl LiveToolApproval {
    pub fn id(&self) -> Uuid {
        self.seed.id
    }
    pub fn identity_digest(&self) -> &str {
        &self.seed.identity_digest
    }
    /// Trusted-owner correlation; redact before display or persistence.
    pub fn request(&self) -> &SessionApproval {
        self.token.request()
    }
    pub fn deadline_ms(&self) -> u64 {
        self.seed.deadline_ms
    }
}

/// One acknowledged durable claim. Non-Clone, non-Deserialize; no claim is issued
/// from a duplicate/uncertain commit. Keep this and its exact frame until settled.
#[derive(Debug)]
pub struct ToolResponseClaim {
    owner: Arc<()>,
    approval_id: Uuid,
    claim_id: Uuid,
    wire_digest: String,
    byte_count: usize,
    queued: bool,
    unusable: bool,
}

pub struct ToolApprovalService<'a, 'store, 'workspace> {
    managed: &'a ManagedWorkerAdmission<'store, 'workspace>,
    session: &'a CoreSession,
    dispatch_id: Uuid,
}
impl<'a, 'store, 'workspace> ToolApprovalService<'a, 'store, 'workspace> {
    pub fn new(
        managed: &'a ManagedWorkerAdmission<'store, 'workspace>,
        session: &'a CoreSession,
        dispatch_id: Uuid,
    ) -> Self {
        Self {
            managed,
            session,
            dispatch_id,
        }
    }
    fn store(&self) -> &Store {
        self.managed.store()
    }
    fn key(&self) -> String {
        format!("native.tool.requests.v1:{}", self.dispatch_id)
    }
    pub fn snapshot(&self) -> Result<Option<ToolApprovalSnapshot>> {
        load_requests(self.store(), self.dispatch_id)
    }
    fn attempt(&self) -> Result<AdmittedAttempt> {
        let snapshot = AdmissionService::new(self.store()).snapshot()?;
        let attempt = snapshot
            .attempts
            .get(&self.dispatch_id)
            .ok_or_else(|| denied("No admitted action"))?;
        if attempt.state != AdmissionState::Claimed
            || attempt.core_instance != self.session.instance()
            || attempt.core_generation != self.session.generation()
        {
            return Err(denied(
                "Tool request belongs to a fenced or unclaimed action",
            ));
        }
        Ok(attempt.clone())
    }
    /// A waiting owner calls this after draining native lifecycle observations.
    /// Failure requires stop/invalidation, never a default positive response.
    /// The short dispatch gate is released before returning or polling again.
    pub fn validate_pending(&self, protocol: &CodexSession, live: &LiveToolApproval) -> Result<()> {
        let gate = self
            .managed
            .claimed_owner_guard(self.session, self.dispatch_id)?;
        self.live(protocol, live)?;
        let snapshot = self.required()?;
        let record = self.match_record(&snapshot, live)?;
        if record.decision.is_some() {
            self.response_authority(&gate, &snapshot.attempt, record, live)?;
        }
        Ok(())
    }
    /// UI hint from the current retained callback and qualified policy, never a
    /// permit. Approve once repeats every check when committing the exact decision.
    pub fn approve_once_available(
        &self,
        protocol: &CodexSession,
        live: &LiveToolApproval,
    ) -> Result<bool> {
        let gate = self
            .managed
            .claimed_owner_guard(self.session, self.dispatch_id)?;
        self.live(protocol, live)?;
        let snapshot = self.required()?;
        let record = self.match_record(&snapshot, live)?;
        if record.decision.is_some() {
            return Ok(false);
        }
        match self.ceiling(&gate, &snapshot.attempt, live) {
            Ok(_) => Ok(true),
            Err(Error::Permission(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }
    /// Inspection performs no persistence and must be retained if observe has an
    /// uncertain result. Runtime remaining is supplied by the trusted runner owner;
    /// its independent watchdog still bounds execution and cannot be extended here.
    pub fn inspect(
        &self,
        protocol: &CodexSession,
        request: &SessionApproval,
        remaining_runtime: Duration,
    ) -> Result<LiveToolApproval> {
        let _gate = self
            .managed
            .claimed_owner_guard(self.session, self.dispatch_id)?;
        let token = protocol
            .inspect_approval_request(request)
            .map_err(persist)?;
        let attempt = self.attempt()?;
        check_request(&attempt, &token)?;
        let snapshot = AdmissionService::new(self.store()).snapshot()?;
        let expires = snapshot
            .profiles
            .get(&attempt.profile_id)
            .ok_or_else(|| denied("Profile missing"))?
            .expires_at_ms;
        let mut duration = MAX_WAIT
            .min(remaining_runtime)
            .min(Duration::from_millis(expires.saturating_sub(now())));
        if let Some(id) = attempt.acknowledged_by {
            duration = duration.min(Duration::from_millis(
                snapshot
                    .acknowledgments
                    .get(&id)
                    .ok_or_else(|| denied("Acknowledgment missing"))?
                    .expires_at_ms
                    .saturating_sub(now()),
            ));
        }
        if duration.is_zero() {
            return Err(denied("Approval wait has expired"));
        }
        let identity_digest = request_identity(request, token.profile())?;
        let raw_id = Sha256::digest(identity_digest.as_bytes());
        let id = Uuid::from_slice(&raw_id[..16]).map_err(persist)?;
        let mut review = redact_value(
            &json!({"kind":format!("{:?}",request.kind),"command":request.command,"cwd":request.cwd,"reason":request.reason,
            "files":request.file_changes.iter().map(|c|json!({"path":c.path,"kind":c.kind,"diff":c.diff})).collect::<Vec<_>>()}),
        );
        if serde_json::to_vec(&review).map_err(persist)?.len() > 32 * 1024 {
            review = json!({"detailsOmitted":true,"itemDigest":request.item_digest});
        }
        let seed = ToolApprovalRecord {
            id,
            identity_digest,
            request_digest: request.request_digest.clone(),
            item_digest: request.item_digest.clone(),
            native_identity_digest: native_identity(request)?,
            effect_digest: effect(request)?.digest()?,
            review,
            deadline_ms: now().saturating_add(duration.as_millis() as u64),
            validity: RequestValidity::Pending,
            decision: None,
            authorized_effect: None,
            ceiling_revision: None,
            user_scope: None,
            user_scope_command: None,
            response: ResponseState::None,
            claim_id: None,
            wire_digest: None,
            written: None,
            native_resolved: false,
        };
        Ok(LiveToolApproval {
            token,
            seed,
            deadline: Instant::now() + duration,
            owner: Arc::new(()),
        })
    }
    pub fn observe(
        &self,
        command_id: &str,
        protocol: &CodexSession,
        live: &LiveToolApproval,
    ) -> Result<ToolApprovalSnapshot> {
        let gate = self
            .managed
            .claimed_owner_guard(self.session, self.dispatch_id)?;
        self.live(protocol, live)?;
        let command_digest = digest(&json!(["observe", self.session.instance(), live.seed]))?;
        if let Some(old) = self.original(command_id, &command_digest)? {
            return Ok(old);
        }
        let attempt = self.attempt()?;
        let mut next = self.snapshot()?.unwrap_or(ToolApprovalSnapshot {
            revision: 0,
            last_command_digest: String::new(),
            attempt,
            requests: BTreeMap::new(),
        });
        if next.requests.contains_key(&live.id()) {
            return Err(denied(
                "Retain the original live request; observation already exists",
            ));
        }
        if next.requests.len() >= MAX_REQUESTS {
            return Err(invalid("Action approval capacity exhausted"));
        }
        next.requests.insert(live.id(), live.seed.clone());
        self.commit(
            &gate,
            command_id,
            command_digest,
            next,
            "toolApprovalRequested",
        )
    }
    /// Trusted broker supplies Actor::User. The renderer never supplies an actor
    /// or effect. This one transaction stores authorization, decision and outbox.
    /// Historical exact command response only; this does not revalidate a callback
    /// or authorize submission. It remains readable after the action has stopped.
    pub fn decision_receipt(
        &self,
        command_id: &str,
        expected_revision: u64,
        live: &LiveToolApproval,
        expected_identity_digest: &str,
        choice: ToolDecision,
    ) -> Result<Option<ToolApprovalSnapshot>> {
        let _gate = self.store().dispatch_guard().map_err(persist)?;
        current_core(self.store(), self.session)?;
        let command_digest = digest(&json!([
            "decide",
            self.session.instance(),
            expected_revision,
            live.id(),
            expected_identity_digest,
            choice
        ]))?;
        self.original(command_id, &command_digest)
    }

    /// One explicit User decision, authorization and response intent transaction.
    #[allow(clippy::too_many_arguments)]
    pub fn decide(
        &self,
        command_id: &str,
        expected_revision: u64,
        actor: &Actor,
        protocol: &CodexSession,
        live: &LiveToolApproval,
        expected_identity_digest: &str,
        choice: ToolDecision,
    ) -> Result<ToolApprovalSnapshot> {
        if *actor != Actor::User {
            return Err(denied("Only the user can decide a native tool request"));
        }
        let gate = self
            .managed
            .claimed_owner_guard(self.session, self.dispatch_id)?;
        let command_digest = digest(&json!([
            "decide",
            self.session.instance(),
            expected_revision,
            live.id(),
            expected_identity_digest,
            choice
        ]))?;
        if let Some(old) = self.original(command_id, &command_digest)? {
            return Ok(old);
        }
        self.live(protocol, live)?;
        let mut next = self.required()?;
        revision(expected_revision, next.revision)?;
        let record = self.match_record(&next, live)?;
        if expected_identity_digest != record.identity_digest || record.decision.is_some() {
            return Err(denied("Changed or already decided tool request"));
        }
        let ceiling = if choice == ToolDecision::ApproveOnce {
            Some(self.ceiling(&gate, &next.attempt, live)?)
        } else {
            None
        };
        let record = next.requests.get_mut(&live.id()).expect("checked");
        record.decision = Some(choice);
        if let Some((ceiling, scope)) = ceiling {
            record.user_scope = Some(scope);
            record.user_scope_command = Some(command_id.to_owned());
            record.authorized_effect = Some(record.effect_digest.clone());
            record.ceiling_revision = Some(ceiling.revision);
        }
        if choice == ToolDecision::Stop {
            record.validity = RequestValidity::Invalidated;
        } else {
            record.response = ResponseState::Intent;
        }
        self.commit(
            &gate,
            command_id,
            command_digest,
            next,
            "toolDecisionCommitted",
        )
    }
    pub fn prepare_response(
        &self,
        protocol: &mut CodexSession,
        live: &LiveToolApproval,
    ) -> Result<OutboundFrame> {
        let gate = self
            .managed
            .claimed_owner_guard(self.session, self.dispatch_id)?;
        self.live(protocol, live)?;
        let next = self.required()?;
        let record = self.match_record(&next, live)?;
        self.response_authority(&gate, &next.attempt, record, live)?;
        if record.response != ResponseState::Intent {
            return Err(denied("Response already claimed or unavailable"));
        }
        protocol
            .prepare_approval_reply(
                live.token.request(),
                record
                    .decision
                    .ok_or_else(|| denied("No user decision"))?
                    .native()?,
            )
            .map_err(persist)
    }
    /// Returns None for a known committed duplicate. An uncertain commit returns
    /// an error and MUST NOT issue a permit by reading its receipt afterward.
    pub fn claim_response(
        &self,
        command_id: &str,
        protocol: &CodexSession,
        live: &LiveToolApproval,
        frame: &OutboundFrame,
    ) -> Result<Option<ToolResponseClaim>> {
        self.claim_response_inner(command_id, protocol, live, frame, || Ok(()))
    }
    /// Synthetic failure boundary after durable commit and before returning a
    /// capability. No production caller may use this to inject execution.
    #[cfg(feature = "fixture-dispatch")]
    pub fn claim_response_with_ack_observer(
        &self,
        command_id: &str,
        protocol: &CodexSession,
        live: &LiveToolApproval,
        frame: &OutboundFrame,
        after_commit: impl FnOnce() -> Result<()>,
    ) -> Result<Option<ToolResponseClaim>> {
        self.claim_response_inner(command_id, protocol, live, frame, after_commit)
    }
    fn claim_response_inner(
        &self,
        command_id: &str,
        protocol: &CodexSession,
        live: &LiveToolApproval,
        frame: &OutboundFrame,
        after_commit: impl FnOnce() -> Result<()>,
    ) -> Result<Option<ToolResponseClaim>> {
        let gate = self
            .managed
            .claimed_owner_guard(self.session, self.dispatch_id)?;
        let command_digest = digest(&json!([
            "claim",
            self.session.instance(),
            live.id(),
            frame.digest()
        ]))?;
        if self.original(command_id, &command_digest)?.is_some() {
            return Ok(None);
        }
        self.live(protocol, live)?;
        protocol
            .validate_approval_reply_current(frame)
            .map_err(persist)?;
        let mut next = self.required()?;
        let record = self.match_record(&next, live)?;
        self.response_authority(&gate, &next.attempt, record, live)?;
        check_frame(live, record, frame)?;
        if record.response != ResponseState::Intent {
            return Err(denied("Native response already claimed"));
        }
        let claim_id = Uuid::new_v4();
        let wire_digest = frame.digest();
        let record = next.requests.get_mut(&live.id()).expect("checked");
        record.response = ResponseState::Claimed;
        record.claim_id = Some(claim_id);
        record.wire_digest = Some(wire_digest.clone());
        // No historical-receipt recovery can mint another live claim.
        self.commit(
            &gate,
            command_id,
            command_digest,
            next,
            "toolResponseClaimed",
        )?;
        after_commit()?;
        Ok(Some(ToolResponseClaim {
            owner: live.owner.clone(),
            approval_id: live.id(),
            claim_id,
            wire_digest,
            byte_count: frame.bytes().len(),
            queued: false,
            unusable: false,
        }))
    }
    /// Capacity refusal retains the exact unqueued frame/claim. Any other failure
    /// makes this live claim unusable; reconciliation never means retransmission.
    pub fn queue_response(
        &self,
        live: &LiveToolApproval,
        claim: &mut ToolResponseClaim,
        frame: &OutboundFrame,
        transport: &mut NativeTransport,
    ) -> Result<bool> {
        let gate = self
            .managed
            .claimed_owner_guard(self.session, self.dispatch_id)?;
        let snapshot = self.required()?;
        let record = self.match_record(&snapshot, live)?;
        self.response_authority(&gate, &snapshot.attempt, record, live)?;
        check_claim(live, claim, record)?;
        check_frame(live, record, frame)?;
        if claim.queued || claim.unusable || frame.digest() != claim.wire_digest {
            return Err(denied("Response queue ownership already used"));
        }
        check_launch(&snapshot.attempt, transport.launch_spec())?;
        let context = crate::context_delivery::ContextDeliveryService::new(self.store())
            .snapshot(
                snapshot.attempt.subject.run_id(),
                snapshot.attempt.subject.action_id(),
            )?
            .ok_or_else(|| denied("Approval context missing"))?;
        let physical = &context.record.binding.physical_workspace;
        let held = transport
            .directory_identity()
            .ok_or_else(|| denied("Approval runner has no inherited directory"))?;
        if held.device != physical.identity.device
            || held.inode != physical.identity.inode
            || held.created_ns != physical.identity.created_ns
        {
            return Err(denied(
                "Approval runner directory differs from the held workspace",
            ));
        }
        match transport.queue_control(frame) {
            Ok(()) => {
                claim.queued = true;
                Ok(true)
            }
            Err(TransportError::Busy) => Ok(false),
            Err(error) => {
                claim.unusable = true;
                Err(persist(error))
            }
        }
    }
    /// Called by NativeTransport only after its own live-callback validation.
    /// Return the managed dispatch guard through exactly one actual bounded write.
    pub fn write_guard(
        &self,
        live: &LiveToolApproval,
        claim: &ToolResponseClaim,
        chunk: &ChunkWrite<'_>,
    ) -> Result<DispatchGuard<'a>> {
        let guard = self
            .managed
            .claimed_owner_guard(self.session, self.dispatch_id)?;
        let next = self.required()?;
        let record = self.match_record(&next, live)?;
        self.response_authority(&guard, &next.attempt, record, live)?;
        check_claim(live, claim, record)?;
        if !claim.queued
            || claim.unusable
            || chunk.operation() != OutboundOperation::ApprovalReply
            || chunk.wire_digest() != claim.wire_digest
            || hash(chunk.frame_bytes()) != claim.wire_digest
            || !chunk.approval_reply().is_some_and(|m| {
                live.token.matches_reply(m)
                    && Some(m.choice()) == record.decision.and_then(|c| c.native().ok())
            })
        {
            return Err(denied(
                "Actual write differs from the exact authorized response",
            ));
        }
        check_launch(&next.attempt, chunk.source())?;
        // Repeat after all receipt/scope reads: expiry may pass while those
        // complete even though the dispatch gate prevents policy replacement.
        if record.decision == Some(ToolDecision::ApproveOnce) {
            self.managed.check_runtime_policy(&guard, &next.attempt)?;
        }
        Ok(guard)
    }
    /// Receipt is a transport observation, never tool success or startup Included.
    /// A late full receipt remains recordable after callback invalidation, but not
    /// by a replaced core; fresh-core reconciliation never recreates this claim.
    pub fn record_written(
        &self,
        command_id: &str,
        live: &LiveToolApproval,
        claim: &ToolResponseClaim,
        written: &FrameWritten,
    ) -> Result<ToolApprovalSnapshot> {
        let gate = self.store().dispatch_guard().map_err(persist)?;
        current_core(self.store(), self.session)?;
        let mut next = self.required()?;
        let record = self.match_record_any(&next, live)?;
        check_claim(live, claim, record)?;
        if !claim.queued
            || written.operation != OutboundOperation::ApprovalReply
            || written.wire_digest != claim.wire_digest
            || written.byte_count != claim.byte_count
            || written.binding.as_ref() != Some(&live.token.request().binding)
            || !written.approval_reply.as_ref().is_some_and(|m| {
                live.token.matches_reply(m)
                    && Some(m.choice()) == record.decision.and_then(|c| c.native().ok())
            })
            || written.first_control_sequence == 0
            || written.last_control_sequence < written.first_control_sequence
            || written.last_result_sequence == 0
        {
            return Err(denied(
                "Write receipt does not match the claimed approval reply",
            ));
        }
        let receipt = ResponseWritten {
            frame_id: written.frame_id,
            byte_count: written.byte_count,
            first_control_sequence: written.first_control_sequence,
            last_control_sequence: written.last_control_sequence,
            last_result_sequence: written.last_result_sequence,
        };
        let command_digest = digest(&json!(["written", live.id(), claim.claim_id, receipt]))?;
        if let Some(old) = self.original(command_id, &command_digest)? {
            return Ok(old);
        }
        let record = next.requests.get_mut(&live.id()).expect("checked");
        if let Some(previous) = &record.written {
            if previous != &receipt {
                return Err(denied("Conflicting full-write receipt"));
            }
            return Ok(next);
        }
        record.written = Some(receipt);
        record.response = ResponseState::Written;
        self.commit(
            &gate,
            command_id,
            command_digest,
            next,
            "toolResponseWritten",
        )
    }
    /// Trusted dispatcher passes only a matching adapter ApprovalResolved event.
    /// Public request IDs remain live; their raw strings are never persisted here.
    pub fn record_resolved(
        &self,
        command_id: &str,
        live: &LiveToolApproval,
        binding: &codeswitch_providers::session::TurnBinding,
        request_id: &codeswitch_providers::RequestId,
    ) -> Result<ToolApprovalSnapshot> {
        if binding != &live.token.request().binding
            || request_id != &live.token.request().request_id
        {
            return Err(denied("Resolution belongs to a different callback"));
        }
        self.invalidate(command_id, live, true)
    }
    /// Finish bookkeeping for a retained inspected callback after stopping,
    /// including failure of its initial observation commit. This requires the
    /// same current core and exact admitted evidence, but never revives native
    /// validity, authorizes a decision, or creates a response claim.
    pub fn record_interrupted_request(
        &self,
        command_id: &str,
        live: &LiveToolApproval,
    ) -> Result<ToolApprovalSnapshot> {
        let gate = self.store().dispatch_guard().map_err(persist)?;
        current_core(self.store(), self.session)?;
        let command_digest = digest(&json!([
            "interruptedRequest",
            self.session.instance(),
            live.id(),
            live.seed.identity_digest
        ]))?;
        if let Some(old) = self.original(command_id, &command_digest)? {
            return Ok(old);
        }
        let attempt = self.attempt()?;
        check_request(&attempt, &live.token)?;
        let mut next = self.snapshot()?.unwrap_or(ToolApprovalSnapshot {
            revision: 0,
            last_command_digest: String::new(),
            attempt,
            requests: BTreeMap::new(),
        });
        if next.requests.contains_key(&live.id()) {
            self.match_record_any(&next, live)?;
        } else {
            if next.requests.len() >= MAX_REQUESTS {
                return Err(invalid("Action approval capacity exhausted"));
            }
            next.requests.insert(live.id(), live.seed.clone());
        }
        let record = next.requests.get_mut(&live.id()).expect("checked");
        record.validity = RequestValidity::Interrupted;
        if record.response == ResponseState::Claimed {
            record.response = ResponseState::Uncertain;
        }
        self.commit(
            &gate,
            command_id,
            command_digest,
            next,
            "toolRequestInterrupted",
        )
    }
    /// Completion/expiry/cancellation/revocation stops remaining response writes.
    /// The owner must also cancel the runner; this method performs no native IO.
    pub fn invalidate(
        &self,
        command_id: &str,
        live: &LiveToolApproval,
        resolved: bool,
    ) -> Result<ToolApprovalSnapshot> {
        let gate = self.store().dispatch_guard().map_err(persist)?;
        current_core(self.store(), self.session)?;
        let command_digest = digest(&json!(["invalidate", live.id(), resolved]))?;
        if let Some(old) = self.original(command_id, &command_digest)? {
            return Ok(old);
        }
        let mut next = self.required()?;
        self.match_record_any(&next, live)?;
        let record = next.requests.get_mut(&live.id()).expect("checked");
        record.validity = RequestValidity::Invalidated;
        record.native_resolved |= resolved;
        if record.response == ResponseState::Claimed {
            record.response = ResponseState::Uncertain;
        }
        self.commit(
            &gate,
            command_id,
            command_digest,
            next,
            "toolRequestInvalidated",
        )
    }
    fn live(&self, protocol: &CodexSession, live: &LiveToolApproval) -> Result<()> {
        protocol
            .validate_approval_request_current(&live.token)
            .map_err(persist)?;
        self.deadline(live)?;
        check_request(&self.attempt()?, &live.token)
    }
    fn deadline(&self, live: &LiveToolApproval) -> Result<()> {
        if Instant::now() >= live.deadline || now() >= live.seed.deadline_ms {
            Err(denied("Tool approval expired"))
        } else {
            Ok(())
        }
    }
    fn required(&self) -> Result<ToolApprovalSnapshot> {
        self.snapshot()?
            .ok_or_else(|| invalid("No observed approval requests"))
    }
    fn match_record_any<'b>(
        &self,
        next: &'b ToolApprovalSnapshot,
        live: &LiveToolApproval,
    ) -> Result<&'b ToolApprovalRecord> {
        check_request(&next.attempt, &live.token)?;
        if next.attempt.core_instance != self.session.instance()
            || next.attempt.core_generation != self.session.generation()
        {
            return Err(denied("Historical approvals cannot authorize this core"));
        }
        let record = next
            .requests
            .get(&live.id())
            .ok_or_else(|| invalid("Unknown approval"))?;
        if record.identity_digest != live.seed.identity_digest
            || record.deadline_ms != live.seed.deadline_ms
        {
            return Err(denied("Retain the originally observed request"));
        }
        Ok(record)
    }
    fn match_record<'b>(
        &self,
        next: &'b ToolApprovalSnapshot,
        live: &LiveToolApproval,
    ) -> Result<&'b ToolApprovalRecord> {
        self.deadline(live)?;
        if serde_json::to_value(&next.attempt).map_err(persist)?
            != serde_json::to_value(self.attempt()?).map_err(persist)?
        {
            return Err(denied(
                "Stored approval admission differs from the current claimed attempt",
            ));
        }
        let record = self.match_record_any(next, live)?;
        if record.validity != RequestValidity::Pending || record.native_resolved {
            return Err(denied("Approval callback is no longer pending"));
        }
        Ok(record)
    }
    fn ceiling(
        &self,
        gate: &DispatchGuard<'_>,
        attempt: &AdmittedAttempt,
        live: &LiveToolApproval,
    ) -> Result<(
        ToolPolicyCeiling,
        crate::worker_tool_scope::WorkerToolScopePin,
    )> {
        self.managed.check_runtime_policy(gate, attempt)?;
        let policies: Policies = load(self.store(), POLICIES)?.unwrap_or_default();
        let ceiling = policies
            .entries
            .get(&policy_id(attempt.project_id, attempt.profile_id))
            .ok_or_else(|| denied("No qualified tool-policy ceiling"))?;
        let request = live.token.request();
        if live.seed.review["detailsOmitted"] == true
            || !request.accept_once_supported
            || ceiling.profile_hash != attempt.profile_hash
            || ceiling.project_id != attempt.project_id
            || ceiling.profile_id != attempt.profile_id
            || ceiling.admission_policy_revision != attempt.policy_revision
            || ceiling.expires_at_ms <= now()
            || (request.kind == ApprovalKind::FileChange
                && live.token.profile().access() != SessionAccess::WorkspaceWrite)
        {
            return Err(denied(
                "Exact effect is outside the qualified tool-policy ceiling",
            ));
        }
        validate_scope(request, live.token.profile())?;
        if !ceiling.effect_digests.contains(&live.seed.effect_digest) {
            let capabilities = ceiling.workspace_capabilities.as_ref().ok_or_else(|| {
                denied("Exact effect is outside the qualified tool-policy ceiling")
            })?;
            capabilities.validate()?;
            let registered = AdmissionService::new(self.store())
                .snapshot()?
                .profiles
                .get(&attempt.profile_id)
                .cloned()
                .ok_or_else(|| denied("Qualified profile is missing"))?;
            if attempt.managed_workspace.as_ref() != Some(&capabilities.workspace)
                || registered.working_directory != capabilities.physical_scope
                || registered.containment_evidence != capabilities.containment_evidence
                || registered.runtime_profile_evidence != capabilities.runtime_profile_evidence
                || registered.workspace_write != capabilities.workspace_write
            {
                return Err(denied(
                    "Capability scope differs from the current workspace/profile evidence",
                ));
            }
            validate_capability_effect(
                request,
                live.token.profile(),
                &capabilities.prior_user_scope,
                self.managed.workspace().directory_fd(),
            )?;
        }
        // Independent mandatory User ceiling, including exact-effect enrollment.
        let (pin, scope) = crate::worker_tool_scope::current_for_attempt(self.store(), attempt)?;
        validate_capability_effect(
            request,
            live.token.profile(),
            &scope,
            self.managed.workspace().directory_fd(),
        )?;
        Ok((ceiling.clone(), pin))
    }
    fn response_authority(
        &self,
        gate: &DispatchGuard<'_>,
        attempt: &AdmittedAttempt,
        record: &ToolApprovalRecord,
        live: &LiveToolApproval,
    ) -> Result<()> {
        self.deadline(live)?;
        if record.validity != RequestValidity::Pending || record.native_resolved {
            return Err(denied("Approval invalidated"));
        }
        match record.decision {
            Some(ToolDecision::ApproveOnce) => {
                self.original_positive_decision(attempt, record, live)?;
                let (ceiling, scope) = self.ceiling(gate, attempt, live)?;
                if record.user_scope.as_ref() != Some(&scope)
                    || record.ceiling_revision != Some(ceiling.revision)
                    || record.authorized_effect.as_deref() != Some(record.effect_digest.as_str())
                {
                    return Err(denied("Tool policy changed after user decision"));
                }
            }
            Some(ToolDecision::Deny) => {}
            _ => return Err(denied("No native response authorized")),
        }
        Ok(())
    }
    /// Reauthenticate the immutable User intent at every positive boundary. A
    /// genuine newer scope copied into a mutable request projection cannot renew
    /// an older decision. This historical proof never creates a live capability.
    fn original_positive_decision(
        &self,
        attempt: &AdmittedAttempt,
        record: &ToolApprovalRecord,
        live: &LiveToolApproval,
    ) -> Result<()> {
        let command = record
            .user_scope_command
            .as_deref()
            .filter(|c| !c.is_empty() && c.len() <= 256)
            .ok_or_else(|| denied("Original User decision proof is missing"))?;
        let proof = self
            .store()
            .read_native_tool_request_original(self.dispatch_id, command)
            .map_err(persist)?
            .ok_or_else(|| denied("Original User decision proof is missing"))?;
        let original: ToolApprovalSnapshot =
            serde_json::from_value(proof.projection).map_err(persist)?;
        let event = proof
            .events
            .first()
            .filter(|_| proof.events.len() == 1)
            .ok_or_else(|| denied("Original User decision evidence differs"))?;
        if original.revision == 0
            || proof.result.revision != original.revision
            || event.sequence == 0
            || proof.result.first_sequence != Some(event.sequence)
            || proof.result.last_sequence != Some(event.sequence)
            || Uuid::parse_str(&event.id)
                .map(|id| id.to_string())
                .ok()
                .as_deref()
                != Some(event.id.as_str())
            || event.project_id != attempt.project_id.to_string()
            || event.kind != "toolDecisionCommitted"
            || event.payload != json!({"dispatchId":self.dispatch_id,"revision":original.revision})
            || serde_json::to_value(&original.attempt).map_err(persist)?
                != serde_json::to_value(attempt).map_err(persist)?
        {
            return Err(denied("Original User decision evidence differs"));
        }
        let saved = original
            .requests
            .get(&record.id)
            .ok_or_else(|| denied("Original User decision request is missing"))?;
        let seed = &live.seed;
        if saved.id != seed.id
            || saved.identity_digest != seed.identity_digest
            || saved.request_digest != seed.request_digest
            || saved.item_digest != seed.item_digest
            || saved.native_identity_digest != seed.native_identity_digest
            || saved.effect_digest != seed.effect_digest
            || saved.review != seed.review
            || saved.deadline_ms != seed.deadline_ms
            || saved.validity != RequestValidity::Pending
            || saved.decision != Some(ToolDecision::ApproveOnce)
            || saved.response != ResponseState::Intent
            || saved.claim_id.is_some()
            || saved.wire_digest.is_some()
            || saved.written.is_some()
            || saved.native_resolved
            || saved.user_scope.is_none()
            || saved.user_scope_command.as_deref() != Some(command)
            || saved.user_scope != record.user_scope
            || saved.ceiling_revision != record.ceiling_revision
            || saved.authorized_effect != record.authorized_effect
            || saved.authorized_effect.as_deref() != Some(seed.effect_digest.as_str())
            || original.last_command_digest
                != digest(&json!([
                    "decide",
                    original.attempt.core_instance,
                    original.revision - 1,
                    seed.id,
                    seed.identity_digest,
                    ToolDecision::ApproveOnce
                ]))?
        {
            return Err(denied(
                "Original User decision does not authorize this scope and effect",
            ));
        }
        // The mutable projection must still name the exact original observation.
        if record.request_digest != saved.request_digest
            || record.item_digest != saved.item_digest
            || record.native_identity_digest != saved.native_identity_digest
            || record.effect_digest != saved.effect_digest
            || record.review != saved.review
        {
            return Err(denied(
                "Tool request differs from the original User decision",
            ));
        }
        Ok(())
    }
    fn original(&self, command: &str, digest: &str) -> Result<Option<ToolApprovalSnapshot>> {
        let original = receipt::<ToolApprovalSnapshot>(self.store(), &self.key(), command)?;
        if original
            .as_ref()
            .is_some_and(|p| p.last_command_digest != digest)
        {
            return Err(invalid("Conflicting approval command"));
        }
        Ok(original)
    }
    fn commit(
        &self,
        gate: &DispatchGuard<'_>,
        command: &str,
        digest: String,
        mut next: ToolApprovalSnapshot,
        kind: &str,
    ) -> Result<ToolApprovalSnapshot> {
        let expected = next.revision;
        next.revision = expected
            .checked_add(1)
            .ok_or_else(|| invalid("Revision exhausted"))?;
        next.last_command_digest = digest;
        let result = self
            .store()
            .commit_with_inventory_with_dispatch(
                gate,
                &self.key(),
                expected,
                command,
                &serde_json::to_value(&next).map_err(persist)?,
                &[NewEvent::new(
                    next.attempt.project_id.to_string(),
                    kind,
                    json!({"dispatchId":self.dispatch_id,"revision":next.revision}),
                )],
                &[],
                &[],
                &CommitInventory::project(&next.attempt.project_id.to_string(), 1),
            )
            .map_err(persist)?;
        if result.duplicate {
            return Err(denied(
                "Duplicate commit cannot create a new response owner",
            ));
        }
        Ok(next)
    }
}

/// Fresh-core journal repair only: pending callbacks become interrupted and any
/// unconfirmed claim stays uncertain. This never returns a live token or permit.
pub fn recover_fenced_requests(
    store: &Store,
    session: &CoreSession,
    dispatch_id: Uuid,
    command_id: &str,
) -> Result<Option<ToolApprovalSnapshot>> {
    let gate = store.dispatch_guard().map_err(persist)?;
    current_core(store, session)?;
    let key = format!("native.tool.requests.v1:{dispatch_id}");
    let command_digest = digest(&json!([
        "recover",
        session.instance(),
        session.generation(),
        dispatch_id
    ]))?;
    if let Some(old) = receipt::<ToolApprovalSnapshot>(store, &key, command_id)? {
        if old.last_command_digest != command_digest {
            return Err(invalid("Conflicting recovery command"));
        }
        return Ok(Some(old));
    }
    // A historical exact retry is returned above; a fresh repair derives its
    // project only from the authenticated original behind the observed row.
    let Some(mut next) = load_requests(store, dispatch_id)? else {
        return Ok(None);
    };
    if next.attempt.core_instance == session.instance()
        && next.attempt.core_generation == session.generation()
    {
        return Err(denied("Current core requests require live reconciliation"));
    }
    let expected = next.revision;
    for request in next.requests.values_mut() {
        request.validity = RequestValidity::Interrupted;
        if request.response == ResponseState::Claimed {
            request.response = ResponseState::Uncertain;
        }
    }
    next.revision = next
        .revision
        .checked_add(1)
        .ok_or_else(|| invalid("Revision exhausted"))?;
    next.last_command_digest = command_digest;
    store
        .commit_with_inventory_with_dispatch(
            &gate,
            &key,
            expected,
            command_id,
            &serde_json::to_value(&next).map_err(persist)?,
            &[NewEvent::new(
                next.attempt.project_id.to_string(),
                "toolApprovalsInterrupted",
                json!({"dispatchId":dispatch_id}),
            )],
            &[],
            &[],
            &CommitInventory::project(&next.attempt.project_id.to_string(), 1),
        )
        .map_err(persist)?;
    Ok(Some(next))
}
fn check_request(attempt: &AdmittedAttempt, token: &ValidatedApprovalRequest) -> Result<()> {
    let binding = &token.request().binding;
    if binding.core_instance != attempt.core_instance.to_string()
        || binding.core_generation != attempt.core_generation
        || binding.run_id != attempt.subject.run_id().to_string()
        || binding.action_id != attempt.subject.action_id().to_string()
        || binding.dispatch_id != attempt.dispatch_id.to_string()
        || hash(&serde_json::to_vec(binding).map_err(persist)?) != attempt.intent_digest
        || token.profile().digest() != attempt.profile_hash
    {
        return Err(denied(
            "Native approval differs from its exact admitted action/profile/context",
        ));
    }
    Ok(())
}
fn check_frame(
    live: &LiveToolApproval,
    record: &ToolApprovalRecord,
    frame: &OutboundFrame,
) -> Result<()> {
    if frame.operation() != OutboundOperation::ApprovalReply
        || !frame.approval_reply().is_some_and(|m| {
            live.token.matches_reply(m)
                && Some(m.choice()) == record.decision.and_then(|d| d.native().ok())
        })
    {
        return Err(denied(
            "Response does not match the exact user decision and live session",
        ));
    }
    Ok(())
}
fn check_claim(
    live: &LiveToolApproval,
    claim: &ToolResponseClaim,
    record: &ToolApprovalRecord,
) -> Result<()> {
    if !Arc::ptr_eq(&live.owner, &claim.owner)
        || live.id() != claim.approval_id
        || record.claim_id != Some(claim.claim_id)
        || record.wire_digest.as_deref() != Some(claim.wire_digest.as_str())
    {
        return Err(denied("Wrong native response claim"));
    }
    Ok(())
}
fn check_launch(attempt: &AdmittedAttempt, launch: &codeswitch_runner::RunnerLaunch) -> Result<()> {
    let binding = &launch.binding;
    if attempt.launch_command_digest.as_deref()
        != Some(launch_command_digest(&launch.command, &launch.policy)?.as_str())
        || binding.core_instance != attempt.core_instance
        || binding.core_generation != attempt.core_generation
        || binding.run_id != attempt.subject.run_id()
        || binding.action_id != attempt.subject.action_id()
        || binding.dispatch_id != attempt.dispatch_id
        || binding.runner_instance != attempt.runner_instance
        || hash(
            &serde_json::to_vec(&codeswitch_providers::session::TurnBinding {
                core_instance: binding.core_instance.to_string(),
                core_generation: binding.core_generation,
                run_id: binding.run_id.to_string(),
                action_id: binding.action_id.to_string(),
                dispatch_id: binding.dispatch_id.to_string(),
                authority_digest: binding.authority_digest.clone(),
            })
            .map_err(persist)?,
        ) != attempt.intent_digest
        || binding.scope
            != (codeswitch_runner::RunnerScope::ProjectWriter {
                generation: attempt.subject.generation(),
            })
    {
        return Err(denied(
            "Approval transport differs from the admitted launch",
        ));
    }
    Ok(())
}
fn effect(request: &SessionApproval) -> Result<ToolEffect> {
    match request.kind {
        ApprovalKind::Command => Ok(ToolEffect::Command {
            command: request
                .command
                .clone()
                .ok_or_else(|| denied("Missing command"))?,
            cwd: request
                .cwd
                .clone()
                .ok_or_else(|| denied("Missing command directory"))?,
        }),
        ApprovalKind::FileChange => Ok(ToolEffect::FileChanges {
            changes: request
                .file_changes
                .iter()
                .map(|c| (c.path.clone(), c.kind.clone(), c.diff.clone()))
                .collect(),
        }),
        _ => Err(denied("Unsupported tool approval kind")),
    }
}

fn validate_capability_effect(
    request: &SessionApproval,
    profile: &SessionProfile,
    scope: &PriorUserToolScope,
    workspace_fd: std::os::fd::BorrowedFd<'_>,
) -> Result<()> {
    match request.kind {
        ApprovalKind::Command => {
            let allowed = scope
                .commands
                .as_ref()
                .ok_or_else(|| denied("Command capability is absent"))?;
            let command = request
                .command
                .as_deref()
                .ok_or_else(|| denied("Command is absent"))?;
            if command.is_empty()
                || command.len() > allowed.max_command_bytes
                || command
                    .chars()
                    .any(|c| c.is_control() && c != '\n' && c != '\t')
                || request.cwd.as_deref() != profile.cwd().to_str()
            {
                return Err(denied("Command exceeds its qualified capability"));
            }
            // All-effects containment is explicitly required by validate(). No shell
            // text is interpreted as a safety proof or a new permission grant here.
        }
        ApprovalKind::FileChange => {
            let allowed = scope
                .file_changes
                .as_ref()
                .ok_or_else(|| denied("File capability is absent"))?;
            if request.file_changes.is_empty()
                || request.file_changes.len() > allowed.max_files
                || profile.access() != SessionAccess::WorkspaceWrite
            {
                return Err(denied("File effect exceeds its qualified capability"));
            }
            let mut total = 0usize;
            let mut paths = BTreeSet::new();
            for change in &request.file_changes {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Kind {
                    #[serde(rename = "type")]
                    mutation: FileMutation,
                }
                let kind: Kind = serde_json::from_str(&change.kind).map_err(|_| {
                    denied("File mutation has unsupported rename/permission semantics")
                })?;
                total = total
                    .checked_add(change.diff.len())
                    .ok_or_else(|| denied("File effect is oversized"))?;
                if !allowed.allowed.contains(&kind.mutation)
                    || total > allowed.max_total_diff_bytes
                    || unsupported_patch_metadata(&change.diff)
                {
                    return Err(denied(
                        "File mutation or patch is outside its qualified scope",
                    ));
                }
                let path = Path::new(&change.path);
                let relative = if path.is_absolute() {
                    path.strip_prefix(profile.cwd())
                        .map_err(|_| denied("File is outside the qualified workspace"))?
                } else {
                    path
                };
                let text = relative
                    .to_str()
                    .ok_or_else(|| denied("Unsupported file path"))?;
                if text.is_empty()
                    || text.len() > 4096
                    || text.contains('\\')
                    || text.chars().any(char::is_control)
                    || text.split('/').count() > 32
                    || text.split('/').any(|part| {
                        part.is_empty()
                            || part == "."
                            || part == ".."
                            || part
                                .trim_end_matches([' ', '.'])
                                .eq_ignore_ascii_case(".git")
                            || part.to_ascii_lowercase().starts_with(".codeswitch-")
                    })
                    || !relative
                        .components()
                        .all(|part| matches!(part, Component::Normal(_)))
                    || !paths.insert(text.to_owned())
                {
                    return Err(denied("Unsupported, duplicate or protected file path"));
                }
                verify_regular_effect_path(workspace_fd, text, kind.mutation)?;
            }
        }
        _ => return Err(denied("Unsupported workspace capability effect")),
    }
    Ok(())
}

fn unsupported_patch_metadata(diff: &str) -> bool {
    // These forms are unsupported, not parsed into privileges. Exact native file
    // effect enforcement is still required for all accepted content and races.
    diff.contains('\0')
        || diff.lines().any(|line| {
            [
                "old mode ",
                "new mode ",
                "new file mode ",
                "deleted file mode ",
                "rename from ",
                "rename to ",
                "copy from ",
                "copy to ",
                "similarity index ",
                "dissimilarity index ",
                "GIT binary patch",
                "Binary files ",
            ]
            .iter()
            .any(|prefix| line.starts_with(prefix))
        })
}

fn verify_regular_effect_path(
    root: std::os::fd::BorrowedFd<'_>,
    relative: &str,
    mutation: FileMutation,
) -> Result<()> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let components = relative.split('/').collect::<Vec<_>>();
    let mut held: Option<OwnedFd> = None;
    for (index, component) in components.iter().enumerate() {
        let last = index + 1 == components.len();
        let name =
            std::ffi::CString::new(*component).map_err(|_| denied("Unsupported file path"))?;
        let flags = libc::O_RDONLY
            | libc::O_NOFOLLOW
            | libc::O_CLOEXEC
            | libc::O_NONBLOCK
            | if last { 0 } else { libc::O_DIRECTORY };
        // Every existing component is opened relative to a held directory, never
        // by following a symlink or recanonicalizing a provider-controlled path.
        let fd = unsafe {
            libc::openat(
                held.as_ref().map_or(root.as_raw_fd(), AsRawFd::as_raw_fd),
                name.as_ptr(),
                flags,
            )
        };
        if fd < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::NotFound && mutation == FileMutation::Add {
                // Missing descendants are syntax-checked above. Actual creation
                // must enforce the qualified boundary despite subsequent races.
                return Ok(());
            }
            return Err(denied(
                "File effect has a missing, redirected or unavailable path",
            ));
        }
        let opened = unsafe { OwnedFd::from_raw_fd(fd) };
        if last {
            let mut metadata = std::mem::MaybeUninit::<libc::stat>::uninit();
            if unsafe { libc::fstat(opened.as_raw_fd(), metadata.as_mut_ptr()) } != 0 {
                return Err(denied("File identity could not be observed"));
            }
            let metadata = unsafe { metadata.assume_init() };
            if mutation == FileMutation::Add
                || metadata.st_mode & libc::S_IFMT != libc::S_IFREG
                || metadata.st_nlink != 1
            {
                return Err(denied("File effect requires a single-link regular file"));
            }
        }
        held = Some(opened);
    }
    Ok(())
}

fn validate_scope(request: &SessionApproval, profile: &SessionProfile) -> Result<()> {
    if request.kind == ApprovalKind::Command && request.cwd.as_deref() != profile.cwd().to_str() {
        return Err(denied("Command cwd differs from its qualified profile"));
    }
    for change in &request.file_changes {
        let path = Path::new(&change.path);
        if path.as_os_str().is_empty()
            || path.components().any(|c| matches!(c, Component::ParentDir))
            || (path.is_absolute() && !path.starts_with(profile.cwd()))
        {
            return Err(denied("File effect is outside the qualified workspace"));
        }
    }
    Ok(())
}
fn native_identity(request: &SessionApproval) -> Result<String> {
    digest(&json!([
        request.request_id,
        request.native_session_id,
        request.native_turn_id,
        request.item_id,
        request.callback_id
    ]))
}
fn request_identity(request: &SessionApproval, profile: &SessionProfile) -> Result<String> {
    digest(&json!([
        request.binding,
        native_identity(request)?,
        request.request_digest,
        request.item_digest,
        profile.digest(),
        effect(request)?.digest()?,
        request.accept_once_supported
    ]))
}
fn policy_id(project: Uuid, profile: Uuid) -> String {
    format!("{project}:{profile}")
}
fn current_core(store: &Store, session: &CoreSession) -> Result<()> {
    let current = ExecutionAuthority::new(store).snapshot()?;
    if current.core_instance != Some(session.instance())
        || current.core_generation != session.generation()
    {
        return Err(denied("Tool approvals belong to a fenced core"));
    }
    Ok(())
}
fn load_requests(store: &Store, dispatch_id: Uuid) -> Result<Option<ToolApprovalSnapshot>> {
    let key = format!("native.tool.requests.v1:{dispatch_id}");
    let Some(projection) = authenticated_row(store, &key)? else {
        return Ok(None);
    };
    let snapshot: ToolApprovalSnapshot =
        serde_json::from_value(projection.value).map_err(persist)?;
    if snapshot.revision != projection.revision
        || snapshot.attempt.dispatch_id != dispatch_id
        || snapshot.requests.len() > MAX_REQUESTS
        || snapshot
            .requests
            .iter()
            .any(|(id, record)| id != &record.id)
    {
        return Err(persist(
            "Tool approval projection identity/revision is inconsistent",
        ));
    }
    Ok(Some(snapshot))
}
fn load<T: serde::de::DeserializeOwned>(store: &Store, key: &str) -> Result<Option<T>> {
    authenticated_row(store, key)?
        .map(|p| {
            if p.value["revision"].as_u64() != Some(p.revision) {
                return Err(persist("Tool policy projection revision mismatch"));
            }
            serde_json::from_value(p.value).map_err(persist)
        })
        .transpose()
}
fn receipt<T: serde::de::DeserializeOwned>(
    store: &Store,
    key: &str,
    command: &str,
) -> Result<Option<T>> {
    original_evidence(store, key, command)?
        .map(|v| serde_json::from_value(v.projection).map_err(persist))
        .transpose()
}
fn original_evidence(
    store: &Store,
    key: &str,
    command: &str,
) -> Result<Option<codeswitch_storage::CommandEvidence>> {
    if key == POLICIES {
        return store
            .read_native_tool_policy_original(command)
            .map_err(persist);
    }
    let dispatch = key
        .strip_prefix("native.tool.requests.v1:")
        .and_then(|id| {
            Uuid::parse_str(id)
                .ok()
                .filter(|parsed| !parsed.is_nil() && parsed.to_string() == id)
        })
        .ok_or_else(|| invalid("Invalid tool approval record family"))?;
    store
        .read_native_tool_request_original(dispatch, command)
        .map_err(persist)
}
/// Authenticate the original bytes behind the observed public row. This does
/// not certify protected latestness or reconstruct a live callback/qualification.
fn authenticated_row(store: &Store, key: &str) -> Result<Option<codeswitch_storage::Projection>> {
    let projection = store.load_projection(key).map_err(persist)?;
    let latest = store.latest_command_id(key).map_err(persist)?;
    let Some(projection) = projection else {
        if latest.is_some() {
            return Err(persist("Tool original exists without its projection"));
        }
        return Ok(None);
    };
    let command = latest.ok_or_else(|| persist("Tool projection has no original provenance"))?;
    let original = original_evidence(store, key, &command)?
        .ok_or_else(|| persist("Tool original provenance is unavailable"))?;
    if original.result.revision != projection.revision || original.projection != projection.value {
        return Err(persist("Tool projection differs from its exact original"));
    }
    Ok(Some(projection))
}
fn revision(expected: u64, actual: u64) -> Result<()> {
    if expected != actual {
        Err(Error::StaleRevision { expected, actual })
    } else {
        Ok(())
    }
}
fn digest(value: &Value) -> Result<String> {
    Ok(hash(&serde_json::to_vec(value).map_err(persist)?))
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn now() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}
fn persist(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}
fn denied(message: &str) -> Error {
    Error::Permission(message.into())
}
fn invalid(message: &str) -> Error {
    Error::InvalidInput(message.into())
}
