//! Typed supervisor startup context. No worker writer lease or physical workspace is fabricated.
use super::*;
use crate::execution::{
    SupervisorExecutionRun, SupervisorRunBindings, SupervisorRunPhase, SupervisorRunState,
};

/// Core-only command. This cannot be constructed by deserializing renderer/provider JSON.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueSupervisorContextCommand {
    pub command_id: String,
    /// Revision of this run/action delivery record, initially zero.
    pub expected_revision: u64,
    pub run_id: Uuid,
    pub action_id: Uuid,
    pub run_generation: u64,
    /// Exact planning objective/draft revision or approved review plan selected by trusted retrieval.
    pub phase: SupervisorRunPhase,
    pub acknowledgment_capability: AcknowledgmentCapability,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorStartupContextBinding {
    pub run_id: Uuid,
    pub action_id: Uuid,
    pub run_generation: u64,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub execution: SupervisorRunBindings,
}

/// Exact correlation supplied to the trusted adapter, then returned by its observed operation.
/// The target alone is not a proof or an execution permit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorContextDeliveryTarget {
    pub run_id: Uuid,
    pub action_id: Uuid,
    pub dispatch_id: Uuid,
    pub runner_instance: Uuid,
    pub run_generation: u64,
    pub recipient_id: String,
    pub manifest_hash: String,
}

/// Immutable compiler package plus independent bounded delivery evidence. Never rewrite
/// `package.manifest.delivery_status`: it remains `notDelivered` even after acknowledgment.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorContextDeliveryRecord {
    pub revision: u64,
    pub binding: SupervisorStartupContextBinding,
    pub package: ContextPackage,
    pub acknowledgment_capability: AcknowledgmentCapability,
    pub state: ContextDeliveryState,
    pub dispatch_id: Option<Uuid>,
    pub evidence: Vec<DeliveryEvidence>,
    /// Exact event receipts only; this is not an aggregate recipient watermark.
    pub acknowledged_event_ids: BTreeSet<String>,
    pub whole_manifest_acknowledged: bool,
    pub recovery: Option<ContextRecoveryReason>,
}

#[derive(Debug, Clone)]
pub struct SupervisorContextDeliveryReceipt {
    pub record: SupervisorContextDeliveryRecord,
    pub duplicate: bool,
}

#[derive(Debug, Clone)]
pub struct SupervisorContextDeliverySnapshot {
    pub record: SupervisorContextDeliveryRecord,
    /// Computed from current durable execution authority, even before a recovery command.
    /// Historical Included/Accepted facts cannot imply a safe current execution outcome.
    pub recovery_required: bool,
}

/// Produced only by trusted adapter code after actual input serialization/transport observation.
/// A model's statement that it received something is not this object.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorContextDeliveryObservation {
    target: SupervisorContextDeliveryTarget,
    core_instance: Uuid,
    core_generation: u64,
    evidence: DeliveryEvidence,
}

impl SupervisorContextDeliveryObservation {
    /// `actual_input` is the exact context segment observed in the submitted provider request.
    /// Recording this means Included, not successful transport or provider acceptance.
    pub fn included(
        session: &CoreSession,
        target: SupervisorContextDeliveryTarget,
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
        target: SupervisorContextDeliveryTarget,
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
        target: SupervisorContextDeliveryTarget,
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
        target: SupervisorContextDeliveryTarget,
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
        target: SupervisorContextDeliveryTarget,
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
pub struct ObserveSupervisorContextCommand {
    pub command_id: String,
    pub expected_revision: u64,
    pub observation: SupervisorContextDeliveryObservation,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoverSupervisorContextCommand {
    pub command_id: String,
    pub expected_revision: u64,
    pub run_id: Uuid,
    pub action_id: Uuid,
}

#[derive(Serialize, Deserialize)]
struct StoredSupervisorDelivery {
    record: SupervisorContextDeliveryRecord,
    command_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    command_id: Option<String>,
}

impl ContextDeliveryService<'_> {
    pub fn supervisor_snapshot(
        &self,
        run_id: Uuid,
        action_id: Uuid,
    ) -> Result<Option<SupervisorContextDeliverySnapshot>> {
        let Some(record) = self.load_supervisor(run_id, action_id)? else {
            return Ok(None);
        };
        let execution = ExecutionAuthority::new(self.store).snapshot()?;
        let recovery_required = supervisor_recovery_reason(&record, &execution)?.is_some();
        Ok(Some(SupervisorContextDeliverySnapshot {
            record,
            recovery_required,
        }))
    }

    /// Creates exactly one startup package per prepared model action. Input comes from trusted
    /// scoped retrieval; accepting ContextPackage JSON here would bypass that trust boundary.
    pub fn compile_and_queue_supervisor(
        &self,
        session: &CoreSession,
        command: &QueueSupervisorContextCommand,
        input: ContextInput,
        options: &ContextOptions,
    ) -> Result<SupervisorContextDeliveryReceipt> {
        validate_command(&command.command_id)?;
        validate_ids(command.run_id, command.action_id)?;
        let execution = self.execution(session)?;
        let recipient = input
            .roster
            .iter()
            .find(|participant| participant.agent_id == input.binding.recipient_id)
            .ok_or_else(|| invalid("Supervisor context recipient is absent from its roster"))?;
        if recipient.generation != input.binding.supervisor_generation
            || recipient.parent_agent_id.is_some()
            || recipient.assignment_id.is_some()
        {
            return Err(denied(
                "Supervisor roster must identify the exact root supervisor generation",
            ));
        }
        let package = context::compile(input, options)?;
        self.queue_compiled_supervisor(session, command, package, execution)
    }

    /// Sealed core-owned input only; never deserialize this package from a caller.
    pub(crate) fn queue_compiled_supervisor(
        &self,
        session: &CoreSession,
        command: &QueueSupervisorContextCommand,
        package: ContextPackage,
        execution: crate::execution::ExecutionSnapshot,
    ) -> Result<SupervisorContextDeliveryReceipt> {
        validate_command(&command.command_id)?;
        validate_ids(command.run_id, command.action_id)?;
        self.execution(session)?;
        crate::admission::validate_context_package(&package)?;
        let envelope: serde_json::Value =
            serde_json::from_str(&package.provider_input).map_err(persistence)?;
        let roster: Vec<context::ContextParticipant> =
            serde_json::from_value(envelope["roster"].clone()).map_err(persistence)?;
        let recipient = roster
            .iter()
            .find(|p| p.agent_id == package.manifest.binding.recipient_id)
            .ok_or_else(|| invalid("Supervisor is absent from the sealed roster"))?;
        if recipient.generation != package.manifest.binding.supervisor_generation
            || recipient.parent_agent_id.is_some()
            || recipient.assignment_id.is_some()
        {
            return Err(denied(
                "Sealed roster must identify the exact root supervisor generation",
            ));
        }
        let digest = digest(&(session.instance(), session.generation(), command, &package))?;
        let key = supervisor_key(command.run_id, command.action_id);
        if let Some(receipt) = self.supervisor_receipt(&key, &command.command_id, &digest)? {
            self.execution(session)?;
            return Ok(receipt);
        }
        let prepared = (|| {
            let existing = self.load_supervisor(command.run_id, command.action_id)?;
            check_revision(
                command.expected_revision,
                existing.as_ref().map_or(0, |record| record.revision),
            )?;
            if existing.is_some() {
                return Err(invalid("Startup context for this action is immutable"));
            }
            let run = execution
                .supervisor_runs
                .get(&command.run_id)
                .ok_or_else(|| invalid("Context run does not exist"))?;
            validate_supervisor_run(session, run, command.run_generation)?;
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
            validate_supervisor_package(&package, run, &command.phase)?;
            Ok(SupervisorContextDeliveryRecord {
                revision: 1,
                binding: SupervisorStartupContextBinding {
                    run_id: command.run_id,
                    action_id: command.action_id,
                    run_generation: command.run_generation,
                    core_instance: session.instance(),
                    core_generation: session.generation(),
                    execution: run.bindings.clone(),
                },
                package,
                acknowledgment_capability: command.acknowledgment_capability,
                state: ContextDeliveryState::Queued,
                dispatch_id: None,
                evidence: vec![],
                acknowledged_event_ids: BTreeSet::new(),
                whole_manifest_acknowledged: false,
                recovery: None,
            })
        })();
        let record = match prepared {
            Ok(record) => record,
            Err(error) => {
                return self.raced_supervisor_receipt(
                    session,
                    &key,
                    &command.command_id,
                    &digest,
                    error,
                )
            }
        };
        self.commit_supervisor(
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

    pub fn observe_supervisor(
        &self,
        session: &CoreSession,
        command: &ObserveSupervisorContextCommand,
    ) -> Result<SupervisorContextDeliveryReceipt> {
        validate_command(&command.command_id)?;
        let target = &command.observation.target;
        validate_ids(target.run_id, target.action_id)?;
        let execution = self.execution(session)?;
        let digest = digest(&(session.instance(), session.generation(), command))?;
        let key = supervisor_key(target.run_id, target.action_id);
        if let Some(receipt) = self.supervisor_receipt(&key, &command.command_id, &digest)? {
            self.execution(session)?;
            return Ok(receipt);
        }
        let transitioned = (|| {
            let mut record = self
                .load_supervisor(target.run_id, target.action_id)?
                .ok_or_else(|| invalid("No startup context exists for this action"))?;
            check_revision(command.expected_revision, record.revision)?;
            apply_supervisor_observation(session, &execution, &mut record, &command.observation)?;
            record.revision = record
                .revision
                .checked_add(1)
                .ok_or_else(|| invalid("Context revision exhausted"))?;
            Ok(record)
        })();
        let record = match transitioned {
            Ok(record) => record,
            Err(error) => {
                return self.raced_supervisor_receipt(
                    session,
                    &key,
                    &command.command_id,
                    &digest,
                    error,
                )
            }
        };
        self.commit_supervisor(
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
    pub fn record_supervisor_recovery(
        &self,
        session: &CoreSession,
        command: &RecoverSupervisorContextCommand,
    ) -> Result<SupervisorContextDeliveryReceipt> {
        validate_command(&command.command_id)?;
        validate_ids(command.run_id, command.action_id)?;
        let execution = self.execution(session)?;
        let digest = digest(&(session.instance(), session.generation(), command))?;
        let key = supervisor_key(command.run_id, command.action_id);
        if let Some(receipt) = self.supervisor_receipt(&key, &command.command_id, &digest)? {
            self.execution(session)?;
            return Ok(receipt);
        }
        let transitioned = (|| {
            let mut record = self
                .load_supervisor(command.run_id, command.action_id)?
                .ok_or_else(|| invalid("No context record to recover"))?;
            check_revision(command.expected_revision, record.revision)?;
            if record.recovery.is_some() {
                return Err(denied("Context recovery was already recorded"));
            }
            record.recovery = Some(
                supervisor_recovery_reason(&record, &execution)?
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
                return self.raced_supervisor_receipt(
                    session,
                    &key,
                    &command.command_id,
                    &digest,
                    error,
                )
            }
        };
        self.commit_supervisor(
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

    fn load_supervisor(
        &self,
        run_id: Uuid,
        action_id: Uuid,
    ) -> Result<Option<SupervisorContextDeliveryRecord>> {
        validate_ids(run_id, action_id)?;
        let Some(projection) = self
            .store
            .load_projection(&supervisor_key(run_id, action_id))
            .map_err(persistence)?
        else {
            return Ok(None);
        };
        let stored: StoredSupervisorDelivery =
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

    pub(crate) fn authenticated_supervisor_record(
        &self,
        run_id: Uuid,
        action_id: Uuid,
    ) -> Result<Option<(String, SupervisorContextDeliveryRecord)>> {
        let key = supervisor_key(run_id, action_id);
        let Some(saved) = self
            .store
            .load_projection(&key)
            .map_err(context_evidence_error)?
        else {
            return Ok(None);
        };
        let stored: StoredSupervisorDelivery = serde_json::from_value(saved.value.clone())
            .map_err(|_| denied("Supervisor context receipt is malformed"))?;
        let Some(command) = stored.command_id.as_ref() else {
            return Ok(None);
        };
        let record = self.authenticated_supervisor_command(run_id, action_id, command)?;
        let proof = self
            .store
            .load_command_evidence(&key, command)
            .map_err(context_evidence_error)?
            .ok_or_else(|| denied("Supervisor context receipt is missing"))?;
        if proof.projection != saved.value
            || record.revision != saved.revision
            || serde_json::to_value(&record).map_err(persistence)?
                != serde_json::to_value(&stored.record).map_err(persistence)?
        {
            return Err(denied(
                "Supervisor context projection differs from its receipt",
            ));
        }
        Ok(Some((command.clone(), record)))
    }

    pub(crate) fn authenticated_supervisor_command(
        &self,
        run_id: Uuid,
        action_id: Uuid,
        command: &str,
    ) -> Result<SupervisorContextDeliveryRecord> {
        validate_ids(run_id, action_id)?;
        validate_command(command)?;
        let proof = self
            .store
            .load_command_evidence(&supervisor_key(run_id, action_id), command)
            .map_err(context_evidence_error)?
            .ok_or_else(|| denied("Supervisor context command receipt is missing"))?;
        let stored: StoredSupervisorDelivery = serde_json::from_value(proof.projection)
            .map_err(|_| denied("Supervisor context receipt is malformed"))?;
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
            || proof.events[0].kind != "supervisorContextDeliveryChanged"
        {
            return Err(denied(
                "Supervisor context receipt has inconsistent bindings",
            ));
        }
        crate::admission::validate_context_package(&record.package)?;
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
                return Err(denied(
                    "Supervisor context receipt has invalid evidence order",
                ));
            }
            if matches!(evidence.kind, DeliveryEvidenceKind::ProviderAccepted { .. }) {
                if accepted {
                    return Err(denied("Supervisor context receipt repeats acceptance"));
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
            return Err(denied(
                "Supervisor context state differs from original evidence",
            ));
        }
        Ok(record)
    }

    fn supervisor_receipt(
        &self,
        key: &str,
        command: &str,
        digest: &str,
    ) -> Result<Option<SupervisorContextDeliveryReceipt>> {
        let Some(value) = self
            .store
            .load_command_projection(key, command)
            .map_err(persistence)?
        else {
            return Ok(None);
        };
        let stored: StoredSupervisorDelivery =
            serde_json::from_value(value).map_err(persistence)?;
        if stored.command_digest != digest {
            return Err(invalid(
                "Command identity was already used for different context data",
            ));
        }
        Ok(Some(SupervisorContextDeliveryReceipt {
            record: stored.record,
            duplicate: true,
        }))
    }

    fn raced_supervisor_receipt(
        &self,
        session: &CoreSession,
        key: &str,
        command: &str,
        digest: &str,
        error: Error,
    ) -> Result<SupervisorContextDeliveryReceipt> {
        self.execution(session)?;
        self.supervisor_receipt(key, command, digest)?.ok_or(error)
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_supervisor(
        &self,
        session: &CoreSession,
        key: &str,
        command: &str,
        expected_revision: u64,
        digest: &str,
        record: SupervisorContextDeliveryRecord,
        execution_revision: u64,
        kind: &str,
    ) -> Result<SupervisorContextDeliveryReceipt> {
        let value = serde_json::to_value(StoredSupervisorDelivery {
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
            "supervisorContextDeliveryChanged",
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
                Ok(SupervisorContextDeliveryReceipt {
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
                self.raced_supervisor_receipt(session, key, command, digest, error)
            }
        }
    }
}

fn validate_supervisor_package(
    package: &ContextPackage,
    run: &SupervisorExecutionRun,
    phase: &SupervisorRunPhase,
) -> Result<()> {
    let binding = &package.manifest.binding;
    let execution = &run.bindings;
    let phase_matches = match (&binding.phase, &execution.phase) {
        (
            ContextPhase::DraftPlanning { draft_revision },
            SupervisorRunPhase::Planning {
                draft_revision: expected,
                ..
            },
        ) => draft_revision == expected && binding.approved_plan_revision == 0,
        (
            ContextPhase::ApprovedExecution,
            SupervisorRunPhase::Review {
                approved_plan_revision,
            },
        ) => binding.approved_plan_revision == *approved_plan_revision,
        _ => false,
    };
    if !phase_matches
        || &execution.phase != phase
        || binding.simulation
        || binding.assignment_id.is_some()
        || binding.assignment_generation.is_some()
        || binding.workspace_id.is_some()
        || binding.workspace_generation.is_some()
        || binding.project_id != execution.project_id.to_string()
        || binding.conversation_id != execution.conversation_id.to_string()
        || binding.recipient_id != execution.supervisor_id.to_string()
        || binding.team_id != execution.team_id.to_string()
        || binding.supervisor_generation != execution.supervisor_generation
        || binding.account_binding_id.as_deref()
            != Some(execution.connection.id.to_string().as_str())
        || binding.account_generation != Some(execution.connection.generation)
        || binding.policy_revision != execution.policy_revision
        || package.manifest.delivery_status != "notDelivered"
    {
        return Err(denied("Supervisor context must match its exact project, conversation, recipient, team, account, policy and planning/review phase without workspace authority"));
    }
    Ok(())
}

fn validate_supervisor_run(
    session: &CoreSession,
    run: &SupervisorExecutionRun,
    generation: u64,
) -> Result<()> {
    if run.state != SupervisorRunState::Active
        || run.generation != generation
        || run.admitted_core_generation != session.generation()
    {
        return Err(denied(
            "Supervisor context run is fenced or requires reconciliation",
        ));
    }
    Ok(())
}

fn supervisor_recovery_reason(
    record: &SupervisorContextDeliveryRecord,
    state: &ExecutionSnapshot,
) -> Result<Option<ContextRecoveryReason>> {
    let run = state
        .supervisor_runs
        .get(&record.binding.run_id)
        .ok_or_else(|| Error::Persistence("Supervisor context execution run is missing".into()))?;
    let action = run.actions.get(&record.binding.action_id).ok_or_else(|| {
        Error::Persistence("Supervisor context execution action is missing".into())
    })?;
    // Closing requires the run's trusted reconciliation proof. Preserve history after closure.
    if run.state == SupervisorRunState::Closed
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
    if run.state == SupervisorRunState::ReconciliationRequired
        || action.state == ExecutionActionState::Unknown
    {
        return Ok(Some(ContextRecoveryReason::ExecutionRequiresReconciliation));
    }
    Ok(None)
}

fn apply_supervisor_observation(
    session: &CoreSession,
    execution: &ExecutionSnapshot,
    record: &mut SupervisorContextDeliveryRecord,
    observation: &SupervisorContextDeliveryObservation,
) -> Result<()> {
    let target = &observation.target;
    let run = execution
        .supervisor_runs
        .get(&target.run_id)
        .ok_or_else(|| invalid("Observed supervisor context run does not exist"))?;
    validate_supervisor_run(session, run, target.run_generation)?;
    let action = run
        .actions
        .get(&target.action_id)
        .ok_or_else(|| invalid("Observed supervisor context action does not exist"))?;
    if observation.core_instance != session.instance()
        || observation.core_generation != session.generation()
        || observation.evidence.observing_core_generation != session.generation()
        || record.binding.core_generation != session.generation()
        || record.binding.core_instance != session.instance()
        || record.binding.execution != run.bindings
        || record.binding.run_generation != target.run_generation
        || run.bindings.runner_instance != target.runner_instance
        || target.dispatch_id.is_nil()
        || action.dispatch_id != Some(target.dispatch_id)
        || action.state != ExecutionActionState::Dispatched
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
        || (matches!(
            observation.evidence.kind,
            DeliveryEvidenceKind::ProviderAccepted { .. }
        ) && record
            .evidence
            .iter()
            .any(|e| matches!(e.kind, DeliveryEvidenceKind::ProviderAccepted { .. })))
    {
        return Err(denied("Supervisor context observation has stale authority, identity, dispatch, sequence or input binding"));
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

pub(crate) fn supervisor_key(run_id: Uuid, action_id: Uuid) -> String {
    format!("context.supervisor-startup.v1:{run_id}:{action_id}")
}
