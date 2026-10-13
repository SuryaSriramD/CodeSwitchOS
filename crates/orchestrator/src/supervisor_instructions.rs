//! Durable supervisor decisions and scoped proposals, never execution or delivery.
//! Only successful, admitted, claimed reviews with accepted exact input may decide evidence.
use crate::{
    admission::{
        self, AdmissionService, AdmissionSnapshot, AdmissionState, AdmissionSubject,
        AdmittedAttempt,
    },
    connections::{self, ConnectionStatus},
    context_delivery::{ContextDeliveryService, DeliveryEvidenceKind},
    execution::{
        self, ActionKind, CoreSession, ExecutionActionState, ExecutionAuthority, ExecutionSnapshot,
        SupervisorRunPhase, SupervisorRunState,
    },
    plans::{self, PlanRegistry},
    team_context::{SupervisorTeamContextSnapshot, TeamContextService},
    team_inbox::{InboxRecipient, InboxRole, InboxSourceReference, TeamInboxService},
    Error, Result,
};
use codeswitch_storage::{
    redact_text, CommandEvidence, CommitInventory, NewEvent, ProjectionGuard, ProjectionUpdate,
    Store,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use uuid::Uuid;

const MAX_EVIDENCE: usize = 16;
const MAX_INSTRUCTIONS: usize = 2;
const PREFIX_SCAN: u64 = 64;

/// Historical selection metadata, not a capability. Only compile_pending_review
/// constructs it for the compiler after checking the current decision ledger.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingReviewSelection {
    pub(crate) recipient: InboxRecipient,
    pub(crate) decision_revision: u64,
    pub(crate) sequences: Vec<u64>,
}
impl PendingReviewSelection {
    pub(crate) fn guard(&self) -> Result<ProjectionGuard> {
        Ok(ProjectionGuard {
            key: head_key(&self.recipient)?,
            expected_revision: self.decision_revision,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SupervisorDecisionSource {
    pub run_id: Uuid,
    pub action_id: Uuid,
    pub run_generation: u64,
    pub context_receipt_command_id: String,
    pub admission_command_id: String,
    pub result_command_id: String,
}

/// Guidance is untrusted provider output. Exact approved scope declarations are
/// selected metadata, not path permissions, a shell command, or a spending grant.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedInstructionProposal {
    pub instruction_id: Uuid,
    pub target: InboxRecipient,
    pub approved_scope: Vec<String>,
    pub guidance: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SupervisorDecisionKind {
    NoChange,
    ProposeInstructions,
}

/// Trusted broker constructs this; actor/receipt authority is never deserialized
/// from provider arguments or renderer JSON.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordSupervisorDecisionCommand {
    pub command_id: String,
    pub decision_id: Uuid,
    pub expected_decision_revision: u64,
    pub expected_team_revision: u64,
    pub supervisor: InboxRecipient,
    pub source: SupervisorDecisionSource,
    pub evidence_sequences: Vec<u64>,
    pub kind: SupervisorDecisionKind,
    pub note: String,
    pub instructions: Vec<ScopedInstructionProposal>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SupervisorInstructionState {
    ProposedPendingAdmission,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SupervisorInstructionRecord {
    pub instruction_id: Uuid,
    pub decision_id: Uuid,
    pub sequence: u64,
    pub target: InboxRecipient,
    pub approved_scope: Vec<String>,
    pub guidance: String,
    pub state: SupervisorInstructionState,
    pub delivery_status: String,
    pub execution_available: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SupervisorDecisionEvidence {
    pub sequence: u64,
    pub update_id: String,
    pub source: InboxSourceReference,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SupervisorDecisionProgress {
    pub revision: u64,
    pub decided_through: u64,
    pub observed_queue_bound: u64,
    pub has_more: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SupervisorDecisionRecord {
    pub revision: u64,
    pub command_id: String,
    pub request_digest: String,
    pub decision_id: Uuid,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub team_revision: u64,
    pub supervisor: InboxRecipient,
    pub source: SupervisorDecisionSource,
    pub source_digest: String,
    /// Original admitted supervisor scope only; never authorizes the target's next turn.
    pub source_attempt: AdmittedAttempt,
    pub evidence: Vec<SupervisorDecisionEvidence>,
    pub kind: SupervisorDecisionKind,
    pub note: String,
    pub instructions: Vec<SupervisorInstructionRecord>,
    pub progress: SupervisorDecisionProgress,
    pub recorded_at: String,
    pub execution_available: bool,
}
#[derive(Debug, Clone)]
pub struct SupervisorDecisionReceipt {
    pub record: SupervisorDecisionRecord,
    pub duplicate: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorInstructionPage {
    pub target: InboxRecipient,
    pub proposed_through: u64,
    pub entries: Vec<SupervisorInstructionRecord>,
    pub next_after: Option<u64>,
    pub execution_available: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DecisionLink {
    decision_id: Uuid,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DecisionHead {
    revision: u64,
    recipient: InboxRecipient,
    decision_id: Uuid,
    progress: SupervisorDecisionProgress,
    prefix: Option<PrefixProvenance>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PrefixProvenance {
    command_id: String,
    started_after: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InstructionHead {
    revision: u64,
    target: InboxRecipient,
    instruction_id: Uuid,
}
struct SourceProof {
    snapshot: SupervisorTeamContextSnapshot,
    attempt: AdmittedAttempt,
    digest: String,
    context_revision: u64,
    result_evidence: Uuid,
}

pub struct SupervisorInstructionService<'a> {
    store: &'a Store,
}
impl<'a> SupervisorInstructionService<'a> {
    pub fn new(store: &'a Store) -> Self {
        Self { store }
    }

    /// Explicitly select <=16 unresolved entries, even if a prior failed review
    /// included/accepted them. A separately prepared fresh review action is required.
    pub fn compile_pending_review(
        &self,
        session: &CoreSession,
        command: &crate::context_delivery::QueueSupervisorContextCommand,
        input: crate::context::ContextInput,
        options: &crate::context::ContextOptions,
        sequences: &[u64],
    ) -> Result<crate::context_delivery::SupervisorContextDeliveryReceipt> {
        if sequences.is_empty()
            || sequences.len() > MAX_EVIDENCE
            || sequences.contains(&0)
            || sequences.windows(2).any(|p| p[0] >= p[1])
        {
            return Err(invalid());
        }
        let execution = current_core(self.store, session)?;
        let run = execution
            .supervisor_runs
            .get(&command.run_id)
            .ok_or_else(invalid)?;
        if !matches!(run.bindings.phase, SupervisorRunPhase::Review { .. }) {
            return Err(invalid());
        }
        let recipients =
            TeamInboxService::new(self.store).recipients(session, run.bindings.team_id)?;
        let recipient = recipients
            .recipients
            .into_iter()
            .find(|r| r.role == InboxRole::Supervisor && r.agent_id == run.bindings.supervisor_id)
            .ok_or_else(invalid)?;
        if let Some(saved) = TeamContextService::new(self.store)
            .supervisor_snapshot(command.run_id, command.action_id)?
        {
            let selection = saved.pending_decision_selection.ok_or_else(invalid)?;
            if selection.recipient != recipient || selection.sequences != sequences {
                return Err(denied(
                    "Pending review selection is already sealed for another request",
                ));
            }
            return TeamContextService::new(self.store)
                .compile_supervisor_pending_review(session, command, input, options, selection);
        }
        let progress = self.progress(&recipient)?;
        for sequence in sequences {
            TeamInboxService::new(self.store).context_entry(&recipient, *sequence)?;
            if self.decided_entry(&recipient, *sequence)?.is_some() {
                return Err(denied("A selected review entry is already decided"));
            }
        }
        TeamContextService::new(self.store).compile_supervisor_pending_review(
            session,
            command,
            input,
            options,
            PendingReviewSelection {
                recipient,
                decision_revision: progress.revision,
                sequences: sequences.to_vec(),
            },
        )
    }

    pub fn record_decision(
        &self,
        session: &CoreSession,
        command: &RecordSupervisorDecisionCommand,
    ) -> Result<SupervisorDecisionReceipt> {
        match self.record_once(session, command) {
            Ok(receipt) => Ok(receipt),
            Err(error) => {
                current_core(self.store, session)?;
                let normalized = normalized(command)?;
                if let Some(saved) = self.decision(command.decision_id)? {
                    if saved.command_id == command.command_id
                        && saved.request_digest == digest(&normalized)?
                        && saved.core_instance == session.instance()
                        && saved.core_generation == session.generation()
                    {
                        current_core(self.store, session)?;
                        return Ok(SupervisorDecisionReceipt {
                            record: saved,
                            duplicate: true,
                        });
                    }
                }
                Err(error)
            }
        }
    }
    fn record_once(
        &self,
        session: &CoreSession,
        command: &RecordSupervisorDecisionCommand,
    ) -> Result<SupervisorDecisionReceipt> {
        let command = normalized(command)?;
        let request_digest = digest(&command)?;
        let execution = current_core(self.store, session)?;
        if let Some(saved) = self.decision(command.decision_id)? {
            if saved.command_id != command.command_id
                || saved.request_digest != request_digest
                || saved.core_instance != session.instance()
                || saved.core_generation != session.generation()
            {
                return Err(denied(
                    "Decision identity is immutable and cannot be replayed by another core",
                ));
            }
            current_core(self.store, session)?;
            return Ok(SupervisorDecisionReceipt {
                record: saved,
                duplicate: true,
            });
        }
        let source = self.source(&command.source)?;
        let run = execution
            .supervisor_runs
            .get(&command.source.run_id)
            .ok_or_else(invalid)?;
        let action = run
            .actions
            .get(&command.source.action_id)
            .ok_or_else(invalid)?;
        if source.snapshot.core_instance != session.instance()
            || source.snapshot.core_generation != session.generation()
            || source.snapshot.recipient.as_ref() != Some(&command.supervisor)
            || source.snapshot.team_revision != command.expected_team_revision
            || run.state != SupervisorRunState::Active
            || run.admitted_core_generation != session.generation()
            || run.generation != command.source.run_generation
            || action.state != ExecutionActionState::Succeeded
            || action.kind != ActionKind::ModelAttempt
            || action.dispatch_id != Some(source.attempt.dispatch_id)
            || action.result_evidence != Some(source.result_evidence)
            || run.bindings != source.snapshot_run_bindings(self.store, &command.source)?
        {
            return Err(denied(
                "Decision requires the current successful supervisor review action",
            ));
        }
        let plan_guard =
            PlanRegistry::new(self.store).validate_supervisor_binding(&run.bindings)?;
        if plan_guard.expected_revision != command.expected_team_revision {
            return Err(denied("Decision plan revision changed"));
        }
        let recipients =
            TeamInboxService::new(self.store).recipients(session, command.supervisor.team_id)?;
        if command.supervisor.role != InboxRole::Supervisor
            || !recipients.recipients.contains(&command.supervisor)
        {
            return Err(invalid());
        }
        let admission = AdmissionService::new(self.store).snapshot()?;
        let current_attempt = admission
            .attempts
            .get(&source.attempt.dispatch_id)
            .ok_or_else(invalid)?;
        if !matches!(
            current_attempt.state,
            AdmissionState::Claimed | AdmissionState::Reconciled
        ) || immutable_attempt(current_attempt)? != immutable_attempt(&source.attempt)?
            || admission
                .policies
                .get(&source.attempt.project_id)
                .is_none_or(|p| p.revision != source.attempt.policy_revision)
        {
            return Err(denied(
                "Supervisor source admission or current policy changed",
            ));
        }
        let registry = connections::load_registry(self.store)?;
        if !registry.connections.iter().any(|c| {
            c.id == source.attempt.connection.id.to_string()
                && c.status == ConnectionStatus::Connected
                && c.generation == source.attempt.connection.generation
                && c.provider == source.attempt.connection.provider
                && c.account_fingerprint == source.attempt.connection.account_fingerprint
                && c.version == source.attempt.connection.runtime_version
        }) {
            return Err(denied("Supervisor account binding changed"));
        }
        let old = self.progress(&command.supervisor)?;
        if old.revision != command.expected_decision_revision {
            return Err(Error::StaleRevision {
                expected: command.expected_decision_revision,
                actual: old.revision,
            });
        }
        if self
            .store
            .load_projection(&source_key(&command.source))
            .map_err(persist)?
            .is_some()
        {
            return Err(denied(
                "This supervisor action already recorded its decision",
            ));
        }
        let team = PlanRegistry::new(self.store)
            .snapshot(command.supervisor.team_id)?
            .ok_or_else(invalid)?;
        let approved = team.approved.as_ref().ok_or_else(invalid)?;
        let mut evidence = Vec::new();
        let mut updates = Vec::new();
        for sequence in &command.evidence_sequences {
            let entry = source
                .snapshot
                .entries
                .iter()
                .find(|entry| entry.sequence == *sequence)
                .ok_or_else(|| {
                    denied("Only named evidence actually in the accepted review may be decided")
                })?;
            if self
                .decided_entry(&command.supervisor, *sequence)?
                .is_some()
            {
                return Err(denied(
                    "Evidence was already decided; use a new review of pending evidence",
                ));
            }
            evidence.push(SupervisorDecisionEvidence {
                sequence: *sequence,
                update_id: entry.update.update_id.clone(),
                source: entry.update.source.clone(),
            });
            updates.push(ProjectionUpdate {
                key: fact_key(&command.supervisor, *sequence)?,
                expected_revision: 0,
                value: value(&DecisionLink {
                    decision_id: command.decision_id,
                })?,
            });
        }
        let mut instructions = Vec::new();
        for proposal in &command.instructions {
            if !recipients.recipients.contains(&proposal.target)
                || proposal.target.project_id != command.supervisor.project_id
                || proposal.target.role != InboxRole::Worker
                || proposal.target.parent_agent_id != Some(command.supervisor.agent_id)
                || proposal.target.parent_generation != Some(command.supervisor.generation)
            {
                return Err(denied(
                    "Only the exact immediate parent may propose work to this assignment",
                ));
            }
            let assignment = approved
                .assignments
                .iter()
                .find(|a| {
                    Some(a.id) == proposal.target.assignment_id
                        && a.generation == proposal.target.generation
                        && a.worker_id == proposal.target.agent_id
                })
                .ok_or_else(invalid)?;
            if proposal
                .approved_scope
                .iter()
                .any(|scope| !assignment.scope.contains(scope))
            {
                return Err(denied(
                    "Instruction scope must select exact approved declarations",
                ));
            }
            let sequence = self
                .instruction_head(&proposal.target)?
                .map_or(0, |h| h.revision)
                .checked_add(1)
                .ok_or_else(invalid)?;
            let record = SupervisorInstructionRecord {
                instruction_id: proposal.instruction_id,
                decision_id: command.decision_id,
                sequence,
                target: proposal.target.clone(),
                approved_scope: proposal.approved_scope.clone(),
                guidance: proposal.guidance.clone(),
                state: SupervisorInstructionState::ProposedPendingAdmission,
                delivery_status: "notQueued".into(),
                execution_available: false,
            };
            updates.push(ProjectionUpdate {
                key: instruction_key(record.instruction_id),
                expected_revision: 0,
                value: value(&record)?,
            });
            updates.push(ProjectionUpdate {
                key: instruction_position_key(&record.target, sequence)?,
                expected_revision: 0,
                value: value(&record)?,
            });
            updates.push(ProjectionUpdate {
                key: instruction_head_key(&record.target)?,
                expected_revision: sequence - 1,
                value: value(&InstructionHead {
                    revision: sequence,
                    target: record.target.clone(),
                    instruction_id: record.instruction_id,
                })?,
            });
            instructions.push(record);
        }
        let bound = TeamInboxService::new(self.store).context_queued(&command.supervisor)?;
        let mut through = old.decided_through;
        let end = through.saturating_add(PREFIX_SCAN).min(bound);
        while through < end
            && (command.evidence_sequences.contains(&(through + 1))
                || self
                    .decided_entry(&command.supervisor, through + 1)?
                    .is_some())
        {
            through += 1;
        }
        let progress = SupervisorDecisionProgress {
            revision: old.revision.checked_add(1).ok_or_else(invalid)?,
            decided_through: through,
            observed_queue_bound: bound,
            has_more: through == end && end < bound,
        };
        let record = SupervisorDecisionRecord {
            revision: 1,
            command_id: command.command_id.clone(),
            request_digest,
            decision_id: command.decision_id,
            core_instance: session.instance(),
            core_generation: session.generation(),
            team_revision: command.expected_team_revision,
            supervisor: command.supervisor.clone(),
            source: command.source.clone(),
            source_digest: source.digest,
            source_attempt: source.attempt,
            evidence,
            kind: command.kind,
            note: command.note,
            instructions,
            progress: progress.clone(),
            recorded_at: chrono::Utc::now().to_rfc3339(),
            execution_available: false,
        };
        updates.push(ProjectionUpdate {
            key: head_key(&record.supervisor)?,
            expected_revision: old.revision,
            value: value(&DecisionHead {
                revision: progress.revision,
                recipient: record.supervisor.clone(),
                decision_id: record.decision_id,
                progress,
                prefix: None,
            })?,
        });
        updates.push(ProjectionUpdate {
            key: source_key(&record.source),
            expected_revision: 0,
            value: value(&DecisionLink {
                decision_id: record.decision_id,
            })?,
        });
        let encoded = value(&record)?;
        if serde_json::to_vec(&encoded).map_err(persist)?.len() > 128 * 1024 {
            return Err(invalid());
        }
        let mut events = vec![NewEvent::new(
            record.supervisor.project_id.to_string(),
            "supervisorDecisionRecorded",
            encoded.clone(),
        )];
        events.extend(record.instructions.iter().map(|i| {
            NewEvent::new(
                i.target.project_id.to_string(),
                "supervisorInstructionProposed",
                value(i).expect("serializable instruction"),
            )
        }));
        let mut inventory =
            CommitInventory::project(&record.supervisor.project_id.to_string(), events.len());
        inventory.companions = updates
            .iter()
            .map(|update| (update.key.clone(), inventory.primary.clone()))
            .collect();
        let result = self.store.commit_with_inventory(
            &decision_key(record.decision_id),
            0,
            &record.command_id,
            &encoded,
            &events,
            &updates,
            &[
                plan_guard,
                ProjectionGuard {
                    key: execution::KEY.into(),
                    expected_revision: execution.revision,
                },
                ProjectionGuard {
                    key: admission::KEY.into(),
                    expected_revision: admission.revision,
                },
                ProjectionGuard {
                    key: connections::KEY.into(),
                    expected_revision: registry.revision,
                },
                ProjectionGuard {
                    key: crate::context_delivery::supervisor_key(
                        record.source.run_id,
                        record.source.action_id,
                    ),
                    expected_revision: source.context_revision,
                },
            ],
            &inventory,
        );
        current_core(self.store, session)?;
        match result {
            Ok(committed) => {
                let saved = self.decision(record.decision_id)?.ok_or_else(invalid)?;
                if saved.request_digest != record.request_digest
                    || saved.core_instance != session.instance()
                    || saved.core_generation != session.generation()
                {
                    return Err(invalid());
                }
                current_core(self.store, session)?;
                Ok(SupervisorDecisionReceipt {
                    record: saved,
                    duplicate: committed.duplicate,
                })
            }
            Err(error) => {
                if let Some(saved) = self.decision(record.decision_id)? {
                    if saved.request_digest == record.request_digest
                        && saved.core_instance == session.instance()
                        && saved.core_generation == session.generation()
                    {
                        current_core(self.store, session)?;
                        return Ok(SupervisorDecisionReceipt {
                            record: saved,
                            duplicate: true,
                        });
                    }
                }
                Err(persist(error))
            }
        }
    }

    pub fn decision(&self, id: Uuid) -> Result<Option<SupervisorDecisionRecord>> {
        let key = decision_key(id);
        let Some(saved) = self.store.load_projection(&key).map_err(persist)? else {
            return Ok(None);
        };
        let record: SupervisorDecisionRecord =
            serde_json::from_value(saved.value.clone()).map_err(persist)?;
        let receipt = receipt(self.store, &key, &record.command_id)?;
        if saved.revision != 1
            || record.revision != 1
            || record.decision_id != id
            || record.execution_available
            || receipt.projection != saved.value
            || receipt.result.revision != 1
            || receipt.events.len() != 1 + record.instructions.len()
            || receipt.events[0].kind != "supervisorDecisionRecorded"
            || receipt.events[0].project_id != record.supervisor.project_id.to_string()
            || receipt.events[0].payload != saved.value
            || record.evidence.is_empty()
            || record.evidence.len() > MAX_EVIDENCE
            || record.instructions.len() > MAX_INSTRUCTIONS
        {
            return Err(invalid());
        }
        let source = self.source(&record.source)?;
        if source.digest != record.source_digest
            || value(&source.attempt)? != value(&record.source_attempt)?
            || source.snapshot.recipient.as_ref() != Some(&record.supervisor)
            || source.snapshot.team_revision != record.team_revision
            || source.snapshot.core_instance != record.core_instance
            || source.snapshot.core_generation != record.core_generation
        {
            return Err(invalid());
        }
        for evidence in &record.evidence {
            if !source.snapshot.entries.iter().any(|e| {
                e.sequence == evidence.sequence
                    && e.update.update_id == evidence.update_id
                    && e.update.source == evidence.source
            }) {
                return Err(invalid());
            }
        }
        for (instruction, event) in record
            .instructions
            .iter()
            .zip(receipt.events.iter().skip(1))
        {
            if instruction.decision_id != id
                || instruction.execution_available
                || instruction.delivery_status != "notQueued"
                || instruction.target.parent_agent_id != Some(record.supervisor.agent_id)
                || instruction.target.parent_generation != Some(record.supervisor.generation)
                || event.kind != "supervisorInstructionProposed"
                || event.project_id != record.supervisor.project_id.to_string()
                || event.payload != value(instruction)?
            {
                return Err(invalid());
            }
        }
        Ok(Some(record))
    }

    pub fn instruction(&self, id: Uuid) -> Result<Option<SupervisorInstructionRecord>> {
        let Some(saved) = self
            .store
            .load_projection(&instruction_key(id))
            .map_err(persist)?
        else {
            return Ok(None);
        };
        let record: SupervisorInstructionRecord =
            serde_json::from_value(saved.value).map_err(persist)?;
        let decision = self.decision(record.decision_id)?.ok_or_else(invalid)?;
        if saved.revision != 1
            || record.instruction_id != id
            || !decision.instructions.contains(&record)
        {
            return Err(invalid());
        }
        Ok(Some(record))
    }
    pub fn progress(&self, recipient: &InboxRecipient) -> Result<SupervisorDecisionProgress> {
        Ok(self
            .progress_head(recipient)?
            .map_or_else(SupervisorDecisionProgress::default, |head| head.progress))
    }
    fn progress_head(&self, recipient: &InboxRecipient) -> Result<Option<DecisionHead>> {
        let key = head_key(recipient)?;
        let Some(saved) = self.store.load_projection(&key).map_err(persist)? else {
            return Ok(None);
        };
        let head: DecisionHead = serde_json::from_value(saved.value).map_err(persist)?;
        let decision = self.decision(head.decision_id)?.ok_or_else(invalid)?;
        if saved.revision != head.revision
            || head.recipient != *recipient
            || decision.supervisor != *recipient
            || head.progress.revision != head.revision
        {
            return Err(invalid());
        }
        if let Some(prefix) = &head.prefix {
            let original = receipt(self.store, &key, &prefix.command_id)?;
            if original.projection != value(&head)?
                || original.result.revision != head.revision
                || original.events.len() != 1
                || original.events[0].kind != "supervisorDecisionPrefixAdvanced"
                || original.events[0].project_id != recipient.project_id.to_string()
                || original.events[0].payload != value(&head)?
                || head.progress.decided_through <= prefix.started_after
                || head.progress.decided_through > prefix.started_after.saturating_add(PREFIX_SCAN)
                || head.progress.decided_through > head.progress.observed_queue_bound
            {
                return Err(invalid());
            }
            for sequence in prefix.started_after + 1..=head.progress.decided_through {
                if self.decided_entry(recipient, sequence)?.is_none() {
                    return Err(invalid());
                }
            }
        } else if decision.progress != head.progress {
            return Err(invalid());
        }
        Ok(Some(head))
    }
    fn prefix_receipt(
        &self,
        recipient: &InboxRecipient,
        command: &str,
        expected_revision: u64,
    ) -> Result<Option<SupervisorDecisionProgress>> {
        let Some(original) = self
            .store
            .load_command_evidence(&head_key(recipient)?, command)
            .map_err(persist)?
        else {
            return Ok(None);
        };
        let head: DecisionHead =
            serde_json::from_value(original.projection.clone()).map_err(persist)?;
        let prefix = head.prefix.as_ref().ok_or_else(invalid)?;
        let source = self.decision(head.decision_id)?.ok_or_else(invalid)?;
        if source.supervisor != *recipient
            || head.recipient != *recipient
            || Some(head.revision) != expected_revision.checked_add(1)
            || head.progress.revision != head.revision
            || prefix.command_id != command
            || original.result.revision != head.revision
            || original.events.len() != 1
            || original.events[0].project_id != recipient.project_id.to_string()
            || original.events[0].kind != "supervisorDecisionPrefixAdvanced"
            || original.events[0].payload != original.projection
            || head.progress.decided_through <= prefix.started_after
            || head.progress.decided_through > prefix.started_after.saturating_add(PREFIX_SCAN)
            || head.progress.decided_through > head.progress.observed_queue_bound
        {
            return Err(invalid());
        }
        for sequence in prefix.started_after + 1..=head.progress.decided_through {
            if self.decided_entry(recipient, sequence)?.is_none() {
                return Err(invalid());
            }
        }
        Ok(Some(head.progress))
    }
    /// Bookkeeping only. Advance at most 64 already authenticated decision facts,
    /// including after restart; this cannot decide another event or issue work.
    pub fn reconcile_progress(
        &self,
        session: &CoreSession,
        recipient: &InboxRecipient,
        expected_revision: u64,
    ) -> Result<SupervisorDecisionProgress> {
        let execution = current_core(self.store, session)?;
        let recipients =
            TeamInboxService::new(self.store).recipients(session, recipient.team_id)?;
        if recipient.role != InboxRole::Supervisor || !recipients.recipients.contains(recipient) {
            return Err(invalid());
        }
        let Some(mut head) = self.progress_head(recipient)? else {
            if expected_revision != 0 {
                return Err(invalid());
            }
            current_core(self.store, session)?;
            return Ok(SupervisorDecisionProgress::default());
        };
        let key = head_key(recipient)?;
        let command = format!(
            "supervisor-decision-prefix.{}.{}",
            digest(recipient)?,
            expected_revision
        );
        if head.revision != expected_revision {
            if let Some(original) = self.prefix_receipt(recipient, &command, expected_revision)? {
                current_core(self.store, session)?;
                return Ok(original);
            }
            return Err(Error::StaleRevision {
                expected: expected_revision,
                actual: head.revision,
            });
        }
        let bound = TeamInboxService::new(self.store).context_queued(recipient)?;
        let start = head.progress.decided_through;
        let end = start.saturating_add(PREFIX_SCAN).min(bound);
        let mut through = start;
        while through < end && self.decided_entry(recipient, through + 1)?.is_some() {
            through += 1;
        }
        if through == start {
            current_core(self.store, session)?;
            return Ok(head.progress);
        }
        head.revision = expected_revision.checked_add(1).ok_or_else(invalid)?;
        head.progress = SupervisorDecisionProgress {
            revision: head.revision,
            decided_through: through,
            observed_queue_bound: bound,
            has_more: through == end && end < bound,
        };
        head.prefix = Some(PrefixProvenance {
            command_id: command.clone(),
            started_after: start,
        });
        let encoded = value(&head)?;
        let result = self.store.commit_with_inventory(
            &key,
            expected_revision,
            &command,
            &encoded,
            &[NewEvent::new(
                recipient.project_id.to_string(),
                "supervisorDecisionPrefixAdvanced",
                encoded.clone(),
            )],
            &[],
            &[
                ProjectionGuard {
                    key: execution::KEY.into(),
                    expected_revision: execution.revision,
                },
                ProjectionGuard {
                    key: plans::projection_key(recipient.team_id),
                    expected_revision: recipients.team_revision,
                },
            ],
            &CommitInventory::project(&recipient.project_id.to_string(), 1),
        );
        current_core(self.store, session)?;
        if let Some(original) = self.prefix_receipt(recipient, &command, expected_revision)? {
            current_core(self.store, session)?;
            return Ok(original);
        }
        result.map_err(persist)?;
        Err(invalid())
    }
    pub fn pending(
        &self,
        target: &InboxRecipient,
        after: u64,
        limit: usize,
    ) -> Result<SupervisorInstructionPage> {
        if limit == 0 || limit > 16 || target.role != InboxRole::Worker {
            return Err(invalid());
        }
        let through = self
            .instruction_head(target)?
            .map_or(0, |head| head.revision);
        if after > through {
            return Err(invalid());
        }
        let end = after.saturating_add(limit as u64).min(through);
        let mut entries = Vec::new();
        for offset in 1..=end.saturating_sub(after) {
            let sequence = after + offset;
            let saved = self
                .store
                .load_projection(&instruction_position_key(target, sequence)?)
                .map_err(persist)?
                .ok_or_else(invalid)?;
            let record: SupervisorInstructionRecord =
                serde_json::from_value(saved.value).map_err(persist)?;
            if saved.revision != 1
                || record.target != *target
                || record.sequence != sequence
                || self.instruction(record.instruction_id)?.as_ref() != Some(&record)
            {
                return Err(invalid());
            }
            entries.push(record);
        }
        Ok(SupervisorInstructionPage {
            target: target.clone(),
            proposed_through: through,
            entries,
            next_after: (end < through).then_some(end),
            execution_available: false,
        })
    }
    fn instruction_head(&self, target: &InboxRecipient) -> Result<Option<InstructionHead>> {
        let Some(saved) = self
            .store
            .load_projection(&instruction_head_key(target)?)
            .map_err(persist)?
        else {
            return Ok(None);
        };
        let head: InstructionHead = serde_json::from_value(saved.value).map_err(persist)?;
        let instruction = self.instruction(head.instruction_id)?.ok_or_else(invalid)?;
        if head.revision != saved.revision
            || head.target != *target
            || instruction.target != *target
            || instruction.sequence != head.revision
        {
            return Err(invalid());
        }
        Ok(Some(head))
    }
    pub(crate) fn decision_guard(&self, recipient: &InboxRecipient) -> Result<ProjectionGuard> {
        Ok(ProjectionGuard {
            key: head_key(recipient)?,
            expected_revision: self.progress(recipient)?.revision,
        })
    }
    pub(crate) fn decided_entry(
        &self,
        recipient: &InboxRecipient,
        sequence: u64,
    ) -> Result<Option<Uuid>> {
        let Some(saved) = self
            .store
            .load_projection(&fact_key(recipient, sequence)?)
            .map_err(persist)?
        else {
            return Ok(None);
        };
        let link: DecisionLink = serde_json::from_value(saved.value).map_err(persist)?;
        let decision = self.decision(link.decision_id)?.ok_or_else(invalid)?;
        if saved.revision != 1
            || decision.supervisor != *recipient
            || !decision.evidence.iter().any(|e| e.sequence == sequence)
        {
            return Err(invalid());
        }
        Ok(Some(link.decision_id))
    }

    fn source(&self, source: &SupervisorDecisionSource) -> Result<SourceProof> {
        let snapshot = TeamContextService::new(self.store)
            .supervisor_snapshot(source.run_id, source.action_id)?
            .ok_or_else(invalid)?;
        if snapshot.run_generation != source.run_generation
            || snapshot.recipient.is_none()
            || !matches!(snapshot.phase, SupervisorRunPhase::Review { .. })
        {
            return Err(invalid());
        }
        let delivery = ContextDeliveryService::new(self.store);
        let record = delivery.authenticated_supervisor_command(
            source.run_id,
            source.action_id,
            &source.context_receipt_command_id,
        )?;
        if record.binding.core_instance != snapshot.core_instance
            || record.binding.core_generation != snapshot.core_generation
            || record.binding.run_generation != source.run_generation
            || value(&record.package)? != value(&snapshot.package)?
            || !record
                .evidence
                .iter()
                .any(|e| matches!(e.kind, DeliveryEvidenceKind::Included { .. }))
            || !record
                .evidence
                .iter()
                .any(|e| matches!(e.kind, DeliveryEvidenceKind::ProviderAccepted { .. }))
        {
            return Err(denied(
                "A successful review needs authenticated Included and ProviderAccepted evidence",
            ));
        }
        let dispatch = record.dispatch_id.ok_or_else(invalid)?;
        let context_proof = receipt(
            self.store,
            &crate::context_delivery::supervisor_key(source.run_id, source.action_id),
            &source.context_receipt_command_id,
        )?;
        let admitted = receipt(self.store, admission::KEY, &source.admission_command_id)?;
        let admission: AdmissionSnapshot =
            serde_json::from_value(admitted.projection.clone()).map_err(persist)?;
        let attempt = admission
            .attempts
            .get(&dispatch)
            .cloned()
            .ok_or_else(invalid)?;
        if admitted.result.revision != admission.revision
            || attempt.state != AdmissionState::Reserved
            || attempt.subject
                != (AdmissionSubject::Supervisor {
                    run_id: source.run_id,
                    action_id: source.action_id,
                    generation: source.run_generation,
                })
            || attempt.core_instance != snapshot.core_instance
            || attempt.core_generation != snapshot.core_generation
            || attempt.project_id != snapshot.project_id
            || attempt.conversation_id != snapshot.conversation_id
            || attempt.connection != record.binding.execution.connection
            || attempt.policy_revision != record.binding.execution.policy_revision
            || attempt.runner_instance != record.binding.execution.runner_instance
            || attempt.context_hash != snapshot.package.manifest.content_hash
            || attempt.input_hash != hash(snapshot.package.provider_input.as_bytes())
            || attempt.worker_slot.is_some()
            || attempt.managed_workspace.is_some()
            || admitted.events.len() != 2
            || admitted.events[0].project_id != "application:execution"
            || admitted.events[0].kind != "executionAuthorityChanged"
            || admitted.events[0].payload
                != serde_json::json!({"coreGeneration":snapshot.core_generation,"operation":execution::ExecutionOperation::MarkSupervisorDispatched { run_id:source.run_id, generation:source.run_generation, action_id:source.action_id, dispatch_id:dispatch }})
            || admitted.events[1].kind != "inferenceAdmitted"
            || admitted.events[1].project_id != snapshot.project_id.to_string()
            || admitted.events[1].payload
                != serde_json::json!({"dispatchId":dispatch,"subject":attempt.subject,"contextHash":attempt.context_hash})
        {
            return Err(invalid());
        }
        let claimed = receipt(
            self.store,
            admission::KEY,
            &format!("admission-claim-{dispatch}"),
        )?;
        let claim: AdmissionSnapshot =
            serde_json::from_value(claimed.projection.clone()).map_err(persist)?;
        let claimed_attempt = claim.attempts.get(&dispatch).ok_or_else(invalid)?;
        if claim.revision != claimed.result.revision
            || claimed_attempt.state != AdmissionState::Claimed
            || immutable_attempt(claimed_attempt)? != immutable_attempt(&attempt)?
            || claimed.events.len() != 1
            || claimed.events[0].kind != "transportSubmissionClaimed"
            || claimed.events[0].project_id != snapshot.project_id.to_string()
            || claimed.events[0].payload
                != serde_json::json!({"dispatchId":dispatch,"coreGeneration":snapshot.core_generation})
            || admitted.events[1].sequence >= claimed.events[0].sequence
            || context_proof.events.len() != 1
            || claimed.events[0].sequence >= context_proof.events[0].sequence
        {
            return Err(invalid());
        }
        let result = receipt(self.store, execution::KEY, &source.result_command_id)?;
        let executed: ExecutionSnapshot =
            serde_json::from_value(result.projection["snapshot"].clone()).map_err(persist)?;
        let run = executed
            .supervisor_runs
            .get(&source.run_id)
            .ok_or_else(invalid)?;
        let action = run.actions.get(&source.action_id).ok_or_else(invalid)?;
        let expected = serde_json::json!({"coreGeneration":snapshot.core_generation,"operation":{"type":"recordSupervisorResult","proof":{"target":{"runId":source.run_id,"generation":source.run_generation,"runnerInstance":attempt.runner_instance,"actionId":source.action_id,"dispatchId":dispatch},"outcome":"succeeded","evidenceId":action.result_evidence,"observingCoreGeneration":snapshot.core_generation}}});
        if executed.revision != result.result.revision
            || executed.core_instance != Some(snapshot.core_instance)
            || executed.core_generation != snapshot.core_generation
            || run.bindings != record.binding.execution
            || run.generation != source.run_generation
            || action.kind != ActionKind::ModelAttempt
            || action.state != ExecutionActionState::Succeeded
            || action.dispatch_id != Some(dispatch)
            || action.result_evidence.is_none_or(|id| id.is_nil())
            || result.events.len() != 1
            || result.events[0].project_id != "application:execution"
            || result.events[0].kind != "executionAuthorityChanged"
            || result.events[0].payload != expected
            || context_proof.events[0].sequence >= result.events[0].sequence
        {
            return Err(denied(
                "The exact supervisor action has no authenticated successful result",
            ));
        }
        let current = delivery
            .authenticated_supervisor_record(source.run_id, source.action_id)?
            .ok_or_else(invalid)?
            .1;
        let source_digest = digest(&(
            &snapshot,
            &record,
            (&admitted.projection, &admitted.result, &admitted.events),
            (&claimed.projection, &claimed.result, &claimed.events),
            (&result.projection, &result.result, &result.events),
        ))?;
        Ok(SourceProof {
            snapshot,
            attempt,
            digest: source_digest,
            context_revision: current.revision,
            result_evidence: action.result_evidence.ok_or_else(invalid)?,
        })
    }
}
impl SourceProof {
    fn snapshot_run_bindings(
        &self,
        store: &Store,
        source: &SupervisorDecisionSource,
    ) -> Result<crate::execution::SupervisorRunBindings> {
        Ok(ContextDeliveryService::new(store)
            .authenticated_supervisor_command(
                source.run_id,
                source.action_id,
                &source.context_receipt_command_id,
            )?
            .binding
            .execution)
    }
}
fn normalized(
    command: &RecordSupervisorDecisionCommand,
) -> Result<RecordSupervisorDecisionCommand> {
    let mut result = command.clone();
    for id in [
        &result.command_id,
        &result.source.context_receipt_command_id,
        &result.source.admission_command_id,
        &result.source.result_command_id,
    ] {
        if id.is_empty() || id.len() > 256 || id.contains('\0') || redact_text(id) != *id {
            return Err(invalid());
        }
    }
    if result.decision_id.is_nil()
        || result.source.run_id.is_nil()
        || result.source.action_id.is_nil()
        || result.source.run_generation == 0
        || result.evidence_sequences.is_empty()
        || result.evidence_sequences.len() > MAX_EVIDENCE
        || result.evidence_sequences.contains(&0)
        || result.evidence_sequences.windows(2).any(|p| p[0] >= p[1])
        || result.instructions.len() > MAX_INSTRUCTIONS
        || (result.kind == SupervisorDecisionKind::NoChange) != result.instructions.is_empty()
    {
        return Err(invalid());
    }
    result.note = bounded_text(&result.note, 2048)?;
    let mut ids = BTreeSet::new();
    let mut targets = BTreeSet::new();
    for instruction in &mut result.instructions {
        if instruction.instruction_id.is_nil()
            || !ids.insert(instruction.instruction_id)
            || !targets.insert(instruction.target.agent_id)
            || instruction.approved_scope.is_empty()
            || instruction.approved_scope.len() > 16
            || instruction
                .approved_scope
                .iter()
                .collect::<BTreeSet<_>>()
                .len()
                != instruction.approved_scope.len()
        {
            return Err(invalid());
        }
        instruction.guidance = bounded_text(&instruction.guidance, 8192)?;
        if instruction
            .approved_scope
            .iter()
            .any(|s| s.is_empty() || s.len() > 4096 || redact_text(s) != *s)
        {
            return Err(invalid());
        }
    }
    Ok(result)
}
fn bounded_text(text: &str, bound: usize) -> Result<String> {
    if text.trim().is_empty() || text.len() > bound || text.contains('\0') {
        return Err(invalid());
    }
    let text = redact_text(text);
    if text.len() > bound {
        return Err(invalid());
    }
    Ok(text)
}
fn receipt(store: &Store, key: &str, command: &str) -> Result<CommandEvidence> {
    store
        .load_command_evidence(key, command)
        .map_err(persist)?
        .ok_or_else(invalid)
}
fn current_core(store: &Store, session: &CoreSession) -> Result<ExecutionSnapshot> {
    let current = ExecutionAuthority::new(store).snapshot()?;
    if current.core_instance != Some(session.instance())
        || current.core_generation != session.generation()
    {
        return Err(denied("Supervisor decision core is fenced"));
    }
    Ok(current)
}
fn immutable_attempt(attempt: &AdmittedAttempt) -> Result<serde_json::Value> {
    let mut original = attempt.clone();
    original.state = AdmissionState::Reserved;
    value(&original)
}
fn value(value: &impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(persist)
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(hash(&serde_json::to_vec(value).map_err(persist)?))
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn persist(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}
fn invalid() -> Error {
    denied("Supervisor decision provenance or bounded contract is invalid")
}
fn denied(message: &str) -> Error {
    Error::Permission(message.into())
}
fn decision_key(id: Uuid) -> String {
    format!("supervisor.decision.v1:{id}")
}
fn instruction_key(id: Uuid) -> String {
    format!("supervisor.instruction.v1:{id}")
}
fn source_key(source: &SupervisorDecisionSource) -> String {
    format!(
        "supervisor.decision.source.v1:{}:{}",
        source.run_id, source.action_id
    )
}
fn head_key(r: &InboxRecipient) -> Result<String> {
    Ok(format!("supervisor.decision.head.v1:{}", digest(r)?))
}
fn fact_key(r: &InboxRecipient, sequence: u64) -> Result<String> {
    Ok(format!(
        "supervisor.decision.fact.v1:{}:{sequence}",
        digest(r)?
    ))
}
fn instruction_head_key(r: &InboxRecipient) -> Result<String> {
    Ok(format!("supervisor.instruction.head.v1:{}", digest(r)?))
}
fn instruction_position_key(r: &InboxRecipient, sequence: u64) -> Result<String> {
    Ok(format!(
        "supervisor.instruction.position.v1:{}:{sequence}",
        digest(r)?
    ))
}

#[cfg(test)]
#[path = "supervisor_instructions_tests.rs"]
pub(crate) mod tests;
