//! Bounded, authenticated worker evidence. No live frame, cancellation control,
//! launch configuration, admission permit or writer release is reconstructed.
use crate::{
    admission::{AdmissionSetting, AdmissionSnapshot, AdmissionState, AdmissionSubject},
    execution::{CoreSession, ExecutionAuthority},
    native_worker::{setup_snapshot, WorkerSetupStage},
    service::CoordinatorService,
    worker_request::{self, AssignmentWorkerView},
    worker_turn_desktop::{
        ConfirmationRecord, ReviewRecord, WorkerTurnConfirmationInput, WorkerTurnPhase,
        WorkerTurnView,
    },
    Actor, Error, Result,
};
use codeswitch_storage::{redact_text, CommandEvidence, ProjectionGuard, Store};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub(crate) const PREFIX: &str = "worker.";
const REQUEST: &str = "worker.request.v1.";
const REVIEW: &str = "worker.turn.review.v1:";
const CONFIRMATION: &str = "worker.turn.confirmation.v1:";

pub(crate) fn is_source_key(key: &str) -> bool {
    [REQUEST, REVIEW, CONFIRMATION]
        .iter()
        .any(|prefix| key.starts_with(prefix))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerHistoryInput {
    pub project_id: Option<Uuid>,
    pub after: Option<String>,
    pub limit: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerHistoryPage {
    pub items: Vec<WorkerHistoryItem>,
    pub next_cursor: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkerHistoryKind {
    Request,
    Review,
    Confirmation,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkerHistoryState {
    Prepared,
    Incomplete,
    Acknowledged,
    RecordedOutcome,
    ReconciliationRequired,
    InvalidEvidence,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerHistorySource {
    pub command_id: String,
    pub event_id: String,
    pub event_sequence: u64,
    pub revision: u64,
    pub kind: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerHistoryOutcome {
    pub admission_state: Option<String>,
    pub input_written: bool,
    pub provider_accepted: bool,
    pub terminal_recorded: bool,
    pub effects: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerHistoryItem {
    pub id: String,
    pub kind: WorkerHistoryKind,
    pub project_id: Option<Uuid>,
    pub run_id: Option<Uuid>,
    pub action_id: Option<Uuid>,
    pub dispatch_id: Option<Uuid>,
    pub source_core_instance: Option<Uuid>,
    pub source_core_generation: Option<u64>,
    pub state: WorkerHistoryState,
    pub request: Option<AssignmentWorkerView>,
    pub request_command_id: Option<String>,
    pub review: Option<WorkerTurnView>,
    pub confirmation: Option<WorkerTurnConfirmationInput>,
    pub acknowledgment_id: Option<Uuid>,
    pub acknowledgment_recorded: bool,
    pub outcome: Option<WorkerHistoryOutcome>,
    pub sources: Vec<WorkerHistorySource>,
    pub issue: Option<String>,
    pub execution_available: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Cursor {
    after: String,
    upper: String,
    project_id: Option<Uuid>,
    core: Uuid,
    generation: u64,
}

impl CoordinatorService {
    pub fn worker_history(
        &self,
        session: &CoreSession,
        input: &WorkerHistoryInput,
    ) -> Result<WorkerHistoryPage> {
        history(&self.store, session, input)
    }
}

pub fn history(
    store: &Store,
    session: &CoreSession,
    input: &WorkerHistoryInput,
) -> Result<WorkerHistoryPage> {
    if !(1..=16).contains(&input.limit)
        || input.project_id.is_some_and(|id| id.is_nil())
        || input.after.as_ref().is_some_and(|s| s.len() > 2048)
    {
        return Err(invalid());
    }
    current_core(store, session)?;
    let cursor: Option<Cursor> = input
        .after
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|_| invalid())?;
    if cursor.as_ref().is_some_and(|c| {
        c.project_id != input.project_id
            || c.core != session.instance()
            || c.generation != session.generation()
    }) {
        return Err(Error::Permission(
            "Worker history cursor belongs to another scope or core".into(),
        ));
    }
    let page = store
        .projection_keys_page(
            PREFIX,
            cursor.as_ref().map(|c| c.after.as_str()),
            cursor.as_ref().map(|c| c.upper.as_str()),
            input.limit,
        )
        .map_err(persist)?;
    let mut items = Vec::new();
    for key in &page.keys {
        if let Some(observed) = read_source(store, session, key)? {
            observed.validate_guards(store)?;
            // Unknown project on invalid evidence must not be attributed to a
            // selected project. It remains visible in global Recovery history.
            if input.project_id.is_none() || input.project_id == observed.item.project_id {
                items.push(observed.item);
            }
        }
    }
    current_core(store, session)?;
    let next_cursor = if page.has_more {
        Some(
            serde_json::to_string(&Cursor {
                after: page.keys.last().ok_or_else(invalid)?.clone(),
                upper: page.upper_bound.ok_or_else(invalid)?,
                project_id: input.project_id,
                core: session.instance(),
                generation: session.generation(),
            })
            .map_err(persist)?,
        )
    } else {
        None
    };
    Ok(WorkerHistoryPage { items, next_cursor })
}

pub(crate) struct ObservedHistory {
    pub item: WorkerHistoryItem,
    pub guards: Vec<ProjectionGuard>,
}
impl ObservedHistory {
    fn validate_guards(&self, store: &Store) -> Result<()> {
        for guard in &self.guards {
            let actual = store
                .load_projection(&guard.key)
                .map_err(persist)?
                .map_or(0, |p| p.revision);
            if actual != guard.expected_revision {
                return Err(Error::StaleRevision {
                    expected: guard.expected_revision,
                    actual,
                });
            }
        }
        Ok(())
    }
}

/// At most a fixed number of receipt reads per source. Native delivery's longer
/// chain is imported by the separately bounded context-recovery service first.
pub(crate) fn read_source(
    store: &Store,
    session: &CoreSession,
    key: &str,
) -> Result<Option<ObservedHistory>> {
    let (kind, prefix) = if key.starts_with(REQUEST) {
        (WorkerHistoryKind::Request, REQUEST)
    } else if key.starts_with(REVIEW) {
        (WorkerHistoryKind::Review, REVIEW)
    } else if key.starts_with(CONFIRMATION) {
        (WorkerHistoryKind::Confirmation, CONFIRMATION)
    } else {
        return Ok(None);
    };
    let mut observed = ObservedHistory {
        item: empty(key, kind),
        guards: vec![],
    };
    let result = (|| {
        // These companion guards cover receipt absence becoming presence while
        // startup persists its classification, as well as live claim changes.
        load(store, crate::admission::KEY, &mut observed.guards)?;
        let id = key
            .strip_prefix(prefix)
            .and_then(|s| Uuid::parse_str(s).ok())
            .filter(|id| !id.is_nil())
            .ok_or_else(invalid)?;
        if key != format!("{prefix}{id}") {
            return Err(invalid());
        }
        let saved = load(store, key, &mut observed.guards)?.ok_or_else(invalid)?;
        if kind == WorkerHistoryKind::Request {
            // Decode before the original reader so malformed schema is an
            // evidence issue, while operational storage failures stay retryable.
            let _: worker_request::Record =
                serde_json::from_value(saved.value.clone()).map_err(|_| invalid())?;
            let record = worker_request::history_record(store, id)?.ok_or_else(invalid)?;
            let item = &mut observed.item;
            let stage = if record.revision == 1 {
                "intent"
            } else {
                "ready"
            };
            let command = format!("worker-request-{id}-{stage}");
            let proof = evidence(store, key, &command)?.ok_or_else(invalid)?;
            item.sources
                .push(source(&command, &proof, "assignmentWorkerPrepared")?);
            item.project_id = Some(record.view.project_id);
            item.run_id = Some(record.view.run_id);
            item.action_id = Some(record.view.action_id);
            item.dispatch_id = Some(record.view.dispatch_id);
            item.source_core_instance = Some(record.core_instance);
            item.source_core_generation = Some(record.core_generation);
            item.request_command_id = Some(record.command.command_id);
            let mut view = record.view;
            view.assignment_title = redact_text(&view.assignment_title);
            view.assignment_scope = view
                .assignment_scope
                .iter()
                .map(|s| redact_text(s))
                .collect();
            item.request = Some(view);
            if record.revision == 1 {
                item.state = WorkerHistoryState::Incomplete;
                item.issue = Some("incompletePreparation".into());
            }
        } else {
            let review = read_review(store, id, &mut observed.guards, &mut observed.item.sources)?;
            let item = &mut observed.item;
            item.project_id = Some(review.view.project_id);
            item.run_id = Some(review.view.run_id);
            item.action_id = Some(review.view.action_id);
            item.dispatch_id = Some(id);
            item.source_core_instance = Some(review.core_instance);
            item.source_core_generation = Some(review.core_generation);
            if kind == WorkerHistoryKind::Confirmation {
                let confirmation: ConfirmationRecord =
                    serde_json::from_value(saved.value.clone()).map_err(|_| invalid())?;
                let command = format!("worker-turn-confirm.{id}");
                let proof = evidence(store, key, &command)?.ok_or_else(invalid)?;
                exact_record(
                    &proof,
                    &saved.value,
                    saved.revision,
                    review.view.project_id,
                    "workerTurnConfirmationPrepared",
                )?;
                item.sources
                    .push(source(&command, &proof, "workerTurnConfirmationPrepared")?);
                let ack = &confirmation.acknowledgment;
                if confirmation.revision != 1
                    || saved.revision != 1
                    || confirmation.request.dispatch_id != id
                    || confirmation.request.review_digest != review.view.review_digest
                    || confirmation.request.expected_revision != review.view.revision
                    || ack.subject != review.subject
                    || ack.project_id != review.view.project_id
                    || ack.profile_id != review.profile_id
                    || ack.policy_revision != review.policy_revision
                    || ack.request_hash != review.view.frame_digest
                    || ack.expires_at_ms != review.view.expires_at_ms
                    || ack.consumed_by.is_some()
                    || ack.id.is_nil()
                    || confirmation.admission_command_id != format!("worker-turn-ack.{id}")
                    || confirmation.request.command_id.is_empty()
                    || confirmation.request.command_id.len() > 128
                    || (review.view.charge_exposure
                        == codeswitch_providers::ChargeExposure::Unknown
                        && !confirmation.request.acknowledge_charge_exposure)
                {
                    return Err(invalid());
                }
                item.confirmation = Some(confirmation.request.clone());
                item.acknowledgment_id = Some(ack.id);
                if let Some(proof) = evidence(
                    store,
                    crate::admission::KEY,
                    &confirmation.admission_command_id,
                )? {
                    let state: AdmissionSnapshot =
                        serde_json::from_value(proof.projection.clone()).map_err(|_| invalid())?;
                    let expected_digest = digest(&(
                        review.core_instance,
                        review.core_generation,
                        &confirmation.admission_command_id,
                        confirmation.expected_admission_revision,
                        &Actor::User,
                        &AdmissionSetting::Acknowledge(ack.clone()),
                    ))?;
                    if proof.result.revision
                        != confirmation
                            .expected_admission_revision
                            .checked_add(1)
                            .ok_or_else(invalid)?
                        || state.revision != proof.result.revision
                        || state.last_command_digest != expected_digest
                        || state
                            .acknowledgments
                            .get(&ack.id)
                            .map(value)
                            .transpose()?
                            .as_ref()
                            != Some(&value(ack)?)
                        || proof.events.first().is_none_or(|e| {
                            e.project_id != "application:admission"
                                || e.payload["coreGeneration"] != review.core_generation
                        })
                    {
                        return Err(invalid());
                    }
                    item.sources.push(source(
                        &confirmation.admission_command_id,
                        &proof,
                        "admissionPolicyChanged",
                    )?);
                    item.acknowledgment_recorded = true;
                    item.state = WorkerHistoryState::Acknowledged;
                } else {
                    item.state = WorkerHistoryState::Incomplete;
                    item.issue = Some("missingEvidence".into());
                }
            }
            let mut view = review.view;
            view.live = false;
            view.confirm_available = false;
            view.stop_available = false;
            view.phase = WorkerTurnPhase::ReconciliationRequired;
            view.account_label = view.account_label.map(|s| redact_text(&s));
            view.input_preview = redact_text(&view.input_preview);
            item.review = Some(view);
        }
        read_outcome(store, session, &mut observed)?;
        let item = &mut observed.item;
        if item.source_core_instance != Some(session.instance())
            || item.source_core_generation != Some(session.generation())
        {
            if item.outcome.as_ref().is_some_and(|o| o.terminal_recorded) {
                item.state = WorkerHistoryState::RecordedOutcome;
            } else {
                item.state = WorkerHistoryState::ReconciliationRequired;
                item.issue.get_or_insert_with(|| "ownerUnavailable".into());
            }
        }
        Ok(())
    })();
    if let Err(error) = result {
        match error {
            Error::Persistence(_) => return Err(error),
            _ => {
                if observed.item.sources.is_empty() {
                    observed.item = empty(key, kind);
                }
                observed.item.state = WorkerHistoryState::InvalidEvidence;
                observed.item.issue = Some("invalidEvidence".into());
            }
        }
    }
    Ok(Some(observed))
}

fn read_review(
    store: &Store,
    dispatch: Uuid,
    guards: &mut Vec<ProjectionGuard>,
    sources: &mut Vec<WorkerHistorySource>,
) -> Result<ReviewRecord> {
    let key = format!("{REVIEW}{dispatch}");
    let saved = load(store, &key, guards)?.ok_or_else(invalid)?;
    let review: ReviewRecord =
        serde_json::from_value(saved.value.clone()).map_err(|_| invalid())?;
    let command = format!("worker-turn-review.{dispatch}");
    let proof = evidence(store, &key, &command)?.ok_or_else(invalid)?;
    exact_record(
        &proof,
        &saved.value,
        saved.revision,
        review.view.project_id,
        "workerTurnReviewPrepared",
    )?;
    let mut original = review.view.clone();
    original.review_digest.clear();
    if review.revision != 1
        || saved.revision != 1
        || review.view.revision != 1
        || review.view.dispatch_id != dispatch
        || review.core_instance.is_nil()
        || review.core_generation == 0
        || !matches!(review.subject, AdmissionSubject::Worker { .. })
        || review.subject.run_id() != review.view.run_id
        || review.subject.action_id() != review.view.action_id
        || review.view.review_digest != digest(&original)?
        || review.view.input_preview.len() > 64 * 1024
        || !review.view.confirmations.is_empty()
        || !review.view.stops.is_empty()
        || review.view.phase != WorkerTurnPhase::WaitingConfirmation
        || !review.view.live
    {
        return Err(invalid());
    }
    let setup_key = format!(
        "native.worker.setup.v1:{}:{}",
        review.view.run_id, review.view.action_id
    );
    load(store, &setup_key, guards)?;
    let setup =
        setup_snapshot(store, review.view.run_id, review.view.action_id)?.ok_or_else(invalid)?;
    if setup.stage != WorkerSetupStage::Ready
        || setup.dispatch_id != dispatch
        || setup.project_id != review.view.project_id
        || setup.core_instance != review.core_instance
        || setup.core_generation != review.core_generation
        || setup.frame_digest.as_ref() != Some(&review.view.frame_digest)
        || setup.native_session_id.as_ref() != Some(&review.view.native_session_id)
    {
        return Err(invalid());
    }
    sources.push(source(&command, &proof, "workerTurnReviewPrepared")?);
    Ok(review)
}

fn read_outcome(
    store: &Store,
    session: &CoreSession,
    observed: &mut ObservedHistory,
) -> Result<()> {
    let item = &mut observed.item;
    let (Some(run), Some(action), Some(dispatch)) = (item.run_id, item.action_id, item.dispatch_id)
    else {
        return Ok(());
    };
    let key = format!("native.dispatch.v1.{run}.{action}");
    let saved = load(store, &key, &mut observed.guards)?;
    let claim_command = format!("admission-claim-{dispatch}");
    let claim = evidence(store, crate::admission::KEY, &claim_command)?;
    let mut outcome = WorkerHistoryOutcome {
        admission_state: None,
        input_written: false,
        provider_accepted: false,
        terminal_recorded: false,
        effects: "unknown".into(),
    };
    let mut admitted = None;
    if let Some(claim) = &claim {
        let state: AdmissionSnapshot =
            serde_json::from_value(claim.projection.clone()).map_err(|_| invalid())?;
        let attempt = state.attempts.get(&dispatch).ok_or_else(invalid)?;
        if state.revision != claim.result.revision
            || attempt.subject.run_id() != run
            || attempt.subject.action_id() != action
            || Some(attempt.project_id) != item.project_id
            || attempt.state != AdmissionState::Claimed
            || Some(attempt.core_instance) != item.source_core_instance
            || Some(attempt.core_generation) != item.source_core_generation
            || claim.events.first().is_none_or(|e| {
                e.project_id != attempt.project_id.to_string()
                    || e.payload["dispatchId"] != dispatch.to_string()
            })
        {
            return Err(invalid());
        }
        if let Some(review) = &item.review {
            if attempt.request_hash != review.frame_digest
                || attempt.context_hash != review.context_manifest_hash
                || attempt.input_hash != review.context_input_hash
            {
                return Err(invalid());
            }
        }
        item.sources
            .push(source(&claim_command, claim, "transportSubmissionClaimed")?);
        outcome.admission_state = Some("claimed".into());
        admitted = Some(attempt.clone());
    }
    if let Some(saved) = saved {
        let record: crate::native_dispatch::NativeDispatchRecord =
            serde_json::from_value(saved.value.clone()).map_err(|_| invalid())?;
        if record.revision != saved.revision
            || record.revision == 0
            || record.binding.run_id != run
            || record.binding.action_id != action
            || record.binding.dispatch_id != dispatch
            || Some(record.binding.core_instance) != item.source_core_instance
            || Some(record.binding.core_generation) != item.source_core_generation
            || record.effects != "unknown"
        {
            return Err(invalid());
        }
        if record.project_id != item.project_id.ok_or_else(invalid)?.to_string() {
            return Err(invalid());
        }
        if let Some(attempt) = &admitted {
            let binding = codeswitch_providers::session::TurnBinding {
                core_instance: record.binding.core_instance.to_string(),
                core_generation: record.binding.core_generation,
                run_id: run.to_string(),
                action_id: action.to_string(),
                dispatch_id: dispatch.to_string(),
                authority_digest: record.binding.authority_digest.clone(),
            };
            if record.wire_digest != attempt.request_hash
                || record.input_digest != attempt.input_hash
                || record.binding.runner_instance != attempt.runner_instance
                || record.binding.scope
                    != (codeswitch_runner::RunnerScope::ProjectWriter {
                        generation: attempt.subject.generation(),
                    })
                || digest(&binding)? != attempt.intent_digest
            {
                return Err(invalid());
            }
        }
        if let Some(review) = &item.review {
            if record.wire_digest != review.frame_digest
                || record.input_digest != review.context_input_hash
                || record.native_session_id.as_ref() != Some(&review.native_session_id)
            {
                return Err(invalid());
            }
        }
        let command = format!("native-observation.{dispatch}.{}", record.revision);
        let proof = evidence(store, &key, &command)?.ok_or_else(invalid)?;
        let source = source(&command, &proof, "nativeDispatchObserved")?;
        if proof.projection != saved.value || proof.result.revision != saved.revision {
            return Err(invalid());
        }
        let event = &proof.events[0];
        if event.project_id != record.project_id
            || event.payload["dispatchId"] != dispatch.to_string()
            || event.payload["runId"] != run.to_string()
            || event.payload["actionId"] != action.to_string()
            || event.payload["revision"] != record.revision
            || event.payload["simulation"] != false
            || event.payload["evidenceKind"] != "observed"
        {
            return Err(invalid());
        }
        let previous_digest = if record.revision == 1 {
            String::new()
        } else {
            let previous = evidence(
                store,
                &key,
                &format!("native-observation.{dispatch}.{}", record.revision - 1),
            )?
            .ok_or_else(invalid)?;
            previous.projection["lastObservationDigest"]
                .as_str()
                .ok_or_else(invalid)?
                .to_owned()
        };
        let mut original = record.clone();
        original.last_observation_digest = previous_digest;
        if record.last_observation_digest
            != digest(&(&event.payload["kind"], &event.payload["payload"], &original))?
        {
            return Err(invalid());
        }
        if (record.input_written || record.provider_accepted || record.terminal.is_some())
            && claim.is_none()
        {
            return Err(invalid());
        }
        // Historical delivery facts require the already bounded, authenticated
        // chain checkpoint. A tail receipt alone does not establish its prefix.
        let old = record.binding.core_instance != session.instance()
            || record.binding.core_generation != session.generation();
        if old && (record.input_written || record.provider_accepted) {
            let context_key = format!("context.startup.v1:{run}:{action}");
            load(store, &context_key, &mut observed.guards)?;
            let service = crate::context_delivery::ContextDeliveryService::new(store);
            let context = service.snapshot(run, action)?.ok_or_else(invalid)?;
            if context.record.native_reconciliation.is_none() {
                item.issue = Some("missingEvidence".into());
            } else {
                let context = service.validate_native_history_checkpoint(session, run, action)?;
                let progress = context.record.native_reconciliation.ok_or_else(invalid)?;
                if !progress.complete() {
                    item.issue = Some("missingEvidence".into());
                }
                outcome.input_written = progress.input_written.is_some();
                outcome.provider_accepted = progress.provider_accepted.is_some();
            }
        } else {
            outcome.input_written = record.input_written;
            outcome.provider_accepted = record.provider_accepted;
        }
        outcome.terminal_recorded = record.terminal.is_some();
        item.sources.push(source);
        item.issue.get_or_insert_with(|| "unknownEffects".into());
        if outcome.terminal_recorded {
            item.state = WorkerHistoryState::RecordedOutcome;
        }
    }
    if saved_exists(&outcome) || claim.is_some() {
        item.outcome = Some(outcome);
    }
    Ok(())
}
fn saved_exists(outcome: &WorkerHistoryOutcome) -> bool {
    outcome.input_written
        || outcome.provider_accepted
        || outcome.terminal_recorded
        || outcome.admission_state.is_some()
}

fn empty(key: &str, kind: WorkerHistoryKind) -> WorkerHistoryItem {
    WorkerHistoryItem {
        id: key.into(),
        kind,
        project_id: None,
        run_id: None,
        action_id: None,
        dispatch_id: None,
        source_core_instance: None,
        source_core_generation: None,
        state: WorkerHistoryState::Prepared,
        request: None,
        request_command_id: None,
        review: None,
        confirmation: None,
        acknowledgment_id: None,
        acknowledgment_recorded: false,
        outcome: None,
        sources: vec![],
        issue: None,
        execution_available: false,
    }
}
fn load(
    store: &Store,
    key: &str,
    guards: &mut Vec<ProjectionGuard>,
) -> Result<Option<codeswitch_storage::Projection>> {
    let saved = store.load_projection(key).map_err(read_error)?;
    guards.push(ProjectionGuard {
        key: key.into(),
        expected_revision: saved.as_ref().map_or(0, |p| p.revision),
    });
    Ok(saved)
}
fn evidence(store: &Store, key: &str, command: &str) -> Result<Option<CommandEvidence>> {
    store
        .load_command_evidence(key, command)
        .map_err(read_error)
}
fn source(command: &str, evidence: &CommandEvidence, kind: &str) -> Result<WorkerHistorySource> {
    if evidence.events.len() != 1 || evidence.result.revision == 0 {
        return Err(invalid());
    }
    let event = &evidence.events[0];
    if event.kind != kind
        || event.sequence == 0
        || Uuid::parse_str(&event.id).map_or(true, |id| id.is_nil())
        || evidence.result.first_sequence != Some(event.sequence)
        || evidence.result.last_sequence != Some(event.sequence)
    {
        return Err(invalid());
    }
    Ok(WorkerHistorySource {
        command_id: command.into(),
        event_id: event.id.clone(),
        event_sequence: event.sequence,
        revision: evidence.result.revision,
        kind: kind.into(),
    })
}
fn exact_record(
    proof: &CommandEvidence,
    record: &serde_json::Value,
    revision: u64,
    project: Uuid,
    kind: &str,
) -> Result<()> {
    if proof.projection != *record
        || proof.result.revision != revision
        || proof.events.len() != 1
        || proof.events[0].kind != kind
        || proof.events[0].project_id != project.to_string()
        || proof.events[0].payload != *record
    {
        return Err(invalid());
    }
    Ok(())
}
fn current_core(store: &Store, session: &CoreSession) -> Result<()> {
    let state = ExecutionAuthority::new(store).snapshot()?;
    if state.core_instance != Some(session.instance())
        || state.core_generation != session.generation()
    {
        return Err(Error::Permission(
            "Worker history belongs to a fenced core".into(),
        ));
    }
    Ok(())
}
fn value(value: &impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(persist)
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persist)?)
    ))
}
fn invalid() -> Error {
    Error::InvalidState("Invalid worker history evidence".into())
}
fn read_error(error: codeswitch_storage::Error) -> Error {
    match error {
        codeswitch_storage::Error::IntegrityFailed
        | codeswitch_storage::Error::Json(_)
        | codeswitch_storage::Error::IdempotencyConflict => invalid(),
        other => persist(other),
    }
}
fn persist(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}
