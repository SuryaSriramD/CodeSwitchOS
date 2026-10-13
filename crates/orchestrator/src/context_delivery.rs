//! Durable startup context and separately observed delivery. This module has no IPC endpoint.
//! Compilation is performed here from a trusted `ContextInput`; a deserialized package cannot
//! become an execution input or delivery proof. Receipts are facts, never dispatch permits.
use crate::{
    context::{self, ContextInput, ContextOptions, ContextPackage, ContextPhase},
    execution::{
        ActionKind, CoreSession, ExecutionActionState, ExecutionAuthority, ExecutionRun,
        ExecutionSnapshot, LeaseState, PhysicalScope, RunBindings,
    },
    Error, Result,
};
use codeswitch_storage::{CommitInventory, NewEvent, ProjectionGuard, Store};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use uuid::Uuid;

#[path = "supervisor_context_delivery.rs"]
mod supervisor;
pub use supervisor::*;

#[path = "native_context_recovery.rs"]
mod native_recovery;
pub use native_recovery::*;

const EXECUTION_KEY: &str = "execution.authority.v1";
const EVENTS: &str = "application:context-delivery";
const MAX_RECORD_BYTES: usize = 4 * 1024 * 1024;
const MAX_DELIVERY_OBSERVATIONS: usize = 64;

/// Established by the trusted, qualified adapter profile, not by the provider's prose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AcknowledgmentCapability {
    Unavailable,
    ExactEventIds,
    ExactManifest,
}

/// Core-only command. This cannot be constructed by deserializing renderer/provider JSON.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueContextCommand {
    pub command_id: String,
    /// Revision of this run/action delivery record, initially zero.
    pub expected_revision: u64,
    pub run_id: Uuid,
    pub action_id: Uuid,
    pub writer_generation: u64,
    pub acknowledgment_capability: AcknowledgmentCapability,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupContextBinding {
    pub run_id: Uuid,
    pub action_id: Uuid,
    pub writer_generation: u64,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub execution: RunBindings,
    pub physical_workspace: PhysicalScope,
}

/// Exact correlation supplied to the trusted adapter, then returned by its observed operation.
/// The target alone is not a proof or an execution permit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextDeliveryTarget {
    pub run_id: Uuid,
    pub action_id: Uuid,
    pub dispatch_id: Uuid,
    pub runner_instance: Uuid,
    pub writer_generation: u64,
    pub recipient_id: String,
    pub manifest_hash: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContextDeliveryState {
    Queued,
    Included,
    ProviderAccepted,
    Acknowledged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContextRecoveryReason {
    CoreRestarted,
    ExecutionRequiresReconciliation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryEvidence {
    pub evidence_id: Uuid,
    pub sequence: u64,
    pub observing_core_generation: u64,
    pub kind: DeliveryEvidenceKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum DeliveryEvidenceKind {
    Included {
        input_hash: String,
        input_bytes: usize,
    },
    ProviderAccepted {
        provider_receipt_id: String,
    },
    AcknowledgedEvents {
        event_ids: BTreeSet<String>,
    },
    AcknowledgedManifest,
}

/// Immutable compiler package plus independent bounded delivery evidence. Never rewrite
/// `package.manifest.delivery_status`: it remains `notDelivered` even after acknowledgment.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextDeliveryRecord {
    pub revision: u64,
    pub binding: StartupContextBinding,
    pub package: ContextPackage,
    pub acknowledgment_capability: AcknowledgmentCapability,
    pub state: ContextDeliveryState,
    pub dispatch_id: Option<Uuid>,
    pub evidence: Vec<DeliveryEvidence>,
    /// Exact event receipts only; this is not an aggregate recipient watermark.
    pub acknowledged_event_ids: BTreeSet<String>,
    pub whole_manifest_acknowledged: bool,
    pub recovery: Option<ContextRecoveryReason>,
    /// Historical native evidence imported by a later core; never execution authority.
    #[serde(default)]
    pub native_reconciliation: Option<NativeContextReconciliation>,
}

#[derive(Debug, Clone)]
pub struct ContextDeliveryReceipt {
    pub record: ContextDeliveryRecord,
    pub duplicate: bool,
}

#[derive(Debug, Clone)]
pub struct ContextDeliverySnapshot {
    pub record: ContextDeliveryRecord,
    /// Computed from current durable execution authority, even before a recovery command.
    /// Historical Included/Accepted facts cannot imply a safe current execution outcome.
    pub recovery_required: bool,
}

/// Produced only by trusted adapter code after actual input serialization/transport observation.
/// A model's statement that it received something is not this object.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextDeliveryObservation {
    target: ContextDeliveryTarget,
    core_instance: Uuid,
    core_generation: u64,
    evidence: DeliveryEvidence,
}

impl ContextDeliveryObservation {
    /// `actual_input` is the exact context segment observed in the submitted provider request.
    /// Recording this means Included, not successful transport or provider acceptance.
    pub fn included(
        session: &CoreSession,
        target: ContextDeliveryTarget,
        actual_input: &str,
        evidence_id: Uuid,
        sequence: u64,
    ) -> Self {
        Self::new(
            session,
            target,
            evidence_id,
            sequence,
            DeliveryEvidenceKind::Included {
                input_hash: hash(actual_input.as_bytes()),
                input_bytes: actual_input.len(),
            },
        )
    }

    /// Adapter must correlate the official structured response to the exact submitted turn.
    /// A process start, successful pipe write, partial stream, or text claim is insufficient.
    pub fn provider_accepted(
        session: &CoreSession,
        target: ContextDeliveryTarget,
        provider_receipt_id: String,
        evidence_id: Uuid,
        sequence: u64,
    ) -> Self {
        Self::new(
            session,
            target,
            evidence_id,
            sequence,
            DeliveryEvidenceKind::ProviderAccepted {
                provider_receipt_id,
            },
        )
    }

    pub fn acknowledged_events(
        session: &CoreSession,
        target: ContextDeliveryTarget,
        event_ids: BTreeSet<String>,
        evidence_id: Uuid,
        sequence: u64,
    ) -> Self {
        Self::new(
            session,
            target,
            evidence_id,
            sequence,
            DeliveryEvidenceKind::AcknowledgedEvents { event_ids },
        )
    }

    /// Requires a qualified exact-manifest acknowledgment, not inferred comprehension.
    pub fn acknowledged_manifest(
        session: &CoreSession,
        target: ContextDeliveryTarget,
        evidence_id: Uuid,
        sequence: u64,
    ) -> Self {
        Self::new(
            session,
            target,
            evidence_id,
            sequence,
            DeliveryEvidenceKind::AcknowledgedManifest,
        )
    }

    fn new(
        session: &CoreSession,
        target: ContextDeliveryTarget,
        evidence_id: Uuid,
        sequence: u64,
        kind: DeliveryEvidenceKind,
    ) -> Self {
        Self {
            target,
            core_instance: session.instance(),
            core_generation: session.generation(),
            evidence: DeliveryEvidence {
                evidence_id,
                sequence,
                observing_core_generation: session.generation(),
                kind,
            },
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObserveContextCommand {
    pub command_id: String,
    pub expected_revision: u64,
    pub observation: ContextDeliveryObservation,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoverContextCommand {
    pub command_id: String,
    pub expected_revision: u64,
    pub run_id: Uuid,
    pub action_id: Uuid,
}

#[derive(Serialize, Deserialize)]
struct StoredDelivery {
    record: ContextDeliveryRecord,
    command_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    command_id: Option<String>,
}

pub struct ContextDeliveryService<'a> {
    store: &'a Store,
}

impl<'a> ContextDeliveryService<'a> {
    pub fn new(store: &'a Store) -> Self {
        Self { store }
    }

    pub fn snapshot(
        &self,
        run_id: Uuid,
        action_id: Uuid,
    ) -> Result<Option<ContextDeliverySnapshot>> {
        let Some(record) = self.load(run_id, action_id)? else {
            return Ok(None);
        };
        let execution = ExecutionAuthority::new(self.store).snapshot()?;
        let recovery_required = recovery_reason(&record, &execution)?.is_some();
        Ok(Some(ContextDeliverySnapshot {
            record,
            recovery_required,
        }))
    }

    /// Creates exactly one startup package per prepared model action. Input comes from trusted
    /// scoped retrieval; accepting ContextPackage JSON here would bypass that trust boundary.
    pub fn compile_and_queue(
        &self,
        session: &CoreSession,
        command: &QueueContextCommand,
        input: ContextInput,
        options: &ContextOptions,
    ) -> Result<ContextDeliveryReceipt> {
        validate_command(&command.command_id)?;
        validate_ids(command.run_id, command.action_id)?;
        let execution = self.execution(session)?;
        let package = context::compile(input, options)?;
        self.queue_compiled(session, command, package, execution)
    }

    /// Only trusted core retrieval can resume a sealed immutable package. This
    /// is deliberately unavailable to renderer/provider deserialization paths.
    pub(crate) fn queue_compiled(
        &self,
        session: &CoreSession,
        command: &QueueContextCommand,
        package: ContextPackage,
        execution: ExecutionSnapshot,
    ) -> Result<ContextDeliveryReceipt> {
        validate_command(&command.command_id)?;
        validate_ids(command.run_id, command.action_id)?;
        self.execution(session)?;
        let digest = digest(&(session.instance(), session.generation(), command, &package))?;
        let key = key(command.run_id, command.action_id);
        if let Some(receipt) = self.receipt(&key, &command.command_id, &digest)? {
            self.execution(session)?;
            return Ok(receipt);
        }
        let prepared = (|| {
            let existing = self.load(command.run_id, command.action_id)?;
            check_revision(
                command.expected_revision,
                existing.as_ref().map_or(0, |record| record.revision),
            )?;
            if existing.is_some() {
                return Err(invalid("Startup context for this action is immutable"));
            }
            let run = execution
                .runs
                .get(&command.run_id)
                .ok_or_else(|| invalid("Context run does not exist"))?;
            validate_run(session, run, command.writer_generation)?;
            let action = run
                .actions
                .get(&command.action_id)
                .ok_or_else(|| invalid("Context action was not prepared"))?;
            if action.kind != ActionKind::ModelAttempt
                || action.state != ExecutionActionState::Prepared
                || action.dispatch_id.is_some()
            {
                return Err(denied(
                    "Startup context must commit before the model action is dispatched",
                ));
            }
            validate_package(&package, run)?;
            Ok(ContextDeliveryRecord {
                revision: 1,
                binding: StartupContextBinding {
                    run_id: command.run_id,
                    action_id: command.action_id,
                    writer_generation: command.writer_generation,
                    core_instance: session.instance(),
                    core_generation: session.generation(),
                    execution: run.bindings.clone(),
                    physical_workspace: run.lease.scope.clone(),
                },
                package,
                acknowledgment_capability: command.acknowledgment_capability,
                state: ContextDeliveryState::Queued,
                dispatch_id: None,
                evidence: vec![],
                acknowledged_event_ids: BTreeSet::new(),
                whole_manifest_acknowledged: false,
                recovery: None,
                native_reconciliation: None,
            })
        })();
        let record = match prepared {
            Ok(record) => record,
            Err(error) => {
                return self.raced_receipt(session, &key, &command.command_id, &digest, error)
            }
        };
        self.commit(
            session,
            &key,
            &command.command_id,
            command.expected_revision,
            &digest,
            record,
            execution.revision,
            "queued",
        )
    }

    pub fn observe(
        &self,
        session: &CoreSession,
        command: &ObserveContextCommand,
    ) -> Result<ContextDeliveryReceipt> {
        validate_command(&command.command_id)?;
        let target = &command.observation.target;
        validate_ids(target.run_id, target.action_id)?;
        let execution = self.execution(session)?;
        let digest = digest(&(session.instance(), session.generation(), command))?;
        let key = key(target.run_id, target.action_id);
        if let Some(receipt) = self.receipt(&key, &command.command_id, &digest)? {
            self.execution(session)?;
            return Ok(receipt);
        }
        let transitioned = (|| {
            let mut record = self
                .load(target.run_id, target.action_id)?
                .ok_or_else(|| invalid("No startup context exists for this action"))?;
            check_revision(command.expected_revision, record.revision)?;
            apply_observation(session, &execution, &mut record, &command.observation)?;
            record.revision = record
                .revision
                .checked_add(1)
                .ok_or_else(|| invalid("Context revision exhausted"))?;
            Ok(record)
        })();
        let record = match transitioned {
            Ok(record) => record,
            Err(error) => {
                return self.raced_receipt(session, &key, &command.command_id, &digest, error)
            }
        };
        self.commit(
            session,
            &key,
            &command.command_id,
            command.expected_revision,
            &digest,
            record,
            execution.revision,
            "deliveryObserved",
        )
    }

    /// Persist the uncertainty established by durable execution state. Never retries delivery or
    /// turns old transport observations into acknowledgment. A new attempt requires a new run.
    pub fn record_recovery(
        &self,
        session: &CoreSession,
        command: &RecoverContextCommand,
    ) -> Result<ContextDeliveryReceipt> {
        validate_command(&command.command_id)?;
        validate_ids(command.run_id, command.action_id)?;
        let execution = self.execution(session)?;
        let digest = digest(&(session.instance(), session.generation(), command))?;
        let key = key(command.run_id, command.action_id);
        if let Some(receipt) = self.receipt(&key, &command.command_id, &digest)? {
            self.execution(session)?;
            return Ok(receipt);
        }
        let transitioned = (|| {
            let mut record = self
                .load(command.run_id, command.action_id)?
                .ok_or_else(|| invalid("No context record to recover"))?;
            check_revision(command.expected_revision, record.revision)?;
            if record.recovery.is_some() {
                return Err(denied("Context recovery was already recorded"));
            }
            record.recovery = Some(
                recovery_reason(&record, &execution)?
                    .ok_or_else(|| invalid("Execution has no durable recovery condition"))?,
            );
            record.revision = record
                .revision
                .checked_add(1)
                .ok_or_else(|| invalid("Context revision exhausted"))?;
            Ok(record)
        })();
        let record = match transitioned {
            Ok(record) => record,
            Err(error) => {
                return self.raced_receipt(session, &key, &command.command_id, &digest, error)
            }
        };
        self.commit(
            session,
            &key,
            &command.command_id,
            command.expected_revision,
            &digest,
            record,
            execution.revision,
            "recoveryRequired",
        )
    }

    fn execution(&self, session: &CoreSession) -> Result<ExecutionSnapshot> {
        let state = ExecutionAuthority::new(self.store).snapshot()?;
        if state.core_generation != session.generation()
            || state.core_instance != Some(session.instance())
        {
            return Err(denied(
                "Context observation belongs to a fenced core session",
            ));
        }
        Ok(state)
    }

    fn load(&self, run_id: Uuid, action_id: Uuid) -> Result<Option<ContextDeliveryRecord>> {
        validate_ids(run_id, action_id)?;
        let Some(projection) = self
            .store
            .load_projection(&key(run_id, action_id))
            .map_err(persistence)?
        else {
            return Ok(None);
        };
        let stored: StoredDelivery =
            serde_json::from_value(projection.value).map_err(persistence)?;
        if stored.record.revision != projection.revision
            || stored.record.binding.run_id != run_id
            || stored.record.binding.action_id != action_id
            || stored.record.package.manifest.delivery_status != "notDelivered"
            || stored.record.evidence.len() > MAX_DELIVERY_OBSERVATIONS
        {
            return Err(Error::Persistence(
                "Context record binding or revision is inconsistent".into(),
            ));
        }
        Ok(Some(stored.record))
    }

    /// Returns only projections equal to their original atomic command receipt.
    /// Legacy records remain readable by snapshot but cannot certify new inbox facts.
    pub(crate) fn authenticated_record(
        &self,
        run_id: Uuid,
        action_id: Uuid,
    ) -> Result<Option<(String, ContextDeliveryRecord)>> {
        let Some(saved) = self
            .store
            .load_projection(&key(run_id, action_id))
            .map_err(context_evidence_error)?
        else {
            return Ok(None);
        };
        let stored: StoredDelivery = serde_json::from_value(saved.value.clone())
            .map_err(|_| denied("Context receipt is malformed"))?;
        let Some(command) = stored.command_id.as_ref() else {
            return Ok(None);
        };
        let record = self.authenticated_command(run_id, action_id, command)?;
        if record.revision != saved.revision
            || serde_json::to_value(&record).map_err(persistence)?
                != serde_json::to_value(&stored.record).map_err(persistence)?
        {
            return Err(denied("Context projection differs from its receipt"));
        }
        let original = self
            .store
            .load_command_evidence(&key(run_id, action_id), command)
            .map_err(context_evidence_error)?
            .ok_or_else(|| denied("Context receipt is missing"))?;
        if original.projection != saved.value {
            return Err(denied("Context projection differs from its receipt"));
        }
        Ok(Some((command.clone(), record)))
    }

    pub(crate) fn authenticated_command(
        &self,
        run_id: Uuid,
        action_id: Uuid,
        command: &str,
    ) -> Result<ContextDeliveryRecord> {
        validate_ids(run_id, action_id)?;
        validate_command(command)?;
        let proof = self
            .store
            .load_command_evidence(&key(run_id, action_id), command)
            .map_err(context_evidence_error)?
            .ok_or_else(|| denied("Context command receipt is missing"))?;
        let stored: StoredDelivery = serde_json::from_value(proof.projection)
            .map_err(|_| denied("Context receipt is malformed"))?;
        let record = stored.record;
        if stored.command_id.as_deref() != Some(command)
            || record.revision != proof.result.revision
            || record.binding.run_id != run_id
            || record.binding.action_id != action_id
            || record.package.manifest.delivery_status != "notDelivered"
            || record.evidence.len() > MAX_DELIVERY_OBSERVATIONS
            || proof.events.len() != 1
            || proof.events[0].project_id != EVENTS
            || proof.events[0].payload["runId"] != run_id.to_string()
            || proof.events[0].payload["actionId"] != action_id.to_string()
            || !matches!(
                proof.events[0].kind.as_str(),
                "contextDeliveryChanged" | "contextNativeHistoryReconciled"
            )
        {
            return Err(denied("Context command receipt has inconsistent bindings"));
        }
        crate::admission::validate_context_package(&record.package)
            .map_err(|_| denied("Context package evidence is invalid"))?;
        let mut state = ContextDeliveryState::Queued;
        let mut ack = BTreeSet::new();
        let mut whole = false;
        let mut previous = 0;
        let mut ids = BTreeSet::new();
        let mut accepted = false;
        for evidence in &record.evidence {
            if evidence.evidence_id.is_nil()
                || !ids.insert(evidence.evidence_id)
                || evidence.sequence <= previous
                || evidence.observing_core_generation != record.binding.core_generation
            {
                return Err(denied("Context receipt has invalid evidence order"));
            }
            if matches!(evidence.kind, DeliveryEvidenceKind::ProviderAccepted { .. }) {
                if accepted {
                    return Err(denied("Context receipt repeats provider acceptance"));
                }
                accepted = true;
            }
            apply_delivery_evidence(
                &record.package,
                record.acknowledgment_capability,
                &mut state,
                &mut ack,
                &mut whole,
                evidence,
            )?;
            previous = evidence.sequence;
        }
        if state != record.state
            || ack != record.acknowledged_event_ids
            || whole != record.whole_manifest_acknowledged
            || (!record.evidence.is_empty() && record.dispatch_id.is_none())
        {
            return Err(denied("Context state differs from original evidence"));
        }
        Ok(record)
    }

    fn receipt(
        &self,
        key: &str,
        command: &str,
        digest: &str,
    ) -> Result<Option<ContextDeliveryReceipt>> {
        let Some(value) = self
            .store
            .load_command_projection(key, command)
            .map_err(persistence)?
        else {
            return Ok(None);
        };
        let stored: StoredDelivery = serde_json::from_value(value).map_err(persistence)?;
        if stored.command_digest != digest {
            return Err(invalid(
                "Command identity was already used for different context data",
            ));
        }
        Ok(Some(ContextDeliveryReceipt {
            record: stored.record,
            duplicate: true,
        }))
    }

    fn raced_receipt(
        &self,
        session: &CoreSession,
        key: &str,
        command: &str,
        digest: &str,
        error: Error,
    ) -> Result<ContextDeliveryReceipt> {
        self.execution(session)?;
        self.receipt(key, command, digest)?.ok_or(error)
    }

    #[allow(clippy::too_many_arguments)]
    fn commit(
        &self,
        session: &CoreSession,
        key: &str,
        command: &str,
        expected_revision: u64,
        digest: &str,
        record: ContextDeliveryRecord,
        execution_revision: u64,
        kind: &str,
    ) -> Result<ContextDeliveryReceipt> {
        let value = serde_json::to_value(StoredDelivery {
            record: record.clone(),
            command_digest: digest.into(),
            command_id: Some(command.into()),
        })
        .map_err(persistence)?;
        if serde_json::to_vec(&value).map_err(persistence)?.len() > MAX_RECORD_BYTES {
            return Err(invalid(
                "Stored context record exceeds the bounded package limit",
            ));
        }
        let event = NewEvent::new(
            EVENTS,
            "contextDeliveryChanged",
            serde_json::json!({
                "type":kind, "runId":record.binding.run_id, "actionId":record.binding.action_id,
                "manifestHash":record.package.manifest.content_hash, "recipientId":record.package.manifest.binding.recipient_id,
                "simulation":record.package.manifest.binding.simulation, "state":record.state,
                "recovery":record.recovery, "revision":record.revision,
                "coreGeneration":session.generation(), "sourceCoreGeneration":record.binding.core_generation,
                "latestEvidenceId":record.evidence.last().map(|e| e.evidence_id),
            }),
        );
        let guard = ProjectionGuard {
            key: EXECUTION_KEY.into(),
            expected_revision: execution_revision,
        };
        let inventory = context_inventory(&record.package)?;
        let result = self.store.commit_with_inventory(
            key,
            expected_revision,
            command,
            &value,
            &[event],
            &[],
            &[guard],
            &inventory,
        );
        match result {
            Ok(result) => {
                self.execution(session)?;
                Ok(ContextDeliveryReceipt {
                    record,
                    duplicate: result.duplicate,
                })
            }
            Err(error) => {
                let error = match error {
                    codeswitch_storage::Error::RevisionConflict { expected, actual }
                    | codeswitch_storage::Error::GuardConflict {
                        expected, actual, ..
                    } => Error::StaleRevision { expected, actual },
                    other => persistence(other),
                };
                self.raced_receipt(session, key, command, digest, error)
            }
        }
    }
}

// The compiler package already binds one exact project. This inventory records
// its inline metadata only; it creates no content-blob ownership or authority.
fn context_inventory(package: &ContextPackage) -> Result<CommitInventory> {
    let project = &package.manifest.binding.project_id;
    let parsed = Uuid::parse_str(project)
        .map_err(|_| invalid("Context project identity is not canonical"))?;
    if parsed.is_nil() || parsed.to_string() != *project {
        return Err(invalid("Context project identity is not canonical"));
    }
    Ok(CommitInventory::project(project, 1))
}

fn validate_package(package: &ContextPackage, run: &ExecutionRun) -> Result<()> {
    let binding = &package.manifest.binding;
    if !matches!(
        binding.phase,
        ContextPhase::ApprovedExecution | ContextPhase::Simulation
    ) {
        return Err(denied(
            "Draft planning context cannot be queued as approved execution input",
        ));
    }
    let supervisor =
        run.bindings.supervisor.as_ref().ok_or_else(|| {
            denied("Startup context requires the run's durable supervisor binding")
        })?;
    if binding.assignment_id.as_deref() != Some(run.bindings.assignment_id.to_string().as_str())
        || binding.assignment_generation != Some(run.bindings.assignment_generation)
        || binding.account_binding_id.as_deref()
            != Some(run.bindings.connection.id.to_string().as_str())
        || binding.account_generation != Some(run.bindings.connection.generation)
        || binding.policy_revision != run.bindings.policy_revision
        || binding
            .workspace_id
            .as_ref()
            .is_none_or(|id| id.is_empty() || id.len() > 256)
        || binding.workspace_generation != Some(run.lease.generation)
        || binding.team_id != supervisor.team_id.to_string()
        || binding.supervisor_generation != supervisor.generation
        || binding.approved_plan_revision != supervisor.approved_plan_revision
        || [
            &binding.project_id,
            &binding.conversation_id,
            &binding.recipient_id,
        ]
        .iter()
        .any(|id| id.is_empty() || id.len() > 256)
        || package.manifest.delivery_status != "notDelivered"
    {
        return Err(denied("Context assignment, account, team, policy or workspace generation does not match its execution run"));
    }
    Ok(())
}

fn validate_run(session: &CoreSession, run: &ExecutionRun, generation: u64) -> Result<()> {
    if run.lease.state != LeaseState::Held
        || run.lease.generation != generation
        || run.lease.admitted_core_generation != session.generation()
    {
        return Err(denied("Context run is fenced or requires reconciliation"));
    }
    Ok(())
}

fn recovery_reason(
    record: &ContextDeliveryRecord,
    state: &ExecutionSnapshot,
) -> Result<Option<ContextRecoveryReason>> {
    let run = state
        .runs
        .get(&record.binding.run_id)
        .ok_or_else(|| Error::Persistence("Context execution run is missing".into()))?;
    let action = run
        .actions
        .get(&record.binding.action_id)
        .ok_or_else(|| Error::Persistence("Context execution action is missing".into()))?;
    // The release proof already establishes terminal actions and a reconciled writer. Keep
    // historical delivery/recovery facts but do not reopen finished work on every app startup.
    if run.lease.state == LeaseState::Released
        && matches!(
            action.state,
            ExecutionActionState::Succeeded
                | ExecutionActionState::Failed
                | ExecutionActionState::NotExecuted
        )
    {
        return Ok(None);
    }
    if state.core_generation != record.binding.core_generation
        || state.core_instance != Some(record.binding.core_instance)
    {
        return Ok(Some(ContextRecoveryReason::CoreRestarted));
    }
    if run.lease.state == LeaseState::ReconciliationRequired
        || action.state == ExecutionActionState::Unknown
    {
        return Ok(Some(ContextRecoveryReason::ExecutionRequiresReconciliation));
    }
    Ok(None)
}

fn apply_observation(
    session: &CoreSession,
    execution: &ExecutionSnapshot,
    record: &mut ContextDeliveryRecord,
    observation: &ContextDeliveryObservation,
) -> Result<()> {
    let target = &observation.target;
    let run = execution
        .runs
        .get(&target.run_id)
        .ok_or_else(|| invalid("Observed context run does not exist"))?;
    validate_run(session, run, target.writer_generation)?;
    let action = run
        .actions
        .get(&target.action_id)
        .ok_or_else(|| invalid("Observed context action does not exist"))?;
    if observation.core_instance != session.instance()
        || observation.core_generation != session.generation()
        || observation.evidence.observing_core_generation != session.generation()
        || record.binding.core_generation != session.generation()
        || record.binding.core_instance != session.instance()
        || record.binding.execution != run.bindings
        || record.binding.physical_workspace != run.lease.scope
        || record.binding.writer_generation != target.writer_generation
        || run.bindings.runner_instance != target.runner_instance
        || target.dispatch_id.is_nil()
        || action.dispatch_id != Some(target.dispatch_id)
        // Late, exactly correlated facts may arrive after the action becomes
        // Unknown. They do not restore execution authority or clear recovery.
        || !matches!(action.state, ExecutionActionState::Dispatched | ExecutionActionState::Unknown)
        || action.kind != ActionKind::ModelAttempt
        || target.recipient_id != record.package.manifest.binding.recipient_id
        || target.manifest_hash != record.package.manifest.content_hash
        || record
            .dispatch_id
            .is_some_and(|id| id != target.dispatch_id)
        || observation.evidence.evidence_id.is_nil()
        || observation.evidence.sequence == 0
        || record
            .evidence
            .last()
            .is_some_and(|e| e.sequence >= observation.evidence.sequence)
        || record
            .evidence
            .iter()
            .any(|e| e.evidence_id == observation.evidence.evidence_id)
        || record.recovery.is_some()
        || record.evidence.len() >= MAX_DELIVERY_OBSERVATIONS
        || (matches!(observation.evidence.kind, DeliveryEvidenceKind::ProviderAccepted { .. })
            && record.evidence.iter().any(|e|matches!(e.kind,DeliveryEvidenceKind::ProviderAccepted { .. })))
    {
        return Err(denied("Context observation has stale authority, identity, dispatch, sequence or input binding"));
    }
    apply_delivery_evidence(
        &record.package,
        record.acknowledgment_capability,
        &mut record.state,
        &mut record.acknowledged_event_ids,
        &mut record.whole_manifest_acknowledged,
        &observation.evidence,
    )?;
    record.dispatch_id = Some(target.dispatch_id);
    record.evidence.push(observation.evidence.clone());
    Ok(())
}

/// Shared semantics for worker and supervisor delivery. Authority is checked by each typed path.
fn apply_delivery_evidence(
    package: &ContextPackage,
    acknowledgment_capability: AcknowledgmentCapability,
    state: &mut ContextDeliveryState,
    acknowledged_event_ids: &mut BTreeSet<String>,
    whole_manifest_acknowledged: &mut bool,
    evidence: &DeliveryEvidence,
) -> Result<()> {
    match &evidence.kind {
        DeliveryEvidenceKind::Included {
            input_hash,
            input_bytes,
        } => {
            if *state != ContextDeliveryState::Queued
                || *input_bytes != package.provider_input.len()
                || *input_hash != hash(package.provider_input.as_bytes())
            {
                return Err(denied(
                    "Included context must match the exact queued provider input",
                ));
            }
            *state = ContextDeliveryState::Included;
        }
        DeliveryEvidenceKind::ProviderAccepted {
            provider_receipt_id,
        } => {
            if !matches!(
                *state,
                ContextDeliveryState::Included | ContextDeliveryState::Acknowledged
            ) || provider_receipt_id.is_empty()
                || provider_receipt_id.len() > 256
                || provider_receipt_id.contains('\0')
            {
                return Err(denied("Provider acceptance requires prior exact inclusion and a bounded correlated receipt"));
            }
            if *state != ContextDeliveryState::Acknowledged {
                *state = ContextDeliveryState::ProviderAccepted;
            }
        }
        DeliveryEvidenceKind::AcknowledgedEvents { event_ids } => {
            let included: BTreeSet<_> = package
                .manifest
                .included_event_ids
                .iter()
                .cloned()
                .collect();
            if !matches!(
                *state,
                ContextDeliveryState::Included | ContextDeliveryState::ProviderAccepted
            ) || acknowledgment_capability != AcknowledgmentCapability::ExactEventIds
                || event_ids.is_empty()
                || !event_ids.is_subset(&included)
                || !event_ids.is_disjoint(acknowledged_event_ids)
            {
                return Err(denied("Event acknowledgment is unsupported or names context outside the delivered package"));
            }
            acknowledged_event_ids.extend(event_ids.iter().cloned());
            // Even every event ID excludes authority/roster; it cannot acknowledge the whole manifest.
        }
        DeliveryEvidenceKind::AcknowledgedManifest => {
            if !matches!(
                *state,
                ContextDeliveryState::Included | ContextDeliveryState::ProviderAccepted
            ) || acknowledgment_capability != AcknowledgmentCapability::ExactManifest
            {
                return Err(denied(
                    "This adapter has no qualified whole-manifest acknowledgment",
                ));
            }
            *acknowledged_event_ids = package
                .manifest
                .included_event_ids
                .iter()
                .cloned()
                .collect();
            *whole_manifest_acknowledged = true;
            *state = ContextDeliveryState::Acknowledged;
        }
    }
    Ok(())
}

pub(crate) fn key(run_id: Uuid, action_id: Uuid) -> String {
    format!("context.startup.v1:{run_id}:{action_id}")
}
fn validate_ids(run_id: Uuid, action_id: Uuid) -> Result<()> {
    if run_id.is_nil() || action_id.is_nil() {
        return Err(invalid("Context requires run and action identities"));
    }
    Ok(())
}
fn validate_command(id: &str) -> Result<()> {
    if id.is_empty() || id.len() > 128 || id.contains('\0') {
        return Err(invalid("A bounded context command identity is required"));
    }
    Ok(())
}
fn check_revision(expected: u64, actual: u64) -> Result<()> {
    if expected != actual {
        return Err(Error::StaleRevision { expected, actual });
    }
    Ok(())
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(hash(&serde_json::to_vec(value).map_err(persistence)?))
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

// Malformed durable evidence is terminal; operational IO/database failures retry.
fn context_evidence_error(error: codeswitch_storage::Error) -> Error {
    match error {
        codeswitch_storage::Error::IntegrityFailed
        | codeswitch_storage::Error::Json(_)
        | codeswitch_storage::Error::IdempotencyConflict => {
            denied("Context command evidence is invalid")
        }
        other => persistence(other),
    }
}
