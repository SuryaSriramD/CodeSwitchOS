//! Durable broker bookkeeping, not permission to execute a native process.
//!
//! Inputs are Rust-only and deliberately do not implement `Deserialize`. No
//! renderer command, model tool, or provider payload may mint a core session or
//! supply an observed proof. The trusted runner must establish those facts.
use crate::{Error, Result};
use codeswitch_providers::ProviderKind;
use codeswitch_storage::{
    CommitInventory, InventoryAttribution, InventoryOwnership, NewEvent, ProjectionGuard,
    ProjectionUpdate, Store,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};
use uuid::Uuid;

#[path = "execution_checks.rs"]
pub(crate) mod checks;
pub use checks::CheckExecutionRun;
#[path = "execution_application.rs"]
pub(crate) mod application;
#[path = "execution_continuity.rs"]
pub mod continuity;
#[path = "direct_chat.rs"]
pub mod direct_chat;
#[path = "execution_reservations.rs"]
pub mod reservations;
#[path = "source_control/ownership.rs"]
pub(crate) mod scm;

pub(crate) const KEY: &str = "execution.authority.v1";
const EVENTS: &str = "application:execution";

/// Constructed only by a committed startup. Never exposed through desktop IPC.
#[derive(Debug, Clone)]
pub struct CoreSession {
    instance: Uuid,
    generation: u64,
}

impl CoreSession {
    pub fn instance(&self) -> Uuid {
        self.instance
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }
}

#[derive(Debug)]
pub struct CoreStarted {
    pub session: CoreSession,
    pub receipt: ExecutionReceipt,
}

/// A receipt is evidence of bookkeeping, never a reusable dispatch permit.
#[derive(Debug, Clone)]
pub struct ExecutionReceipt {
    pub snapshot: ExecutionSnapshot,
    pub duplicate: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhysicalIdentity {
    pub device: u64,
    pub inode: u64,
    pub created_ns: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhysicalScope {
    pub canonical_path: PathBuf,
    pub identity: PhysicalIdentity,
    /// Root through filesystem root. Detects identity overlap through aliases.
    pub ancestors: Vec<PhysicalIdentity>,
}

impl PhysicalScope {
    pub(crate) fn observe(path: &Path) -> Result<Self> {
        let canonical_path = path
            .canonicalize()
            .map_err(|_| Error::InvalidInput("Workspace must exist".into()))?;
        let mut ancestors = Vec::new();
        for ancestor in canonical_path.ancestors() {
            ancestors.push(identity(ancestor)?);
        }
        let identity = ancestors
            .first()
            .cloned()
            .ok_or_else(|| Error::InvalidInput("Workspace has no physical identity".into()))?;
        // Catch a root/path replacement during observation. The native runner
        // must also hold/revalidate its directory handle at dispatch.
        if identity != self::identity(&canonical_path)? {
            return Err(Error::Permission(
                "Workspace changed while observing its identity".into(),
            ));
        }
        Ok(Self {
            canonical_path,
            identity,
            ancestors,
        })
    }

    pub(crate) fn verify(&self) -> Result<()> {
        if Self::observe(&self.canonical_path)? != *self {
            return Err(Error::Permission(
                "Workspace path, identity or ancestry changed; reconciliation is required".into(),
            ));
        }
        Ok(())
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.canonical_path.starts_with(&other.canonical_path)
            || other.canonical_path.starts_with(&self.canonical_path)
            || self.ancestors.contains(&other.identity)
            || other.ancestors.contains(&self.identity)
    }
}

fn identity(path: &Path) -> Result<PhysicalIdentity> {
    let file = File::open(path)
        .map_err(|_| Error::Permission("Workspace identity cannot be observed".into()))?;
    let metadata = file.metadata().map_err(persistence)?;
    if !metadata.is_dir() {
        return Err(Error::InvalidInput(
            "Workspace scope must be a directory".into(),
        ));
    }
    let created = metadata
        .created()
        .map_err(|_| Error::Permission("Filesystem lacks the required creation identity".into()))?
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Permission("Unsupported filesystem creation timestamp".into()))?;
    let created_ns = u64::try_from(created.as_nanos())
        .map_err(|_| Error::Permission("Unsupported filesystem creation timestamp".into()))?;
    Ok(PhysicalIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
        created_ns,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionBinding {
    pub id: Uuid,
    pub generation: u64,
    pub provider: ProviderKind,
    pub account_fingerprint: String,
    pub runtime_version: String,
    pub configuration_digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorBinding {
    pub team_id: Uuid,
    pub generation: u64,
    pub approved_plan_revision: u64,
}

/// Immutable provenance. It does not attest that these bindings are currently
/// eligible: live admission/budget/connection transactions are still required.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunBindings {
    pub assignment_id: Uuid,
    pub assignment_generation: u64,
    pub connection: ConnectionBinding,
    pub supervisor: Option<SupervisorBinding>,
    pub policy_revision: u64,
    pub runner_instance: Uuid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LeaseState {
    Held,
    ReconciliationRequired,
    Released,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DurableWriterLease {
    pub generation: u64,
    pub admitted_core_generation: u64,
    pub scope: PhysicalScope,
    pub state: LeaseState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExecutionActionState {
    Prepared,
    Dispatched,
    Unknown,
    Succeeded,
    Failed,
    NotExecuted,
}

impl ExecutionActionState {
    fn terminal(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::NotExecuted)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActionKind {
    ModelAttempt,
    ToolAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionAction {
    pub id: Uuid,
    pub kind: ActionKind,
    pub state: ExecutionActionState,
    pub dispatch_id: Option<Uuid>,
    pub result_evidence: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionRun {
    pub id: Uuid,
    pub bindings: RunBindings,
    pub lease: DurableWriterLease,
    pub actions: BTreeMap<Uuid, ExecutionAction>,
    pub release_evidence: Option<ReleaseEvidence>,
}

/// A supervisor has no assignment or project writer. Phase is explicit so an
/// initial planning turn never needs an invented approved plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum SupervisorRunPhase {
    Planning {
        objective_revision: u64,
        draft_revision: u64,
    },
    Review {
        approved_plan_revision: u64,
    },
}

/// Immutable provenance only. Current plan/account/policy/spending admission is
/// a separate operation; these values cannot certify their own eligibility.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SupervisorRunBindings {
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub supervisor_id: Uuid,
    pub team_id: Uuid,
    pub supervisor_generation: u64,
    pub phase: SupervisorRunPhase,
    pub connection: ConnectionBinding,
    pub policy_revision: u64,
    pub runner_instance: Uuid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SupervisorRunState {
    Active,
    ReconciliationRequired,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SupervisorCloseEvidence {
    pub runner_stopped_evidence: Uuid,
    /// Includes pending broker requests/outbox effects, even without a checkout.
    pub effects_reconciled_evidence: Uuid,
    pub observing_core_generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SupervisorExecutionRun {
    pub id: Uuid,
    pub bindings: SupervisorRunBindings,
    pub generation: u64,
    pub admitted_core_generation: u64,
    pub state: SupervisorRunState,
    pub actions: BTreeMap<Uuid, ExecutionAction>,
    pub close_evidence: Option<SupervisorCloseEvidence>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorActionTarget {
    pub run_id: Uuid,
    pub generation: u64,
    pub runner_instance: Uuid,
    pub action_id: Uuid,
    pub dispatch_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorActionResultProof {
    target: SupervisorActionTarget,
    outcome: ObservedOutcome,
    evidence_id: Uuid,
    observing_core_generation: u64,
}

impl SupervisorActionResultProof {
    pub fn observed(
        session: &CoreSession,
        target: SupervisorActionTarget,
        outcome: ObservedOutcome,
        evidence_id: Uuid,
    ) -> Self {
        Self {
            target,
            outcome,
            evidence_id,
            observing_core_generation: session.generation,
        }
    }
}

/// Construct only after observing runner/descendant stop and reconciling all
/// broker effects. Exit status or a model completion message is insufficient.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorReconciliationProof {
    run_id: Uuid,
    generation: u64,
    runner_instance: Uuid,
    evidence: SupervisorCloseEvidence,
}

impl SupervisorReconciliationProof {
    pub fn observed(
        session: &CoreSession,
        run_id: Uuid,
        generation: u64,
        runner_instance: Uuid,
        runner_stopped_evidence: Uuid,
        effects_reconciled_evidence: Uuid,
    ) -> Self {
        Self {
            run_id,
            generation,
            runner_instance,
            evidence: SupervisorCloseEvidence {
                runner_stopped_evidence,
                effects_reconciled_evidence,
                observing_core_generation: session.generation,
            },
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionSnapshot {
    pub revision: u64,
    pub core_generation: u64,
    pub core_instance: Option<Uuid>,
    pub last_writer_generation: u64,
    pub runs: BTreeMap<Uuid, ExecutionRun>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) scm_runs: BTreeMap<Uuid, scm::ScmExecutionRun>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) direct_chat_runs: BTreeMap<Uuid, direct_chat::DirectChatExecutionRun>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub check_runs: BTreeMap<Uuid, CheckExecutionRun>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) application_runs: BTreeMap<Uuid, application::ApplicationExecutionRun>,
    /// Additive migration: old worker snapshots remain worker-only. Empty new
    /// fields are omitted so original worker receipt serialization is stable.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub supervisor_runs: BTreeMap<Uuid, SupervisorExecutionRun>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub last_supervisor_run_generation: u64,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// Exact correlation expected from the trusted native runner, including a
/// dispatch ID when one was durably prepared for sending.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionTarget {
    pub run_id: Uuid,
    pub writer_generation: u64,
    pub runner_instance: Uuid,
    pub action_id: Uuid,
    pub dispatch_id: Option<Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ObservedOutcome {
    Succeeded,
    Failed,
    NotExecuted,
}

/// Rust-only observation supplied by the trusted runner/reconciler. A worker's
/// prose, timeout or missing message is not such an observation.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionResultProof {
    target: ActionTarget,
    outcome: ObservedOutcome,
    evidence_id: Uuid,
    observing_core_generation: u64,
}

impl ActionResultProof {
    pub fn observed(
        session: &CoreSession,
        target: ActionTarget,
        outcome: ObservedOutcome,
        evidence_id: Uuid,
    ) -> Self {
        Self {
            target,
            outcome,
            evidence_id,
            observing_core_generation: session.generation,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseEvidence {
    pub runner_stopped_evidence: Uuid,
    pub workspace_reconciled_evidence: Uuid,
    pub observing_core_generation: u64,
}

/// Construct only after independently observing descendant quiescence AND
/// reconciling the workspace. The constructor observes the supplied path; the
/// commit matches it against the recorded identity and rechecks it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReconciliationProof {
    run_id: Uuid,
    writer_generation: u64,
    runner_instance: Uuid,
    scope: PhysicalScope,
    evidence: ReleaseEvidence,
}

impl ReconciliationProof {
    pub fn observed(
        session: &CoreSession,
        run_id: Uuid,
        writer_generation: u64,
        runner_instance: Uuid,
        root: &Path,
        runner_stopped_evidence: Uuid,
        workspace_reconciled_evidence: Uuid,
    ) -> Result<Self> {
        Ok(Self {
            run_id,
            writer_generation,
            runner_instance,
            scope: PhysicalScope::observe(root)?,
            evidence: ReleaseEvidence {
                runner_stopped_evidence,
                workspace_reconciled_evidence,
                observing_core_generation: session.generation,
            },
        })
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ExecutionOperation {
    RegisterSupervisor {
        run_id: Uuid,
        bindings: SupervisorRunBindings,
    },
    PrepareSupervisorAction {
        run_id: Uuid,
        generation: u64,
        action_id: Uuid,
        kind: ActionKind,
    },
    MarkSupervisorDispatched {
        run_id: Uuid,
        generation: u64,
        action_id: Uuid,
        dispatch_id: Uuid,
    },
    MarkSupervisorUnknown {
        target: SupervisorActionTarget,
    },
    /// Fence only: no action cancellation proof, close, capacity release or
    /// descendant/effect reconciliation is implied.
    FenceSupervisor {
        run_id: Uuid,
        generation: u64,
        runner_instance: Uuid,
    },
    RecordSupervisorResult {
        proof: SupervisorActionResultProof,
    },
    ReconcileSupervisor {
        proof: SupervisorReconciliationProof,
    },
    ReserveWriter {
        run_id: Uuid,
        root: PathBuf,
        bindings: RunBindings,
    },
    PrepareAction {
        run_id: Uuid,
        writer_generation: u64,
        action_id: Uuid,
        kind: ActionKind,
    },
    MarkDispatched {
        run_id: Uuid,
        writer_generation: u64,
        action_id: Uuid,
        dispatch_id: Uuid,
    },
    MarkUnknown {
        target: ActionTarget,
    },
    RecordResult {
        proof: ActionResultProof,
    },
    ReconcileAndRelease {
        proof: ReconciliationProof,
    },
}

/// No actor string or renderer-supplied authority, and intentionally no Deserialize.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionCommand {
    pub command_id: String,
    pub expected_revision: u64,
    pub operation: ExecutionOperation,
}

#[derive(Serialize, Deserialize)]
struct StoredExecution {
    snapshot: ExecutionSnapshot,
    digest: String,
}

pub struct ExecutionAuthority<'a> {
    store: &'a Store,
}

impl<'a> ExecutionAuthority<'a> {
    pub fn new(store: &'a Store) -> Self {
        Self { store }
    }

    /// Prepare the exact companion projection for admission's atomic commit.
    /// This performs no mutation and cannot return a dispatch permit. Only
    /// MarkDispatched variants enter this path; all normal transition checks run.
    pub(crate) fn dispatch_update(
        &self,
        session: &CoreSession,
        command: &ExecutionCommand,
    ) -> Result<(ProjectionUpdate, NewEvent)> {
        if !matches!(
            command.operation,
            ExecutionOperation::MarkDispatched { .. }
                | ExecutionOperation::MarkSupervisorDispatched { .. }
        ) {
            return Err(Error::InvalidInput(
                "Admission can only stage a dispatch intent".into(),
            ));
        }
        let mut next = self.snapshot()?;
        validate_session(&next, session)?;
        if next.revision != command.expected_revision {
            return Err(Error::StaleRevision {
                expected: command.expected_revision,
                actual: next.revision,
            });
        }
        transition(&mut next, session, &command.operation)?;
        next.revision = next
            .revision
            .checked_add(1)
            .ok_or_else(|| Error::InvalidState("Execution revision exhausted".into()))?;
        let value = serde_json::to_value(StoredExecution {
            snapshot: next,
            digest: digest(&(session.instance, session.generation, command))?,
        })
        .map_err(persistence)?;
        Ok((
            ProjectionUpdate {
                key: KEY.into(),
                expected_revision: command.expected_revision,
                value,
            },
            NewEvent::new(
                EVENTS,
                "executionAuthorityChanged",
                serde_json::json!({"coreGeneration":session.generation,"operation":command.operation}),
            ),
        ))
    }

    pub fn snapshot(&self) -> Result<ExecutionSnapshot> {
        self.snapshot_observing(|| {})
    }

    fn snapshot_observing(&self, mut after_load: impl FnMut()) -> Result<ExecutionSnapshot> {
        // Companion reservation records and the execution projection are
        // committed atomically, but separate observer reads can straddle that
        // commit. Authenticate only a stable revision. In particular, do not
        // report a forged reservation when its owner just finished normally.
        // No dispatch lock is acquired here: mutation callers may already own it.
        let mut changed = (0, 0);
        for _ in 0..4 {
            let projection = self.store.load_projection(KEY).map_err(persistence)?;
            let expected = projection.as_ref().map_or(0, |p| p.revision);
            after_load();
            let result = self.authenticate_snapshot(projection.as_ref());
            let after = self.store.load_projection(KEY).map_err(persistence)?;
            let actual = after.as_ref().map_or(0, |p| p.revision);
            // Compare presence and complete contents, including core instance
            // and generation, not only its numeric revision.
            if projection == after {
                // Stable authentication failures stay failures. This is not an
                // error retry or permission bypass; only a changed revision retries.
                return result;
            }
            changed = (expected, actual);
        }
        Err(Error::StaleRevision {
            expected: changed.0,
            actual: changed.1,
        })
    }

    fn authenticate_snapshot(
        &self,
        projection: Option<&codeswitch_storage::Projection>,
    ) -> Result<ExecutionSnapshot> {
        let Some(projection) = projection else {
            let empty = ExecutionSnapshot::default();
            checks::authenticate_reservations(self.store, &empty)?;
            application::authenticate_reservations(self.store, &empty)?;
            scm::authenticate_reservations(self.store, &empty)?;
            direct_chat::authenticate_reservations(self.store, &empty)?;
            return Ok(empty);
        };
        let stored: StoredExecution =
            serde_json::from_value(projection.value.clone()).map_err(persistence)?;
        if stored.snapshot.revision != projection.revision {
            return Err(Error::Persistence(
                "Execution authority revision is inconsistent".into(),
            ));
        }
        checks::authenticate_reservations(self.store, &stored.snapshot)?;
        application::authenticate_reservations(self.store, &stored.snapshot)?;
        scm::authenticate_reservations(self.store, &stored.snapshot)?;
        direct_chat::authenticate_reservations(self.store, &stored.snapshot)?;
        Ok(stored.snapshot)
    }

    /// A new startup fences all preceding core tokens. Opening a Store is not a
    /// startup; call this explicitly once per actual core lifecycle.
    pub fn begin_core(&self, command_id: &str, expected_revision: u64) -> Result<CoreStarted> {
        validate_command_id(command_id)?;
        let digest = digest(&("beginCore", command_id, expected_revision))?;
        if let Some(receipt) = self.receipt(command_id, &digest)? {
            return self.started(receipt);
        }
        let mut next = self.snapshot()?;
        if next.revision != expected_revision {
            if let Some(receipt) = self.receipt(command_id, &digest)? {
                return self.started(receipt);
            }
            return Err(Error::StaleRevision {
                expected: expected_revision,
                actual: next.revision,
            });
        }
        next.core_generation = next
            .core_generation
            .checked_add(1)
            .ok_or_else(|| Error::InvalidState("Core generation exhausted".into()))?;
        next.core_instance = Some(Uuid::new_v4());
        for run in next
            .runs
            .values_mut()
            .filter(|run| run.lease.state != LeaseState::Released)
        {
            run.lease.state = LeaseState::ReconciliationRequired;
            for action in run
                .actions
                .values_mut()
                .filter(|action| action.state == ExecutionActionState::Dispatched)
            {
                action.state = ExecutionActionState::Unknown;
            }
        }
        for run in next
            .check_runs
            .values_mut()
            .filter(|r| r.lease.state != LeaseState::Released)
        {
            run.lease.state = LeaseState::ReconciliationRequired;
            run.unknown = true;
        }
        application::fence_restart(&mut next);
        scm::fence_restart(&mut next);
        direct_chat::fence_restart(&mut next);
        for run in next
            .supervisor_runs
            .values_mut()
            .filter(|run| run.state != SupervisorRunState::Closed)
        {
            run.state = SupervisorRunState::ReconciliationRequired;
            for action in run
                .actions
                .values_mut()
                .filter(|action| action.state == ExecutionActionState::Dispatched)
            {
                action.state = ExecutionActionState::Unknown;
            }
        }
        let event = serde_json::json!({"type":"coreStarted", "coreGeneration":next.core_generation, "coreInstance":next.core_instance});
        let receipt = self.commit(command_id, expected_revision, &digest, next, event, &[])?;
        self.started(receipt)
    }

    fn started(&self, receipt: ExecutionReceipt) -> Result<CoreStarted> {
        let session = CoreSession {
            instance: receipt
                .snapshot
                .core_instance
                .ok_or_else(|| Error::Persistence("Core instance missing".into()))?,
            generation: receipt.snapshot.core_generation,
        };
        // A historical startup receipt must never reactivate authority.
        validate_session(&self.snapshot()?, &session)?;
        Ok(CoreStarted { session, receipt })
    }

    pub fn execute(
        &self,
        session: &CoreSession,
        command: &ExecutionCommand,
    ) -> Result<ExecutionReceipt> {
        self.execute_with_guards(session, command, &[])
    }

    /// Trusted producer guards compose with, and never replace, lifecycle exclusion.
    pub(crate) fn execute_with_guards(
        &self,
        session: &CoreSession,
        command: &ExecutionCommand,
        producer_guards: &[ProjectionGuard],
    ) -> Result<ExecutionReceipt> {
        validate_command_id(&command.command_id)?;
        let mut current = self.snapshot()?;
        validate_session(&current, session)?;
        let digest = digest(&(session.instance, session.generation, command))?;
        if let Some(receipt) = self.receipt(&command.command_id, &digest)? {
            return self.current_receipt(session, receipt);
        }
        let transitioned = (|| {
            if current.revision != command.expected_revision {
                return Err(Error::StaleRevision {
                    expected: command.expected_revision,
                    actual: current.revision,
                });
            }
            transition(&mut current, session, &command.operation)
        })();
        if let Err(error) = transitioned {
            // A duplicate may win between the snapshot/receipt reads.
            validate_session(&self.snapshot()?, session)?;
            if let Some(receipt) = self.receipt(&command.command_id, &digest)? {
                return self.current_receipt(session, receipt);
            }
            return Err(error);
        }
        let mut guards = match &command.operation {
            ExecutionOperation::ReserveWriter { run_id, .. } => {
                vec![crate::workspace_lifecycle::writer_guard(
                    self.store,
                    &current.runs[run_id].lease.scope,
                )?]
            }
            _ => vec![],
        };
        guards.extend_from_slice(producer_guards);
        let receipt = self.commit(
            &command.command_id,
            command.expected_revision,
            &digest,
            current,
            serde_json::json!({"coreGeneration":session.generation, "operation":command.operation}),
            &guards,
        )?;
        self.current_receipt(session, receipt)
    }

    fn current_receipt(
        &self,
        session: &CoreSession,
        receipt: ExecutionReceipt,
    ) -> Result<ExecutionReceipt> {
        validate_session(&self.snapshot()?, session)?;
        Ok(receipt)
    }

    fn receipt(&self, command_id: &str, digest: &str) -> Result<Option<ExecutionReceipt>> {
        let Some(value) = self
            .store
            .load_command_projection(KEY, command_id)
            .map_err(persistence)?
        else {
            return Ok(None);
        };
        let stored: StoredExecution = serde_json::from_value(value).map_err(persistence)?;
        if stored.digest != digest {
            return Err(Error::InvalidInput(
                "Command identity was already used for a different execution request".into(),
            ));
        }
        Ok(Some(ExecutionReceipt {
            snapshot: stored.snapshot,
            duplicate: true,
        }))
    }

    fn commit(
        &self,
        command_id: &str,
        expected_revision: u64,
        digest: &str,
        mut next: ExecutionSnapshot,
        event: serde_json::Value,
        guards: &[ProjectionGuard],
    ) -> Result<ExecutionReceipt> {
        next.revision = expected_revision
            .checked_add(1)
            .ok_or_else(|| Error::InvalidState("Execution revision exhausted".into()))?;
        let value = serde_json::to_value(StoredExecution {
            snapshot: next.clone(),
            digest: digest.into(),
        })
        .map_err(persistence)?;
        // The aggregate and its original events are shared application
        // bookkeeping. This neither invents project attribution nor establishes
        // complete linkage to the resources referenced by embedded run state.
        // Historical receipts are recovered before this fresh write path; their
        // original un-inventoried fingerprints are never rewritten or adopted.
        match self.store.commit_with_inventory(
            KEY,
            expected_revision,
            command_id,
            &value,
            &[NewEvent::new(EVENTS, "executionAuthorityChanged", event)],
            &[],
            guards,
            &shared_core_inventory(),
        ) {
            Ok(result) => Ok(ExecutionReceipt {
                snapshot: next,
                duplicate: result.duplicate,
            }),
            Err(error) => {
                if let Some(receipt) = self.receipt(command_id, digest)? {
                    return Ok(receipt);
                }
                match error {
                    codeswitch_storage::Error::RevisionConflict { expected, actual }
                    | codeswitch_storage::Error::GuardConflict {
                        expected, actual, ..
                    } => Err(Error::StaleRevision { expected, actual }),
                    other => Err(persistence(other)),
                }
            }
        }
    }
}

fn transition(
    state: &mut ExecutionSnapshot,
    session: &CoreSession,
    operation: &ExecutionOperation,
) -> Result<()> {
    match operation {
        ExecutionOperation::RegisterSupervisor { run_id, bindings } => {
            validate_supervisor_bindings(bindings)?;
            if run_id.is_nil()
                || state.scm_runs.contains_key(run_id)
                || state.direct_chat_runs.contains_key(run_id)
                || state.runs.contains_key(run_id)
                || state.supervisor_runs.contains_key(run_id)
                || state.check_runs.contains_key(run_id)
                || state.application_runs.contains_key(run_id)
            {
                return Err(Error::InvalidInput(
                    "A new supervisor run identity is required".into(),
                ));
            }
            for prior in state
                .supervisor_runs
                .values()
                .filter(|run| run.bindings.team_id == bindings.team_id)
            {
                if prior.state != SupervisorRunState::Closed {
                    return Err(Error::Permission("The team's prior supervisor attempt must stop and reconcile before another starts".into()));
                }
                if prior.bindings.project_id != bindings.project_id
                    || prior.bindings.conversation_id != bindings.conversation_id
                    || prior.bindings.supervisor_generation > bindings.supervisor_generation
                    || (prior.bindings.supervisor_generation == bindings.supervisor_generation
                        && prior.bindings.supervisor_id != bindings.supervisor_id)
                {
                    return Err(Error::Permission(
                        "Supervisor identity or team lineage changed without a fresh generation"
                            .into(),
                    ));
                }
            }
            state.last_supervisor_run_generation = state
                .last_supervisor_run_generation
                .checked_add(1)
                .ok_or_else(|| Error::InvalidState("Supervisor run generation exhausted".into()))?;
            state.supervisor_runs.insert(
                *run_id,
                SupervisorExecutionRun {
                    id: *run_id,
                    bindings: bindings.clone(),
                    generation: state.last_supervisor_run_generation,
                    admitted_core_generation: session.generation,
                    state: SupervisorRunState::Active,
                    actions: BTreeMap::new(),
                    close_evidence: None,
                },
            );
        }
        ExecutionOperation::PrepareSupervisorAction {
            run_id,
            generation,
            action_id,
            kind,
        } => {
            if *kind != ActionKind::ModelAttempt {
                return Err(Error::Permission("Supervisor execution cannot prepare a project tool action; coordination uses the scoped broker".into()));
            }
            let run = active_supervisor_run(state, session, *run_id, *generation)?;
            prepare_action(&mut run.actions, *action_id, *kind)?;
        }
        ExecutionOperation::MarkSupervisorDispatched {
            run_id,
            generation,
            action_id,
            dispatch_id,
        } => {
            ensure_dispatch_unused(state, *dispatch_id)?;
            let run = active_supervisor_run(state, session, *run_id, *generation)?;
            dispatch_action(&mut run.actions, *action_id, *dispatch_id)?;
        }
        ExecutionOperation::MarkSupervisorUnknown { target } => {
            let action = matching_supervisor_action(state, target)?;
            if action.state != ExecutionActionState::Dispatched {
                return Err(Error::InvalidState(
                    "Only a dispatched supervisor action can become unknown".into(),
                ));
            }
            action.state = ExecutionActionState::Unknown;
        }
        ExecutionOperation::FenceSupervisor {
            run_id,
            generation,
            runner_instance,
        } => {
            let run = state
                .supervisor_runs
                .get_mut(run_id)
                .ok_or_else(|| Error::InvalidInput("Unknown supervisor execution run".into()))?;
            if run.generation != *generation
                || run.bindings.runner_instance != *runner_instance
                || run.admitted_core_generation != session.generation
                || run.state == SupervisorRunState::Closed
            {
                return Err(Error::Permission("Supervisor fence target is stale".into()));
            }
            run.state = SupervisorRunState::ReconciliationRequired;
            for action in run.actions.values_mut() {
                if action.state == ExecutionActionState::Dispatched {
                    action.state = ExecutionActionState::Unknown;
                }
            }
        }
        ExecutionOperation::RecordSupervisorResult { proof } => {
            if proof.observing_core_generation != session.generation || proof.evidence_id.is_nil() {
                return Err(Error::Permission(
                    "Supervisor result proof is not from this core lifecycle".into(),
                ));
            }
            let action = matching_supervisor_action(state, &proof.target)?;
            record_result(action, proof.outcome, proof.evidence_id)?;
        }
        ExecutionOperation::ReconcileSupervisor { proof } => {
            let run = state
                .supervisor_runs
                .get_mut(&proof.run_id)
                .ok_or_else(|| Error::InvalidInput("Unknown supervisor execution run".into()))?;
            if proof.evidence.observing_core_generation != session.generation
                || proof.evidence.runner_stopped_evidence.is_nil()
                || proof.evidence.effects_reconciled_evidence.is_nil()
                || proof.generation != run.generation
                || proof.runner_instance != run.bindings.runner_instance
            {
                return Err(Error::Permission(
                    "Supervisor reconciliation proof does not match the exact run".into(),
                ));
            }
            if run.state == SupervisorRunState::Closed
                || run.actions.values().any(|action| !action.state.terminal())
            {
                return Err(Error::Permission("Closing a supervisor requires stopped, reconciled execution and resolved actions".into()));
            }
            run.state = SupervisorRunState::Closed;
            run.close_evidence = Some(proof.evidence.clone());
        }
        ExecutionOperation::ReserveWriter {
            run_id,
            root,
            bindings,
        } => {
            validate_bindings(bindings)?;
            if run_id.is_nil()
                || state.scm_runs.contains_key(run_id)
                || state.direct_chat_runs.contains_key(run_id)
                || state.runs.contains_key(run_id)
                || state.supervisor_runs.contains_key(run_id)
                || state.check_runs.contains_key(run_id)
                || state.application_runs.contains_key(run_id)
            {
                return Err(Error::InvalidInput(
                    "Run identity is missing or already exists".into(),
                ));
            }
            let scope = PhysicalScope::observe(root)?;
            scm::check_git_alias(state, &scope)?;
            for held in state.unreleased_writer_leases() {
                // A moved/replaced held root blocks new grants globally until
                // recovery resolves it; silently adopting its new location is unsafe.
                held.scope.verify()?;
                if scope.overlaps(&held.scope) {
                    return Err(Error::Permission(
                        "A managed writer already reserves an overlapping physical workspace"
                            .into(),
                    ));
                }
            }
            state.last_writer_generation = state
                .last_writer_generation
                .checked_add(1)
                .ok_or_else(|| Error::InvalidState("Writer generation exhausted".into()))?;
            state.runs.insert(
                *run_id,
                ExecutionRun {
                    id: *run_id,
                    bindings: bindings.clone(),
                    lease: DurableWriterLease {
                        generation: state.last_writer_generation,
                        admitted_core_generation: session.generation,
                        scope,
                        state: LeaseState::Held,
                    },
                    actions: BTreeMap::new(),
                    release_evidence: None,
                },
            );
        }
        ExecutionOperation::PrepareAction {
            run_id,
            writer_generation,
            action_id,
            kind,
        } => {
            let run = held_run(state, session, *run_id, *writer_generation)?;
            prepare_action(&mut run.actions, *action_id, *kind)?;
        }
        ExecutionOperation::MarkDispatched {
            run_id,
            writer_generation,
            action_id,
            dispatch_id,
        } => {
            ensure_dispatch_unused(state, *dispatch_id)?;
            let run = held_run(state, session, *run_id, *writer_generation)?;
            dispatch_action(&mut run.actions, *action_id, *dispatch_id)?;
        }
        ExecutionOperation::MarkUnknown { target } => {
            let action = matching_action(state, target)?;
            if action.state != ExecutionActionState::Dispatched {
                return Err(Error::InvalidState(
                    "Only a dispatched action can become unknown".into(),
                ));
            }
            action.state = ExecutionActionState::Unknown;
        }
        ExecutionOperation::RecordResult { proof } => {
            if proof.observing_core_generation != session.generation || proof.evidence_id.is_nil() {
                return Err(Error::Permission(
                    "Result proof is not from this core lifecycle".into(),
                ));
            }
            let action = matching_action(state, &proof.target)?;
            record_result(action, proof.outcome, proof.evidence_id)?;
        }
        ExecutionOperation::ReconcileAndRelease { proof } => {
            let run = state
                .runs
                .get_mut(&proof.run_id)
                .ok_or_else(|| Error::InvalidInput("Unknown execution run".into()))?;
            if proof.evidence.observing_core_generation != session.generation
                || proof.evidence.runner_stopped_evidence.is_nil()
                || proof.evidence.workspace_reconciled_evidence.is_nil()
                || proof.writer_generation != run.lease.generation
                || proof.runner_instance != run.bindings.runner_instance
                || proof.scope != run.lease.scope
            {
                return Err(Error::Permission(
                    "Reconciliation evidence does not match the reserved physical writer".into(),
                ));
            }
            if run.lease.state == LeaseState::Released
                || run.actions.values().any(|action| !action.state.terminal())
            {
                return Err(Error::Permission(
                    "Release requires resolved actions and an unreleased writer".into(),
                ));
            }
            proof.scope.verify()?;
            run.lease.state = LeaseState::Released;
            run.release_evidence = Some(proof.evidence.clone());
        }
    }
    Ok(())
}

fn prepare_action(
    actions: &mut BTreeMap<Uuid, ExecutionAction>,
    action_id: Uuid,
    kind: ActionKind,
) -> Result<()> {
    if action_id.is_nil() || actions.contains_key(&action_id) {
        return Err(Error::InvalidInput(
            "Action identity is missing or already exists".into(),
        ));
    }
    if actions
        .values()
        .any(|action| action.state == ExecutionActionState::Unknown)
    {
        return Err(Error::Permission(
            "Unknown effects require reconciliation before new actions".into(),
        ));
    }
    if kind == ActionKind::ModelAttempt
        && actions
            .values()
            .any(|action| action.kind == ActionKind::ModelAttempt)
    {
        return Err(Error::Permission(
            "A run records one submitted model attempt; retries require a new run".into(),
        ));
    }
    actions.insert(
        action_id,
        ExecutionAction {
            id: action_id,
            kind,
            state: ExecutionActionState::Prepared,
            dispatch_id: None,
            result_evidence: None,
        },
    );
    Ok(())
}

fn ensure_dispatch_unused(state: &ExecutionSnapshot, dispatch_id: Uuid) -> Result<()> {
    if dispatch_id.is_nil() {
        return Err(Error::InvalidInput("Dispatch identity is required".into()));
    }
    if application::dispatch_used(state, dispatch_id)
        || checks::dispatch_used(state, dispatch_id)
        || state
            .runs
            .values()
            .flat_map(|run| run.actions.values())
            .chain(
                state
                    .supervisor_runs
                    .values()
                    .flat_map(|run| run.actions.values()),
            )
            .any(|action| action.dispatch_id == Some(dispatch_id))
    {
        return Err(Error::Permission(
            "Dispatch identity has already been recorded".into(),
        ));
    }
    Ok(())
}

fn dispatch_action(
    actions: &mut BTreeMap<Uuid, ExecutionAction>,
    action_id: Uuid,
    dispatch_id: Uuid,
) -> Result<()> {
    if actions
        .values()
        .any(|action| action.state == ExecutionActionState::Unknown)
    {
        return Err(Error::Permission(
            "Unresolved effects block dispatch".into(),
        ));
    }
    let action = actions
        .get_mut(&action_id)
        .ok_or_else(|| Error::InvalidInput("Action was not prepared".into()))?;
    if action.state != ExecutionActionState::Prepared {
        return Err(Error::Permission(
            "Action cannot be dispatched again".into(),
        ));
    }
    action.state = ExecutionActionState::Dispatched;
    action.dispatch_id = Some(dispatch_id);
    Ok(())
}

fn record_result(
    action: &mut ExecutionAction,
    outcome: ObservedOutcome,
    evidence_id: Uuid,
) -> Result<()> {
    if action.state.terminal() {
        return Err(Error::Permission(
            "A terminal action result is immutable".into(),
        ));
    }
    if action.state == ExecutionActionState::Prepared && outcome != ObservedOutcome::NotExecuted {
        return Err(Error::Permission(
            "An undispatched action cannot have an execution result".into(),
        ));
    }
    action.state = match outcome {
        ObservedOutcome::Succeeded => ExecutionActionState::Succeeded,
        ObservedOutcome::Failed => ExecutionActionState::Failed,
        ObservedOutcome::NotExecuted => ExecutionActionState::NotExecuted,
    };
    action.result_evidence = Some(evidence_id);
    Ok(())
}

fn active_supervisor_run<'a>(
    state: &'a mut ExecutionSnapshot,
    session: &CoreSession,
    id: Uuid,
    generation: u64,
) -> Result<&'a mut SupervisorExecutionRun> {
    let run = state
        .supervisor_runs
        .get_mut(&id)
        .ok_or_else(|| Error::InvalidInput("Unknown supervisor execution run".into()))?;
    if run.generation != generation
        || run.admitted_core_generation != session.generation
        || run.state != SupervisorRunState::Active
    {
        return Err(Error::Permission(
            "Supervisor run is fenced, closed or awaiting reconciliation".into(),
        ));
    }
    Ok(run)
}

fn matching_supervisor_action<'a>(
    state: &'a mut ExecutionSnapshot,
    target: &SupervisorActionTarget,
) -> Result<&'a mut ExecutionAction> {
    let run = state
        .supervisor_runs
        .get_mut(&target.run_id)
        .ok_or_else(|| Error::InvalidInput("Unknown supervisor execution run".into()))?;
    if run.state == SupervisorRunState::Closed
        || run.generation != target.generation
        || run.bindings.runner_instance != target.runner_instance
    {
        return Err(Error::Permission(
            "Observation does not match the exact supervisor run".into(),
        ));
    }
    let action = run
        .actions
        .get_mut(&target.action_id)
        .ok_or_else(|| Error::InvalidInput("Unknown supervisor action".into()))?;
    if action.dispatch_id != target.dispatch_id {
        return Err(Error::Permission(
            "Observation does not match the exact supervisor dispatch".into(),
        ));
    }
    Ok(action)
}

fn validate_supervisor_bindings(bindings: &SupervisorRunBindings) -> Result<()> {
    if [
        bindings.project_id,
        bindings.conversation_id,
        bindings.supervisor_id,
        bindings.team_id,
        bindings.runner_instance,
    ]
    .iter()
    .any(Uuid::is_nil)
        || bindings.supervisor_generation == 0
        || bindings.policy_revision == 0
        || match bindings.phase {
            SupervisorRunPhase::Planning {
                objective_revision, ..
            } => objective_revision == 0,
            SupervisorRunPhase::Review {
                approved_plan_revision,
            } => approved_plan_revision == 0,
        }
    {
        return Err(Error::InvalidInput(
            "Complete phase-specific supervisor identity and authority bindings are required"
                .into(),
        ));
    }
    validate_connection(&bindings.connection)
}

fn validate_connection(connection: &ConnectionBinding) -> Result<()> {
    if connection.id.is_nil()
        || connection.generation == 0
        || connection.runtime_version.is_empty()
        || connection.runtime_version.len() > 256
        || connection.runtime_version.contains('\0')
        || !hex_digest(&connection.account_fingerprint)
        || !hex_digest(&connection.configuration_digest)
    {
        return Err(Error::InvalidInput(
            "Complete immutable connection bindings are required".into(),
        ));
    }
    Ok(())
}

fn held_run<'a>(
    state: &'a mut ExecutionSnapshot,
    session: &CoreSession,
    id: Uuid,
    generation: u64,
) -> Result<&'a mut ExecutionRun> {
    let run = state
        .runs
        .get_mut(&id)
        .ok_or_else(|| Error::InvalidInput("Unknown execution run".into()))?;
    if run.lease.generation != generation
        || run.lease.admitted_core_generation != session.generation
        || run.lease.state != LeaseState::Held
    {
        return Err(Error::Permission(
            "Writer is fenced, released or awaiting reconciliation".into(),
        ));
    }
    run.lease.scope.verify()?;
    Ok(run)
}

fn matching_action<'a>(
    state: &'a mut ExecutionSnapshot,
    target: &ActionTarget,
) -> Result<&'a mut ExecutionAction> {
    let run = state
        .runs
        .get_mut(&target.run_id)
        .ok_or_else(|| Error::InvalidInput("Unknown execution run".into()))?;
    if run.lease.state == LeaseState::Released
        || run.lease.generation != target.writer_generation
        || run.bindings.runner_instance != target.runner_instance
    {
        return Err(Error::Permission(
            "Observation does not match the reserved writer".into(),
        ));
    }
    let action = run
        .actions
        .get_mut(&target.action_id)
        .ok_or_else(|| Error::InvalidInput("Unknown execution action".into()))?;
    if action.dispatch_id != target.dispatch_id {
        return Err(Error::Permission(
            "Observation does not match the exact dispatch".into(),
        ));
    }
    Ok(action)
}

fn validate_session(state: &ExecutionSnapshot, session: &CoreSession) -> Result<()> {
    if state.core_generation != session.generation || state.core_instance != Some(session.instance)
    {
        return Err(Error::Permission(
            "Core session is fenced by a later startup".into(),
        ));
    }
    Ok(())
}

fn validate_bindings(bindings: &RunBindings) -> Result<()> {
    let connection = &bindings.connection;
    validate_connection(connection)?;
    if bindings.assignment_id.is_nil()
        || bindings.assignment_generation == 0
        || bindings.policy_revision == 0
        || bindings.runner_instance.is_nil()
        || connection.id.is_nil()
        || connection.generation == 0
        || connection.runtime_version.is_empty()
        || connection.runtime_version.len() > 256
        || !hex_digest(&connection.account_fingerprint)
        || !hex_digest(&connection.configuration_digest)
        || bindings.supervisor.as_ref().is_some_and(|supervisor| {
            supervisor.team_id.is_nil()
                || supervisor.generation == 0
                || supervisor.approved_plan_revision == 0
        })
    {
        return Err(Error::InvalidInput("Complete immutable assignment, account, runtime, policy and supervisor bindings are required".into()));
    }
    Ok(())
}

fn hex_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}
fn validate_command_id(value: &str) -> Result<()> {
    if value.is_empty() || value.len() > 128 || value.contains('\0') {
        return Err(Error::InvalidInput(
            "A bounded execution command identity is required".into(),
        ));
    }
    Ok(())
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persistence)?)
    ))
}
fn persistence(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}

fn shared_core_inventory() -> CommitInventory {
    let application = InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        // No external resource is owned by this aggregate publication. Embedded
        // references require their domain's separate reachability/owner census;
        // this list is not evidence that no such references exist.
        resources: vec![],
    };
    CommitInventory {
        primary: application.clone(),
        command: application.clone(),
        companions: BTreeMap::new(),
        events: vec![application],
    }
}
#[cfg(test)]
#[path = "execution_inventory_tests.rs"]
mod inventory_tests;
