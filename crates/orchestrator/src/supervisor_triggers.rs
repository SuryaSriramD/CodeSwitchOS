//! Evidence-only trigger coalescing and atomic association with ordinary admission.
//! No scheduler launches inference, grants a billing acknowledgment, or restores a permit.
use crate::{
    admission::{
        self, AdmissionSnapshot, AdmissionState, AdmissionSubject, AdmitRequest, AdmittedAttempt,
    },
    execution::{
        self, ActionKind, CoreSession, ExecutionActionState, ExecutionAuthority, ExecutionSnapshot,
        SupervisorRunPhase, SupervisorRunState,
    },
    plans,
    supervisor_instructions::SupervisorInstructionService,
    team_context::TeamContextService,
    team_inbox::{
        InboxAuthor, InboxRecipient, InboxRole, InboxSourceReference, RecipientInboxEntry,
        TeamInboxService,
    },
    Error, Result,
};
use codeswitch_providers::{EventBody, NormalizedEvent};
use codeswitch_storage::{
    redact_text, CommandEvidence, CommitInventory, NewEvent, ProjectionGuard, ProjectionUpdate,
    Store,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const MAX_SCAN: u64 = 64;
const MAX_EVIDENCE: usize = 16;
const LEGACY_COVERAGE: &str = "Authenticated native runtime/permission/approval/failure observations and reported turn/process completion only. Question, dependency and approved-check result producers are unavailable. Text, tool names and completion claims are not classified as validated work.";
const COVERAGE: &str = "Authenticated native runtime/permission/approval/failure observations, reported turn/process completion, and exact required-dependency selection, supersession, reaffirmation, withdrawal and invalidation commands. Question and approved-check result producers are unavailable. Dependency commands do not prove consumption, refresh, validation or quiescence; text and completion claims are not validated work.";

const CHECK_COVERAGE: &str = "Authenticated native runtime/permission/approval/failure observations, reported turn/process completion, exact required-dependency changes, and exact approved integration-check command outcomes. Check outcomes are observed and candidates remain unvalidated; they do not prove the complete required set, descendant quiescence, reconciliation or Apply consent. Typed worker questions and worker artifact-check results remain unavailable.";

const INPUT_COVERAGE: &str = "Authenticated native observations, exact required-dependency changes, approved integration-check command outcomes, and typed worker input requests. An input request is untrusted evidence, never permission for a supervisor to answer as the User. No answer or resume is provided; check completeness, validation, quiescence, reconciliation and Apply consent remain unproved. Worker artifact-check results remain unavailable.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SupervisorTriggerReason {
    RuntimeBlockerObserved,
    WorkerInputRequestedObserved,
    ApprovalBlockedObserved,
    TurnCompletionReported,
    ProcessEndedObserved,
    RequiredInputSelectedObserved,
    SelectedProducerSupersededObserved,
    DependencySelectionReaffirmedObserved,
    RequiredInputWithdrawnObserved,
    RequiredInputInvalidatedObserved,
    CheckCommandExitZeroObserved,
    CheckCommandFailedObserved,
    CheckCommandInterruptedObserved,
    CheckCommandUnknownObserved,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SupervisorTriggerEvidence {
    pub sequence: u64,
    pub update_id: String,
    pub source: InboxSourceReference,
    pub reason: SupervisorTriggerReason,
}

/// Trusted core selection; no renderer-provided source, classification or launch payload.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoalesceSupervisorTriggers {
    pub command_id: String,
    pub expected_revision: u64,
    pub expected_team_revision: u64,
    pub recipient: InboxRecipient,
    pub max_scan: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SupervisorTriggerRecord {
    pub trigger_id: String,
    pub ordinal: u64,
    pub recipient: InboxRecipient,
    pub team_revision: u64,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub command_id: String,
    pub evidence: Vec<SupervisorTriggerEvidence>,
    pub recorded_at: String,
    pub coverage: String,
    pub execution_available: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SupervisorTriggerScanProgress {
    pub revision: u64,
    pub scanned_through: u64,
    pub observed_queue_bound: u64,
    pub trigger_count: u64,
    pub has_more: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorTriggerCoalescingReceipt {
    pub progress: SupervisorTriggerScanProgress,
    pub created: Option<SupervisorTriggerRecord>,
    pub duplicate: bool,
    pub coverage: String,
    pub execution_available: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ScanHead {
    command_id: String,
    request_digest: String,
    recipient: InboxRecipient,
    core_instance: Uuid,
    core_generation: u64,
    progress: SupervisorTriggerScanProgress,
    created: Option<String>,
    // Absence preserves the exact historical native-only head/event bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dependency_backfill: Option<DependencyBackfill>,
    // Omission keeps native-only and dependency-only historical bytes exact.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    check_coverage: Option<CheckCoverage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    input_coverage: Option<InputCoverage>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum InputCoverage {
    RequestObservationV1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum CheckCoverage {
    CommandObservationV1,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DependencyBackfill {
    through: u64,
    upper: u64,
    next: ScanLane,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum ScanLane {
    Backfill,
    Fresh,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TriggerLink {
    trigger_id: String,
}

/// Durable association only. Loading it cannot construct a selection or permit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SupervisorTriggerAdmission {
    pub trigger_id: String,
    pub recipient: InboxRecipient,
    pub attempt: u64,
    pub decision_revision: u64,
    pub selected_sequences: Vec<u64>,
    pub package_hash: String,
}

/// Ephemeral, store-borrowed trusted selection. Not an admission or transport permit.
pub struct SupervisorTriggerSelection<'a> {
    store: &'a Store,
    core_instance: Uuid,
    core_generation: u64,
    subject: AdmissionSubject,
    binding: SupervisorTriggerAdmission,
}
impl SupervisorTriggerSelection<'_> {
    pub(crate) fn binding(&self) -> &SupervisorTriggerAdmission {
        &self.binding
    }
    pub(crate) fn check_owner(&self, store: &Store, session: &CoreSession) -> Result<()> {
        if !std::ptr::eq(self.store, store)
            || self.core_instance != session.instance()
            || self.core_generation != session.generation()
        {
            return Err(denied("Trigger selection belongs to another store or core"));
        }
        core(store, session)?;
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SupervisorTriggerAttempt {
    pub binding: SupervisorTriggerAdmission,
    pub admission_command_id: String,
    pub admission_revision: u64,
    pub admitted: AdmittedAttempt,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AttemptHead {
    attempt: u64,
    dispatch_id: Uuid,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorTriggerView {
    pub trigger: SupervisorTriggerRecord,
    pub unresolved_sequences: Vec<u64>,
    pub latest_attempt: Option<SupervisorTriggerAttempt>,
    pub execution_available: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorTriggerPage {
    pub recipient: InboxRecipient,
    pub registered_through: u64,
    pub entries: Vec<SupervisorTriggerView>,
    pub next_after: Option<u64>,
    pub coverage: String,
    pub execution_available: bool,
}

pub struct SupervisorTriggerService<'a> {
    store: &'a Store,
}
impl<'a> SupervisorTriggerService<'a> {
    pub fn new(store: &'a Store) -> Self {
        Self { store }
    }

    pub fn coalesce(
        &self,
        session: &CoreSession,
        request: &CoalesceSupervisorTriggers,
    ) -> Result<SupervisorTriggerCoalescingReceipt> {
        valid_command(&request.command_id)?;
        if request.max_scan == 0 || request.max_scan > MAX_SCAN {
            return Err(invalid());
        }
        let execution = core(self.store, session)?;
        let team_guard = self.current_recipient(session, &request.recipient)?;
        if team_guard.expected_revision != request.expected_team_revision {
            return Err(denied("Trigger team revision changed"));
        }
        let request_digest = digest(&(session.instance(), session.generation(), request))?;
        let key = scan_key(&request.recipient)?;
        if let Some(saved) = self.original_scan(&request.recipient, &request.command_id)? {
            if saved.request_digest != request_digest {
                return Err(denied(
                    "Trigger scan command was reused with different input or core",
                ));
            }
            core(self.store, session)?;
            return self.scan_receipt(saved, true);
        }
        let previous = self.scan_head(&request.recipient)?;
        let old = previous
            .as_ref()
            .map_or_else(SupervisorTriggerScanProgress::default, |head| {
                head.progress.clone()
            });
        let mut backfill = Some(
            previous
                .and_then(|head| head.dependency_backfill)
                .unwrap_or(DependencyBackfill {
                    through: 0,
                    upper: old.scanned_through,
                    next: ScanLane::Backfill,
                }),
        );
        #[cfg(test)]
        if tests::legacy_classifier() {
            backfill = None;
        }
        let check_coverage = Some(CheckCoverage::CommandObservationV1);
        #[cfg(test)]
        let check_coverage = if tests::legacy_classifier() || tests::dependency_only_classifier() {
            None
        } else {
            check_coverage
        };
        let input_coverage = Some(InputCoverage::RequestObservationV1);
        #[cfg(test)]
        let input_coverage = if tests::legacy_classifier()
            || tests::dependency_only_classifier()
            || tests::input_unavailable_classifier()
        {
            None
        } else {
            input_coverage
        };
        if old.revision != request.expected_revision {
            return Err(Error::StaleRevision {
                expected: request.expected_revision,
                actual: old.revision,
            });
        }
        let inbox = TeamInboxService::new(self.store);
        let bound = inbox.context_queued(&request.recipient)?;
        if old.scanned_through > bound {
            return Err(invalid());
        }
        if old.scanned_through == bound && backfill.as_ref().is_none_or(|b| b.through == b.upper) {
            core(self.store, session)?;
            return Ok(SupervisorTriggerCoalescingReceipt {
                progress: old,
                created: None,
                duplicate: false,
                coverage: coverage(backfill.as_ref(), check_coverage, input_coverage).into(),
                execution_available: false,
            });
        }
        let decisions = SupervisorInstructionService::new(self.store);
        let decision_guard = decisions.decision_guard(&request.recipient)?;
        let mut after = old.scanned_through;
        let mut evidence = Vec::new();
        let mut scanned = 0;
        while scanned < request.max_scan {
            let old_pending = backfill.as_ref().is_some_and(|b| b.through < b.upper);
            let fresh_pending = after < bound;
            let lane = match (old_pending, fresh_pending) {
                (false, false) => break,
                (true, false) => ScanLane::Backfill,
                (false, true) => ScanLane::Fresh,
                (true, true) => backfill.as_ref().expect("old prefix").next,
            };
            let sequence = match lane {
                ScanLane::Backfill => {
                    let b = backfill.as_mut().expect("old prefix");
                    b.through += 1;
                    b.through
                }
                ScanLane::Fresh => {
                    after += 1;
                    after
                }
            };
            if let Some(b) = &mut backfill {
                b.next = match lane {
                    ScanLane::Backfill => ScanLane::Fresh,
                    ScanLane::Fresh => ScanLane::Backfill,
                };
            }
            scanned += 1;
            let entry = inbox.context_entry(&request.recipient, sequence)?;
            // The old prefix is inspected only for the newly supported source.
            // Native membership/decisions retain their original meaning.
            if lane == ScanLane::Backfill
                && entry.update.source_detail_scope
                    != crate::team_inbox::InboxSourceDetailScope::RequiredDependency
            {
                continue;
            }
            if decisions
                .decided_entry(&request.recipient, sequence)?
                .is_some()
                || self.membership(&request.recipient, sequence)?.is_some()
            {
                continue;
            }
            if let Some(reason) = classify(self.store, &entry)? {
                evidence.push(SupervisorTriggerEvidence {
                    sequence,
                    update_id: entry.update.update_id,
                    source: entry.update.source,
                    reason,
                });
            }
            if evidence.len() == MAX_EVIDENCE {
                break;
            }
        }
        // Fair lane alternation may visit a new position before an old one.
        // Preserve the original sorted evidence identity and membership order.
        evidence.sort_by_key(|e| e.sequence);
        let created = if evidence.is_empty() {
            None
        } else {
            Some(SupervisorTriggerRecord {
                trigger_id: digest(&(&request.recipient, &evidence))?,
                ordinal: old.trigger_count.checked_add(1).ok_or_else(invalid)?,
                recipient: request.recipient.clone(),
                team_revision: request.expected_team_revision,
                core_instance: session.instance(),
                core_generation: session.generation(),
                command_id: request.command_id.clone(),
                evidence,
                recorded_at: chrono::Utc::now().to_rfc3339(),
                coverage: coverage(backfill.as_ref(), check_coverage, input_coverage).into(),
                execution_available: false,
            })
        };
        let head = ScanHead {
            command_id: request.command_id.clone(),
            request_digest,
            recipient: request.recipient.clone(),
            core_instance: session.instance(),
            core_generation: session.generation(),
            progress: SupervisorTriggerScanProgress {
                revision: old.revision.checked_add(1).ok_or_else(invalid)?,
                scanned_through: after,
                observed_queue_bound: bound,
                trigger_count: old.trigger_count + u64::from(created.is_some()),
                has_more: after < bound || backfill.as_ref().is_some_and(|b| b.through < b.upper),
            },
            created: created.as_ref().map(|r| r.trigger_id.clone()),
            dependency_backfill: backfill,
            check_coverage,
            input_coverage,
        };
        let mut updates = Vec::new();
        let mut events = vec![NewEvent::new(
            request.recipient.project_id.to_string(),
            "supervisorTriggerScanAdvanced",
            value(&head)?,
        )];
        if let Some(trigger) = &created {
            updates.push(ProjectionUpdate {
                key: trigger_key(&trigger.trigger_id),
                expected_revision: 0,
                value: value(trigger)?,
            });
            updates.push(ProjectionUpdate {
                key: position_key(&request.recipient, trigger.ordinal)?,
                expected_revision: 0,
                value: value(&TriggerLink {
                    trigger_id: trigger.trigger_id.clone(),
                })?,
            });
            for item in &trigger.evidence {
                updates.push(ProjectionUpdate {
                    key: membership_key(&request.recipient, item.sequence)?,
                    expected_revision: 0,
                    value: value(&TriggerLink {
                        trigger_id: trigger.trigger_id.clone(),
                    })?,
                });
            }
            events.push(NewEvent::new(
                request.recipient.project_id.to_string(),
                "supervisorTriggerCoalesced",
                value(trigger)?,
            ));
        }
        let mut inventory =
            CommitInventory::project(&request.recipient.project_id.to_string(), events.len());
        inventory.companions = updates
            .iter()
            .map(|update| (update.key.clone(), inventory.primary.clone()))
            .collect();
        #[cfg(test)]
        let result = self.store.commit_with_inventory_and_observer(
            &key,
            old.revision,
            &request.command_id,
            &value(&head)?,
            &events,
            &updates,
            &[
                team_guard,
                decision_guard,
                ProjectionGuard {
                    key: execution::KEY.into(),
                    expected_revision: execution.revision,
                },
            ],
            &inventory,
            tests::scan_commit_boundary,
        );
        #[cfg(not(test))]
        let result = self.store.commit_with_inventory(
            &key,
            old.revision,
            &request.command_id,
            &value(&head)?,
            &events,
            &updates,
            &[
                team_guard,
                decision_guard,
                ProjectionGuard {
                    key: execution::KEY.into(),
                    expected_revision: execution.revision,
                },
            ],
            &inventory,
        );
        core(self.store, session)?;
        if let Some(saved) = self.original_scan(&request.recipient, &request.command_id)? {
            if saved.request_digest != head.request_digest {
                return Err(invalid());
            }
            core(self.store, session)?;
            return self.scan_receipt(saved, result.as_ref().map_or(true, |r| r.duplicate));
        }
        result.map_err(persist)?;
        Err(invalid())
    }

    pub fn progress(&self, recipient: &InboxRecipient) -> Result<SupervisorTriggerScanProgress> {
        Ok(self
            .scan_head(recipient)?
            .map_or_else(SupervisorTriggerScanProgress::default, |head| head.progress))
    }
    pub fn trigger(&self, id: &str) -> Result<Option<SupervisorTriggerRecord>> {
        valid_id(id)?;
        let Some(saved) = self
            .store
            .load_projection(&trigger_key(id))
            .map_err(persist)?
        else {
            return Ok(None);
        };
        let record: SupervisorTriggerRecord =
            serde_json::from_value(saved.value.clone()).map_err(persist)?;
        let original = self
            .original_scan(&record.recipient, &record.command_id)?
            .ok_or_else(invalid)?;
        let proof = command(
            self.store,
            &scan_key(&record.recipient)?,
            &record.command_id,
        )?;
        if saved.revision != 1
            || record.trigger_id != id
            || original.created.as_deref() != Some(id)
            || original.progress.trigger_count != record.ordinal
            || record.core_instance != original.core_instance
            || record.core_generation != original.core_generation
            || record.evidence.is_empty()
            || record.evidence.len() > MAX_EVIDENCE
            || record
                .evidence
                .windows(2)
                .any(|p| p[0].sequence >= p[1].sequence)
            || digest(&(&record.recipient, &record.evidence))? != id
            || record.execution_available
            || record.coverage
                != coverage(
                    original.dependency_backfill.as_ref(),
                    original.check_coverage,
                    original.input_coverage,
                )
            || (original.input_coverage.is_none()
                && record
                    .evidence
                    .iter()
                    .any(|e| e.reason == SupervisorTriggerReason::WorkerInputRequestedObserved))
            || (original.dependency_backfill.is_none()
                && record.evidence.iter().any(|e| dependency_reason(&e.reason)))
            || (original.check_coverage.is_none()
                && record.evidence.iter().any(|e| check_reason(&e.reason)))
            || proof.events.len() != 2
            || proof.events[1].kind != "supervisorTriggerCoalesced"
            || proof.events[1].project_id != record.recipient.project_id.to_string()
            || proof.events[1].payload != saved.value
        {
            return Err(invalid());
        }
        for item in &record.evidence {
            let entry = TeamInboxService::new(self.store)
                .context_entry(&record.recipient, item.sequence)?;
            if entry.update.update_id != item.update_id
                || entry.update.source != item.source
                || classify(self.store, &entry)?.as_ref() != Some(&item.reason)
            {
                return Err(invalid());
            }
        }
        Ok(Some(record))
    }
    pub fn view(&self, id: &str) -> Result<Option<SupervisorTriggerView>> {
        let Some(trigger) = self.trigger(id)? else {
            return Ok(None);
        };
        let unresolved_sequences = self.unresolved(&trigger)?;
        let latest_attempt = self.latest_attempt(id)?;
        Ok(Some(SupervisorTriggerView {
            trigger,
            unresolved_sequences,
            latest_attempt,
            execution_available: false,
        }))
    }
    pub fn list(
        &self,
        recipient: &InboxRecipient,
        after: u64,
        limit: usize,
    ) -> Result<SupervisorTriggerPage> {
        if recipient.role != InboxRole::Supervisor || limit == 0 || limit > 16 {
            return Err(invalid());
        }
        let count = self.progress(recipient)?.trigger_count;
        if after > count {
            return Err(invalid());
        }
        let end = after.saturating_add(limit as u64).min(count);
        let mut entries = Vec::new();
        for offset in 1..=end.saturating_sub(after) {
            let position = after + offset;
            let saved = self
                .store
                .load_projection(&position_key(recipient, position)?)
                .map_err(persist)?
                .ok_or_else(invalid)?;
            let link: TriggerLink = serde_json::from_value(saved.value).map_err(persist)?;
            let view = self.view(&link.trigger_id)?.ok_or_else(invalid)?;
            if saved.revision != 1
                || view.trigger.recipient != *recipient
                || view.trigger.ordinal != position
            {
                return Err(invalid());
            }
            entries.push(view);
        }
        Ok(SupervisorTriggerPage {
            recipient: recipient.clone(),
            registered_through: count,
            entries,
            next_after: (end < count).then_some(end),
            coverage: INPUT_COVERAGE.into(),
            execution_available: false,
        })
    }

    /// Select an exact nonempty subset already sealed in a separately prepared review.
    /// Omitted/unselected trigger members remain unresolved and require a later fresh attempt.
    pub fn select_review(
        &self,
        session: &CoreSession,
        id: &str,
        run_id: Uuid,
        action_id: Uuid,
    ) -> Result<SupervisorTriggerSelection<'a>> {
        let execution = core(self.store, session)?;
        let trigger = self.trigger(id)?.ok_or_else(invalid)?;
        self.current_recipient(session, &trigger.recipient)?;
        let snapshot = TeamContextService::new(self.store)
            .supervisor_snapshot(run_id, action_id)?
            .ok_or_else(invalid)?;
        let selected = snapshot
            .pending_decision_selection
            .as_ref()
            .ok_or_else(|| {
                denied("Triggered review requires explicit pending-evidence selection")
            })?;
        let decision_guard =
            SupervisorInstructionService::new(self.store).decision_guard(&trigger.recipient)?;
        let unresolved = self.unresolved(&trigger)?;
        if selected.recipient != trigger.recipient
            || selected.sequences.is_empty()
            || selected.sequences.iter().any(|s| {
                !unresolved.contains(s) || !snapshot.entries.iter().any(|e| e.sequence == *s)
            })
            || snapshot.recipient.as_ref() != Some(&trigger.recipient)
            || snapshot.core_instance != session.instance()
            || snapshot.core_generation != session.generation()
        {
            return Err(denied(
                "Trigger selection must be the exact included subset of unresolved evidence",
            ));
        }
        let run = execution.supervisor_runs.get(&run_id).ok_or_else(invalid)?;
        let action = run.actions.get(&action_id).ok_or_else(invalid)?;
        if run.state != SupervisorRunState::Active
            || run.admitted_core_generation != session.generation()
            || run.generation != snapshot.run_generation
            || !matches!(run.bindings.phase, SupervisorRunPhase::Review { .. })
            || action.kind != ActionKind::ModelAttempt
            || action.state != ExecutionActionState::Prepared
            || action.dispatch_id.is_some()
        {
            return Err(denied("A fresh prepared supervisor review is required"));
        }
        let admission = crate::admission::AdmissionService::new(self.store).snapshot()?;
        let previous = self.latest_attempt(id)?;
        self.validate_previous(&trigger, previous.as_ref(), &admission, &execution)?;
        let decision_revision = decision_guard.expected_revision;
        let selection = SupervisorTriggerSelection {
            store: self.store,
            core_instance: session.instance(),
            core_generation: session.generation(),
            subject: AdmissionSubject::Supervisor {
                run_id,
                action_id,
                generation: run.generation,
            },
            binding: SupervisorTriggerAdmission {
                trigger_id: id.into(),
                recipient: trigger.recipient,
                attempt: previous
                    .as_ref()
                    .map_or(0, |p| p.binding.attempt)
                    .checked_add(1)
                    .ok_or_else(invalid)?,
                decision_revision,
                selected_sequences: selected.sequences.clone(),
                package_hash: snapshot.package.manifest.content_hash,
            },
        };
        if SupervisorInstructionService::new(self.store)
            .progress(&selection.binding.recipient)?
            .revision
            != decision_revision
        {
            return Err(denied("Trigger decisions changed during review selection"));
        }
        core(self.store, session)?;
        Ok(selection)
    }

    /// Called only inside normal admission validation; returns companion writes for
    /// that same transaction. It never commits, claims transport or creates a permit.
    pub(crate) fn admission_companions(
        &self,
        session: &CoreSession,
        request: &AdmitRequest,
        record: &AdmittedAttempt,
        admission: &AdmissionSnapshot,
        selection: &SupervisorTriggerSelection<'_>,
    ) -> Result<(Vec<ProjectionUpdate>, Vec<ProjectionGuard>)> {
        selection.check_owner(self.store, session)?;
        if selection.subject != request.subject
            || record.supervisor_trigger.as_ref() != Some(&selection.binding)
            || record.context_hash != selection.binding.package_hash
            || record.worker_slot.is_some()
            || record.managed_workspace.is_some()
        {
            return Err(invalid());
        }
        let trigger = self
            .trigger(&selection.binding.trigger_id)?
            .ok_or_else(invalid)?;
        let team_guard = self.current_recipient(session, &trigger.recipient)?;
        let execution = core(self.store, session)?;
        let previous = self.latest_attempt(&trigger.trigger_id)?;
        self.validate_previous(&trigger, previous.as_ref(), admission, &execution)?;
        if previous
            .as_ref()
            .map_or(0, |p| p.binding.attempt)
            .checked_add(1)
            != Some(selection.binding.attempt)
        {
            return Err(denied("Another attempt already reserved this trigger"));
        }
        let fresh = self.select_review(
            session,
            &trigger.trigger_id,
            request.subject.run_id(),
            request.subject.action_id(),
        )?;
        if fresh.binding != selection.binding || fresh.subject != selection.subject {
            return Err(denied(
                "Trigger evidence, decision revision or package changed",
            ));
        }
        let decision_guard =
            SupervisorInstructionService::new(self.store).decision_guard(&trigger.recipient)?;
        if decision_guard.expected_revision != selection.binding.decision_revision {
            return Err(denied("Trigger decisions changed before admission commit"));
        }
        let attempt = SupervisorTriggerAttempt {
            binding: selection.binding.clone(),
            admission_command_id: request.command_id.clone(),
            admission_revision: request
                .expected_revision
                .checked_add(1)
                .ok_or_else(invalid)?,
            admitted: record.clone(),
        };
        let updates = vec![
            ProjectionUpdate {
                key: attempt_key(&trigger.trigger_id, selection.binding.attempt),
                expected_revision: 0,
                value: value(&attempt)?,
            },
            ProjectionUpdate {
                key: attempt_head_key(&trigger.trigger_id),
                expected_revision: selection.binding.attempt - 1,
                value: value(&AttemptHead {
                    attempt: selection.binding.attempt,
                    dispatch_id: record.dispatch_id,
                })?,
            },
        ];
        Ok((
            updates,
            vec![
                team_guard,
                decision_guard,
                ProjectionGuard {
                    key: trigger_key(&trigger.trigger_id),
                    expected_revision: 1,
                },
                ProjectionGuard {
                    key: execution::KEY.into(),
                    expected_revision: execution.revision,
                },
            ],
        ))
    }

    pub fn attempt(&self, id: &str, number: u64) -> Result<Option<SupervisorTriggerAttempt>> {
        valid_id(id)?;
        if number == 0 {
            return Err(invalid());
        }
        let Some(saved) = self
            .store
            .load_projection(&attempt_key(id, number))
            .map_err(persist)?
        else {
            return Ok(None);
        };
        let attempt: SupervisorTriggerAttempt =
            serde_json::from_value(saved.value).map_err(persist)?;
        let trigger = self.trigger(id)?.ok_or_else(invalid)?;
        let proof = command(self.store, admission::KEY, &attempt.admission_command_id)?;
        let original: AdmissionSnapshot =
            serde_json::from_value(proof.projection).map_err(persist)?;
        if saved.revision != 1
            || attempt.binding.trigger_id != id
            || attempt.binding.attempt != number
            || attempt.binding.recipient != trigger.recipient
            || attempt.binding.selected_sequences.is_empty()
            || attempt.binding.selected_sequences.len() > MAX_EVIDENCE
            || attempt
                .binding
                .selected_sequences
                .windows(2)
                .any(|p| p[0] >= p[1])
            || attempt
                .binding
                .selected_sequences
                .iter()
                .any(|s| !trigger.evidence.iter().any(|e| e.sequence == *s))
            || original.revision != attempt.admission_revision
            || proof.result.revision != original.revision
            || original.last_command_digest != attempt.admitted.request_digest
            || original
                .attempts
                .get(&attempt.admitted.dispatch_id)
                .map(value)
                .transpose()?
                != Some(value(&attempt.admitted)?)
            || attempt.admitted.state != AdmissionState::Reserved
            || attempt.admitted.supervisor_trigger.as_ref() != Some(&attempt.binding)
            || attempt.admitted.context_hash != attempt.binding.package_hash
            || attempt.admitted.project_id != trigger.recipient.project_id
            || attempt.admitted.conversation_id != trigger.recipient.conversation_id
            || !matches!(
                attempt.admitted.subject,
                AdmissionSubject::Supervisor { .. }
            )
            || proof.events.len() != 2
            || proof.events[1].kind != "inferenceAdmitted"
            || proof.events[1].project_id != trigger.recipient.project_id.to_string()
            || proof.events[1].payload
                != serde_json::json!({"dispatchId":attempt.admitted.dispatch_id,"subject":attempt.admitted.subject,"contextHash":attempt.admitted.context_hash})
        {
            return Err(invalid());
        }
        let expected = serde_json::json!({"coreGeneration":attempt.admitted.core_generation,"operation":execution::ExecutionOperation::MarkSupervisorDispatched { run_id:attempt.admitted.subject.run_id(), action_id:attempt.admitted.subject.action_id(), generation:attempt.admitted.subject.generation(), dispatch_id:attempt.admitted.dispatch_id }});
        if proof.events[0].project_id != "application:execution"
            || proof.events[0].kind != "executionAuthorityChanged"
            || proof.events[0].payload != expected
        {
            return Err(invalid());
        }
        let snapshot = TeamContextService::new(self.store)
            .supervisor_snapshot(
                attempt.admitted.subject.run_id(),
                attempt.admitted.subject.action_id(),
            )?
            .ok_or_else(invalid)?;
        if snapshot.package.manifest.content_hash != attempt.binding.package_hash
            || snapshot.core_instance != attempt.admitted.core_instance
            || snapshot.core_generation != attempt.admitted.core_generation
            || snapshot.recipient.as_ref() != Some(&attempt.binding.recipient)
            || snapshot
                .pending_decision_selection
                .as_ref()
                .is_none_or(|s| s.sequences != attempt.binding.selected_sequences)
            || attempt
                .binding
                .selected_sequences
                .iter()
                .any(|s| !snapshot.entries.iter().any(|e| e.sequence == *s))
        {
            return Err(invalid());
        }
        Ok(Some(attempt))
    }
    pub(crate) fn authenticate_admitted(&self, record: &AdmittedAttempt) -> Result<()> {
        if let Some(binding) = &record.supervisor_trigger {
            let attempt = self
                .attempt(&binding.trigger_id, binding.attempt)?
                .ok_or_else(invalid)?;
            let mut reserved = record.clone();
            reserved.state = AdmissionState::Reserved;
            if value(&attempt.admitted)? != value(&reserved)? {
                return Err(invalid());
            }
        }
        Ok(())
    }
    pub(crate) fn validate_before_submit(&self, record: &AdmittedAttempt) -> Result<()> {
        self.authenticate_admitted(record)?;
        if let Some(binding) = &record.supervisor_trigger {
            let decisions = SupervisorInstructionService::new(self.store);
            if decisions.progress(&binding.recipient)?.revision != binding.decision_revision {
                return Err(denied(
                    "Trigger decision revision changed before transport claim",
                ));
            }
            for sequence in &binding.selected_sequences {
                if decisions
                    .decided_entry(&binding.recipient, *sequence)?
                    .is_some()
                {
                    return Err(denied(
                        "Selected trigger evidence was decided before transport claim",
                    ));
                }
            }
        }
        Ok(())
    }
    fn latest_attempt(&self, id: &str) -> Result<Option<SupervisorTriggerAttempt>> {
        let Some(saved) = self
            .store
            .load_projection(&attempt_head_key(id))
            .map_err(persist)?
        else {
            return Ok(None);
        };
        let head: AttemptHead = serde_json::from_value(saved.value).map_err(persist)?;
        let attempt = self.attempt(id, head.attempt)?.ok_or_else(invalid)?;
        if saved.revision != head.attempt || attempt.admitted.dispatch_id != head.dispatch_id {
            return Err(invalid());
        }
        Ok(Some(attempt))
    }
    fn validate_previous(
        &self,
        trigger: &SupervisorTriggerRecord,
        previous: Option<&SupervisorTriggerAttempt>,
        admission: &AdmissionSnapshot,
        execution: &ExecutionSnapshot,
    ) -> Result<()> {
        if let Some(previous) = previous {
            let current = admission
                .attempts
                .get(&previous.admitted.dispatch_id)
                .ok_or_else(invalid)?;
            let run = execution
                .supervisor_runs
                .get(&previous.admitted.subject.run_id())
                .ok_or_else(invalid)?;
            let mut reserved = current.clone();
            reserved.state = AdmissionState::Reserved;
            if value(&reserved)? != value(&previous.admitted)?
                || current.state != AdmissionState::Reconciled
                || run.generation != previous.admitted.subject.generation()
                || run.state != SupervisorRunState::Closed
            {
                return Err(denied("The prior trigger attempt must be reconciled and its exact run closed before an explicit fresh review"));
            }
        }
        if admission
            .attempts
            .values()
            .filter(|a| a.state != AdmissionState::Reconciled)
            .any(|a| {
                matches!(a.subject, AdmissionSubject::Supervisor { .. })
                    && execution
                        .supervisor_runs
                        .get(&a.subject.run_id())
                        .is_some_and(|r| r.bindings.team_id == trigger.recipient.team_id)
            })
        {
            return Err(denied(
                "A supervisor attempt for this team is already active",
            ));
        }
        Ok(())
    }
    fn unresolved(&self, trigger: &SupervisorTriggerRecord) -> Result<Vec<u64>> {
        let service = SupervisorInstructionService::new(self.store);
        let mut result = Vec::new();
        for e in &trigger.evidence {
            if service
                .decided_entry(&trigger.recipient, e.sequence)?
                .is_none()
            {
                result.push(e.sequence);
            }
        }
        Ok(result)
    }
    fn current_recipient(
        &self,
        session: &CoreSession,
        recipient: &InboxRecipient,
    ) -> Result<ProjectionGuard> {
        let current = TeamInboxService::new(self.store).recipients(session, recipient.team_id)?;
        if recipient.role != InboxRole::Supervisor || !current.recipients.contains(recipient) {
            return Err(denied(
                "Trigger recipient is not the current approved supervisor",
            ));
        }
        Ok(ProjectionGuard {
            key: plans::projection_key(recipient.team_id),
            expected_revision: current.team_revision,
        })
    }
    fn membership(&self, recipient: &InboxRecipient, sequence: u64) -> Result<Option<String>> {
        let Some(saved) = self
            .store
            .load_projection(&membership_key(recipient, sequence)?)
            .map_err(persist)?
        else {
            return Ok(None);
        };
        let link: TriggerLink = serde_json::from_value(saved.value).map_err(persist)?;
        let record = self.trigger(&link.trigger_id)?.ok_or_else(invalid)?;
        if saved.revision != 1
            || record.recipient != *recipient
            || !record.evidence.iter().any(|e| e.sequence == sequence)
        {
            return Err(invalid());
        }
        Ok(Some(link.trigger_id))
    }
    fn scan_head(&self, recipient: &InboxRecipient) -> Result<Option<ScanHead>> {
        let Some(saved) = self
            .store
            .load_projection(&scan_key(recipient)?)
            .map_err(persist)?
        else {
            return Ok(None);
        };
        let head: ScanHead = serde_json::from_value(saved.value.clone()).map_err(persist)?;
        let original = self
            .original_scan(recipient, &head.command_id)?
            .ok_or_else(invalid)?;
        if saved.revision != original.progress.revision || saved.value != value(&original)? {
            return Err(invalid());
        }
        Ok(Some(head))
    }
    fn original_scan(&self, recipient: &InboxRecipient, id: &str) -> Result<Option<ScanHead>> {
        let Some(proof) = self
            .store
            .load_command_evidence(&scan_key(recipient)?, id)
            .map_err(persist)?
        else {
            return Ok(None);
        };
        let head: ScanHead = serde_json::from_value(proof.projection.clone()).map_err(persist)?;
        if head.recipient != *recipient
            || head.command_id != id
            || head.progress.revision != proof.result.revision
            || head.progress.revision == 0
            || head.progress.scanned_through == 0
            || head.progress.scanned_through > head.progress.observed_queue_bound
            || (head.input_coverage.is_none() && proof.projection.get("inputCoverage").is_some())
            || (head.input_coverage.is_some() && head.check_coverage.is_none())
            || (head.check_coverage.is_none() && proof.projection.get("checkCoverage").is_some())
            || (head.check_coverage.is_some() && head.dependency_backfill.is_none())
            || head.dependency_backfill.as_ref().is_some_and(|b| {
                b.through > b.upper
                    || b.upper > head.progress.scanned_through
                    || head.progress.has_more
                        != (b.through < b.upper
                            || head.progress.scanned_through < head.progress.observed_queue_bound)
            })
            || proof.events.len() != 1 + usize::from(head.created.is_some())
            || proof.events[0].kind != "supervisorTriggerScanAdvanced"
            || proof.events[0].project_id != recipient.project_id.to_string()
            || proof.events[0].payload != proof.projection
        {
            return Err(invalid());
        }
        Ok(Some(head))
    }
    fn scan_receipt(
        &self,
        head: ScanHead,
        duplicate: bool,
    ) -> Result<SupervisorTriggerCoalescingReceipt> {
        let created = head
            .created
            .as_deref()
            .map(|id| self.trigger(id)?.ok_or_else(invalid))
            .transpose()?;
        let coverage = coverage(
            head.dependency_backfill.as_ref(),
            head.check_coverage,
            head.input_coverage,
        )
        .into();
        Ok(SupervisorTriggerCoalescingReceipt {
            progress: head.progress,
            created,
            duplicate,
            coverage,
            execution_available: false,
        })
    }
}

fn coverage(
    backfill: Option<&DependencyBackfill>,
    checks: Option<CheckCoverage>,
    input: Option<InputCoverage>,
) -> &'static str {
    if input.is_some() {
        INPUT_COVERAGE
    } else if checks.is_some() {
        CHECK_COVERAGE
    } else if backfill.is_some() {
        COVERAGE
    } else {
        LEGACY_COVERAGE
    }
}
fn dependency_reason(reason: &SupervisorTriggerReason) -> bool {
    matches!(
        reason,
        SupervisorTriggerReason::RequiredInputSelectedObserved
            | SupervisorTriggerReason::SelectedProducerSupersededObserved
            | SupervisorTriggerReason::DependencySelectionReaffirmedObserved
            | SupervisorTriggerReason::RequiredInputWithdrawnObserved
            | SupervisorTriggerReason::RequiredInputInvalidatedObserved
    )
}

fn check_reason(reason: &SupervisorTriggerReason) -> bool {
    matches!(
        reason,
        SupervisorTriggerReason::CheckCommandExitZeroObserved
            | SupervisorTriggerReason::CheckCommandFailedObserved
            | SupervisorTriggerReason::CheckCommandInterruptedObserved
            | SupervisorTriggerReason::CheckCommandUnknownObserved
    )
}
fn classify(store: &Store, entry: &RecipientInboxEntry) -> Result<Option<SupervisorTriggerReason>> {
    if entry.recipient.role != InboxRole::Supervisor {
        return Err(invalid());
    }
    if entry.update.source_detail_scope
        == crate::team_inbox::InboxSourceDetailScope::RequiredDependency
    {
        #[cfg(test)]
        if tests::legacy_classifier() {
            return Ok(None);
        }
        use crate::team_inbox::dependency::{authenticated_change_kind, ChangeKind};
        let kind = authenticated_change_kind(store, entry)?.ok_or_else(invalid)?;
        return Ok(Some(match kind {
            ChangeKind::RequiredInputSelected => {
                SupervisorTriggerReason::RequiredInputSelectedObserved
            }
            ChangeKind::SelectedProducerSuperseded => {
                SupervisorTriggerReason::SelectedProducerSupersededObserved
            }
            ChangeKind::SelectionReaffirmed => {
                SupervisorTriggerReason::DependencySelectionReaffirmedObserved
            }
            ChangeKind::RequiredInputWithdrawn => {
                SupervisorTriggerReason::RequiredInputWithdrawnObserved
            }
            ChangeKind::RequiredInputInvalidated => {
                SupervisorTriggerReason::RequiredInputInvalidatedObserved
            }
        }));
    }
    if entry.update.source_detail_scope
        == crate::team_inbox::InboxSourceDetailScope::IntegrationCheck
    {
        #[cfg(test)]
        if tests::legacy_classifier() || tests::dependency_only_classifier() {
            return Ok(None);
        }
        use crate::integration_checks::CheckCommandOutcome;
        let outcome =
            crate::team_inbox::checks::authenticated_outcome(store, entry)?.ok_or_else(invalid)?;
        return Ok(Some(match outcome {
            CheckCommandOutcome::ExitZero => SupervisorTriggerReason::CheckCommandExitZeroObserved,
            CheckCommandOutcome::ExitNonzero => SupervisorTriggerReason::CheckCommandFailedObserved,
            CheckCommandOutcome::Interrupted => {
                SupervisorTriggerReason::CheckCommandInterruptedObserved
            }
            CheckCommandOutcome::Unknown => SupervisorTriggerReason::CheckCommandUnknownObserved,
        }));
    }
    if !matches!(entry.update.author, InboxAuthor::Worker { parent_agent_id, parent_generation, .. } if parent_agent_id == entry.recipient.agent_id && parent_generation == entry.recipient.generation)
    {
        return Ok(None);
    }
    if entry.update.source.event_kind != "nativeDispatchObserved" {
        return Ok(None);
    }
    let source = &entry.update.source;
    let proof = command(store, &source.projection_key, &source.command_id)?;
    let event = proof
        .events
        .iter()
        .find(|e| e.id == source.event_id.to_string() && e.sequence == source.event_sequence)
        .ok_or_else(invalid)?;
    if event.kind != source.event_kind
        || event.payload["simulation"] != false
        || event.payload["evidenceKind"] != "observed"
    {
        return Err(invalid());
    }
    Ok(match event.payload["kind"].as_str().ok_or_else(invalid)? {
        "workerInputRequested" | "workerInputAwaitingUser" => {
            #[cfg(test)]
            if tests::input_unavailable_classifier() {
                return Ok(None);
            }
            crate::native_dispatch::questions::validate(&event.payload["payload"])?;
            let waiting = event.payload["kind"] == "workerInputAwaitingUser";
            if proof.projection["stopRequested"] != !waiting
                || (waiting
                    && (event.payload["payload"]["content"] != "fullSafe"
                        || event.payload["payload"]["secretQuestionCount"] != 0))
            {
                return Err(invalid());
            }
            Some(SupervisorTriggerReason::WorkerInputRequestedObserved)
        }
        "transportFault" | "requestFailed" => Some(SupervisorTriggerReason::RuntimeBlockerObserved),
        "unsupportedNativeEvent" if proof.projection["stopRequested"] == true => {
            Some(SupervisorTriggerReason::RuntimeBlockerObserved)
        }
        "approvalBlocked" => Some(SupervisorTriggerReason::ApprovalBlockedObserved),
        "processTerminal" => Some(SupervisorTriggerReason::ProcessEndedObserved),
        "providerObserved" => {
            let observation = &event.payload["payload"]["observation"];
            if observation.get("body").is_none() {
                return Ok(None);
            }
            let event: NormalizedEvent =
                serde_json::from_value(observation.clone()).map_err(persist)?;
            match event.body {
                EventBody::PermissionDenied { .. } | EventBody::Failure { .. } => {
                    Some(SupervisorTriggerReason::RuntimeBlockerObserved)
                }
                EventBody::ApprovalRequested { .. } => {
                    Some(SupervisorTriggerReason::ApprovalBlockedObserved)
                }
                EventBody::TurnCompleted { .. } => {
                    Some(SupervisorTriggerReason::TurnCompletionReported)
                }
                _ => None,
            }
        }
        _ => None,
    })
}
fn command(store: &Store, key: &str, id: &str) -> Result<CommandEvidence> {
    store
        .load_command_evidence(key, id)
        .map_err(persist)?
        .ok_or_else(invalid)
}
fn core(store: &Store, session: &CoreSession) -> Result<ExecutionSnapshot> {
    let snapshot = ExecutionAuthority::new(store).snapshot()?;
    if snapshot.core_instance != Some(session.instance())
        || snapshot.core_generation != session.generation()
    {
        return Err(denied("Supervisor trigger core is fenced"));
    }
    Ok(snapshot)
}
fn valid_command(id: &str) -> Result<()> {
    if id.is_empty() || id.len() > 256 || id.contains('\0') || redact_text(id) != id {
        return Err(invalid());
    }
    Ok(())
}
fn valid_id(id: &str) -> Result<()> {
    if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid());
    }
    Ok(())
}
fn digest(v: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(v).map_err(persist)?)
    ))
}
fn value(v: &impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(v).map_err(persist)
}
fn scan_key(r: &InboxRecipient) -> Result<String> {
    Ok(format!("supervisor.trigger.scan.v1:{}", digest(r)?))
}
fn trigger_key(id: &str) -> String {
    format!("supervisor.trigger.v1:{id}")
}
fn position_key(r: &InboxRecipient, n: u64) -> Result<String> {
    Ok(format!("supervisor.trigger.position.v1:{}:{n}", digest(r)?))
}
fn membership_key(r: &InboxRecipient, n: u64) -> Result<String> {
    Ok(format!("supervisor.trigger.member.v1:{}:{n}", digest(r)?))
}
fn attempt_key(id: &str, n: u64) -> String {
    format!("supervisor.trigger.attempt.v1:{id}:{n}")
}
fn attempt_head_key(id: &str) -> String {
    format!("supervisor.trigger.attempt.head.v1:{id}")
}
fn persist(e: impl std::fmt::Display) -> Error {
    Error::Persistence(e.to_string())
}
fn invalid() -> Error {
    denied("Supervisor trigger source, receipt or binding is inconsistent")
}
fn denied(message: &str) -> Error {
    Error::InvalidState(message.into())
}

#[cfg(test)]
type CommitHook = Box<dyn FnOnce(&Store)>;
#[cfg(test)]
thread_local! {
    static BEFORE_COMMIT: std::cell::RefCell<Option<CommitHook>> = const { std::cell::RefCell::new(None) };
    static LOSE_REPLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
#[cfg(test)]
pub(crate) fn before_admission_commit(store: &Store) {
    let hook = BEFORE_COMMIT.with(|h| h.borrow_mut().take());
    if let Some(hook) = hook {
        hook(store);
    }
}
#[cfg(test)]
pub(crate) fn lose_admission_reply() -> bool {
    LOSE_REPLY.with(|cell| cell.replace(false))
}

#[cfg(test)]
#[path = "supervisor_triggers_tests.rs"]
mod tests;

#[cfg(test)]
pub(crate) fn with_legacy_classifier<T>(f: impl FnOnce() -> T) -> T {
    tests::with_legacy_classifier(f)
}

#[cfg(test)]
pub(crate) fn with_scan_commit_fault<T>(
    boundary: codeswitch_storage::CommitBoundary,
    f: impl FnOnce() -> T,
) -> T {
    tests::with_scan_commit_fault(boundary, f)
}
