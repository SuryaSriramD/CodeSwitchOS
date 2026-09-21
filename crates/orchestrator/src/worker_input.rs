//! Original-live User input answers. Serialized records are historical facts,
//! never a transport, callback, dispatch permit or replacement owner.
use super::*;
use crate::{
    admission::{AdmissionSnapshot, AdmissionState, AdmittedAttempt},
    service::CoordinatorService,
};
use codeswitch_providers::session::{InputAnswers, InputQuestion};
use codeswitch_storage::{CommitInventory, DispatchGuard};
use std::collections::BTreeMap;

pub(super) const MAX_INPUTS: usize = 8;
const MAX_RECORD_BYTES: usize = 512 * 1024;
#[cfg(feature = "fixture-dispatch")]
thread_local! {
    static COMMIT_FAULT:std::cell::RefCell<Option<(Uuid,String,FixtureDispatchFailure)>>=const {std::cell::RefCell::new(None)};
    static INTENT_FAULT:std::cell::RefCell<Option<(Uuid,String)>>=const {std::cell::RefCell::new(None)};
}
#[cfg(feature = "fixture-dispatch")]
pub(super) fn fixture_fail(
    dispatch: Uuid,
    kind: &str,
    point: FixtureDispatchFailure,
) -> Result<()> {
    if !matches!(
        kind,
        "observed" | "answer" | "claim" | "queued" | "written" | "resolved" | "stopped"
    ) || point == FixtureDispatchFailure::ContextSync
    {
        return Err(invalid());
    }
    COMMIT_FAULT.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_some() {
            return Err(invalid());
        }
        *slot = Some((dispatch, kind.into(), point));
        Ok(())
    })
}
#[cfg(feature = "fixture-dispatch")]
fn fixture_check(dispatch: Uuid, command: &str, point: FixtureDispatchFailure) -> Result<()> {
    COMMIT_FAULT.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.as_ref().is_some_and(|(d, k, p)| {
            *d == dispatch && command.starts_with(&format!("worker-input-{k}:")) && *p == point
        }) {
            *slot = None;
            return Err(Error::Persistence(
                "Synthetic exact input-ledger commit interruption".into(),
            ));
        }
        Ok(())
    })
}
#[cfg(feature = "fixture-dispatch")]
pub(super) fn fixture_intent(dispatch: Uuid, mode: Option<&str>) -> Result<()> {
    if mode.is_some_and(|m| !matches!(m, "missing" | "mismatch")) {
        return Err(invalid());
    }
    INTENT_FAULT.with(|slot| *slot.borrow_mut() = mode.map(|m| (dispatch, m.into())));
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerInputAnswerInput {
    pub command_id: String,
    pub dispatch_id: Uuid,
    pub input_id: Uuid,
    pub expected_revision: u64,
    pub request_digest: String,
    pub answers: InputAnswers,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkerInputAnswerState {
    Queued,
    Applying,
    Persisted,
    Written,
    Rejected,
    RetryRequired,
    ReconciliationRequired,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerInputAnswerReceipt {
    pub command_id: String,
    pub request: WorkerInputAnswerInput,
    /// Zero denotes only process-local queue status; nonzero is an authenticated ledger revision.
    pub revision: u64,
    pub state: WorkerInputAnswerState,
    pub message: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkerInputPhase {
    AwaitingUser,
    IntentRecorded,
    Queued,
    Written,
    Resolved,
    Invalidated,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkerInputContent {
    FullSafe,
    UnavailableSensitive,
    UnavailableSize,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerInputNativeId {
    pub kind: String,
    pub value: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerInputNativeIdentity {
    pub request_id: WorkerInputNativeId,
    pub native_session_id: String,
    pub native_turn_id: String,
    pub item_id: String,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerInputRequestView {
    pub input_id: Uuid,
    pub request_digest: String,
    pub identity_digest: String,
    pub profile_digest: String,
    pub revision: u64,
    pub binding: WorkerInputBinding,
    pub native_identity: Option<WorkerInputNativeIdentity>,
    pub questions: Option<Vec<InputQuestion>>,
    pub content: WorkerInputContent,
    pub deadline_ms: u64,
    pub phase: WorkerInputPhase,
    pub answer_available: bool,
    pub native_resolved: bool,
    pub answer_command_id: Option<String>,
    pub answer_digest: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkerInputTurnPhase {
    Running,
    Stopping,
    Finished,
    RetryRequired,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerInputTurnView {
    pub dispatch_id: Uuid,
    pub project_id: Uuid,
    pub run_id: Uuid,
    pub action_id: Uuid,
    pub revision: u64,
    pub phase: WorkerInputTurnPhase,
    pub requests: Vec<WorkerInputRequestView>,
    pub commands: Vec<WorkerInputAnswerReceipt>,
    pub live: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct OriginalAdmission {
    pub command_id: String,
    pub revision: u64,
    pub attempt: AdmittedAttempt,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct NativeSource {
    pub command_id: String,
    pub revision: u64,
    pub event_id: String,
    pub event_sequence: u64,
    pub record: NativeDispatchRecord,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct AnswerRecord {
    pub request: WorkerInputAnswerInput,
    pub digest: String,
    pub intent_revision: u64,
    pub claim_id: Option<Uuid>,
    pub wire_digest: Option<String>,
    pub byte_count: Option<usize>,
    pub queued: bool,
    pub written: Option<crate::tool_approvals::ResponseWritten>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct InputRecord {
    pub id: Uuid,
    pub revision: u64,
    pub source: NativeSource,
    pub identity_digest: String,
    pub request_digest: String,
    pub profile_digest: String,
    pub binding: WorkerInputBinding,
    pub identity: WorkerInputNativeIdentity,
    pub questions: Vec<InputQuestion>,
    pub deadline_ms: u64,
    pub answer: Option<AnswerRecord>,
    pub resolved: bool,
    pub invalidated: bool,
    pub unknown: bool,
}
// Inert serialized binding. Never convertible to an admission owner or protocol token.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerInputBinding {
    pub core_instance: String,
    pub core_generation: u64,
    pub run_id: String,
    pub action_id: String,
    pub dispatch_id: String,
    pub authority_digest: String,
}
impl WorkerInputBinding {
    pub(super) fn observe(b: &TurnBinding) -> Self {
        Self {
            core_instance: b.core_instance.clone(),
            core_generation: b.core_generation,
            run_id: b.run_id.clone(),
            action_id: b.action_id.clone(),
            dispatch_id: b.dispatch_id.clone(),
            authority_digest: b.authority_digest.clone(),
        }
    }
    pub(super) fn view(&self) -> TurnBinding {
        TurnBinding {
            core_instance: self.core_instance.clone(),
            core_generation: self.core_generation,
            run_id: self.run_id.clone(),
            action_id: self.action_id.clone(),
            dispatch_id: self.dispatch_id.clone(),
            authority_digest: self.authority_digest.clone(),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct InputSnapshot {
    pub revision: u64,
    pub command_id: String,
    pub command_digest: String,
    pub origin: OriginalAdmission,
    pub requests: BTreeMap<Uuid, InputRecord>,
}

pub(super) fn json(v: &impl Serialize) -> Result<Value> {
    serde_json::to_value(v).map_err(persistence)
}
pub(super) fn hash(v: &impl Serialize) -> Result<String> {
    Ok(digest(&serde_json::to_vec(v).map_err(persistence)?))
}
pub(super) fn key(dispatch: Uuid) -> String {
    format!("native.worker-input.v1:{dispatch}")
}
pub(super) fn answer_command(command: &str) -> String {
    format!("worker-input-answer:{command}")
}
pub(super) fn invalid() -> Error {
    denied("Original worker input request or answer evidence is unavailable")
}
fn bounded(v: &impl Serialize) -> Result<()> {
    if serde_json::to_vec(v).map_err(persistence)?.len() > MAX_RECORD_BYTES {
        return Err(invalid());
    }
    Ok(())
}
fn hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
pub fn validate_answer_shape(r: &WorkerInputAnswerInput) -> Result<()> {
    if r.command_id.is_empty()
        || r.command_id.len() > 128
        || !r
            .command_id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_:.".contains(&c))
        || r.dispatch_id.is_nil()
        || r.input_id.is_nil()
        || r.expected_revision == 0
        || r.expected_revision >= i64::MAX as u64
        || !hex(&r.request_digest)
        || r.answers.is_empty()
        || r.answers.len() > 3
    {
        return Err(invalid());
    }
    for (id, values) in &r.answers {
        if id.is_empty() || id.len() > 256 || values.is_empty() || values.len() > 8 {
            return Err(invalid());
        }
        let mut unique = std::collections::BTreeSet::new();
        for value in values {
            if value.trim().is_empty()
                || value.len() > 2048
                || value.contains('\0')
                || !unique.insert(value)
            {
                return Err(invalid());
            }
        }
    }
    let value = json(&r.answers)?;
    if serde_json::to_vec(&value).map_err(persistence)?.len() > 8192
        || redact_value(&value) != value
    {
        return Err(invalid());
    }
    Ok(())
}
pub(super) fn answer_digest(request_digest: &str, answers: &InputAnswers) -> Result<String> {
    hash(&("codex-worker-input-answer-v1", request_digest, answers))
}
pub(super) fn validate_answers(record: &InputRecord, input: &WorkerInputAnswerInput) -> Result<()> {
    validate_answer_shape(input)?;
    if record.id != input.input_id
        || record.binding.dispatch_id != input.dispatch_id.to_string()
        || record.request_digest != input.request_digest
        || input.answers.len() != record.questions.len()
    {
        return Err(invalid());
    }
    for q in &record.questions {
        let answers = input.answers.get(&q.id).ok_or_else(invalid)?;
        if q.is_secret
            || (!q.is_other
                && q.options.as_ref().is_some_and(|options| {
                    answers
                        .iter()
                        .any(|a| !options.iter().any(|o| o.label == *a))
                }))
        {
            return Err(invalid());
        }
    }
    Ok(())
}

pub(super) fn authenticate_origin(store: &Store, origin: &OriginalAdmission) -> Result<()> {
    let proof = store
        .load_command_evidence(crate::admission::KEY, &origin.command_id)
        .map_err(persistence)?
        .ok_or_else(invalid)?;
    let saved: AdmissionSnapshot =
        serde_json::from_value(proof.projection.clone()).map_err(persistence)?;
    let a = &origin.attempt;
    let AdmissionSubject::Worker {
        run_id,
        action_id,
        generation,
    } = a.subject
    else {
        return Err(invalid());
    };
    if origin.revision == 0
        || saved.revision != origin.revision
        || proof.result.revision != origin.revision
        || proof.result.duplicate
        || a.state != AdmissionState::Reserved
        || saved.last_command_digest != a.request_digest
        || saved.attempts.get(&a.dispatch_id).map(json).transpose()? != Some(json(a)?)
        || proof.events.len() != 2
    {
        return Err(invalid());
    }
    if proof.events[0].project_id != "application:execution"
        || proof.events[0].kind != "executionAuthorityChanged"
        || proof.events[0].payload
            != json!({"coreGeneration":a.core_generation,"operation":ExecutionOperation::MarkDispatched{run_id,action_id,writer_generation:generation,dispatch_id:a.dispatch_id}})
        || proof.events[1].project_id != a.project_id.to_string()
        || proof.events[1].kind != "inferenceAdmitted"
        || proof.events[1].payload
            != json!({"dispatchId":a.dispatch_id,"subject":a.subject,"contextHash":a.context_hash})
    {
        return Err(invalid());
    }
    Ok(())
}
pub(super) fn authenticate_source(
    store: &Store,
    origin: &OriginalAdmission,
    r: &InputRecord,
) -> Result<()> {
    let s = &r.source;
    let proof = store
        .load_command_evidence(
            &super::key(s.record.binding.run_id, s.record.binding.action_id),
            &s.command_id,
        )
        .map_err(persistence)?
        .ok_or_else(invalid)?;
    let a = &origin.attempt;
    if proof.projection != json(&s.record)?
        || s.revision != s.record.revision
        || proof.result.revision != s.revision
        || proof.result.duplicate
        || proof.events.len() != 1
        || s.command_id != format!("native-observation.{}.{}", a.dispatch_id, s.revision)
        || s.record.binding.dispatch_id != a.dispatch_id
        || s.record.project_id != a.project_id.to_string()
        || s.record.binding.core_instance != a.core_instance
        || s.record.binding.core_generation != a.core_generation
        || s.record.wire_digest != a.request_hash
        || s.record.input_digest != a.input_hash
        || r.binding.dispatch_id != a.dispatch_id.to_string()
        || r.profile_digest != a.profile_hash
        || hash(&r.binding.view())? != a.intent_digest
    {
        return Err(invalid());
    }
    let AdmissionSubject::Worker {
        run_id,
        action_id,
        generation,
    } = a.subject
    else {
        return Err(invalid());
    };
    let b = &s.record.binding;
    if b.run_id != run_id
        || b.action_id != action_id
        || b.runner_instance != a.runner_instance
        || b.scope != (codeswitch_runner::RunnerScope::ProjectWriter { generation })
        || r.binding.run_id != run_id.to_string()
        || r.binding.action_id != action_id.to_string()
        || s.record.effects != "unknown"
        || s.record.stop_requested
    {
        return Err(invalid());
    }
    let event = &proof.events[0];
    if event.id != s.event_id
        || event.sequence != s.event_sequence
        || event.sequence == 0
        || event.kind != "nativeDispatchObserved"
        || event.project_id != a.project_id.to_string()
        || event.payload["kind"] != "workerInputAwaitingUser"
        || event.payload["revision"] != s.revision
        || event.payload["dispatchId"] != a.dispatch_id.to_string()
        || event.payload["runId"] != r.binding.run_id
        || event.payload["actionId"] != r.binding.action_id
        || event.payload["simulation"] != false
        || event.payload["evidenceKind"] != "observed"
    {
        return Err(invalid());
    }
    super::questions::validate(&event.payload["payload"])?;
    if event.payload["payload"]["content"] != "fullSafe"
        || event.payload["payload"]["secretQuestionCount"] != 0
        || event.payload["payload"]["requestDigest"] != r.request_digest
        || event.payload["payload"]["identityDigest"] != r.identity_digest
        || event.payload["payload"]["questions"] != json(&r.questions)?
    {
        return Err(invalid());
    }
    let raw_identity = &event.payload["payload"]["identity"];
    let native_id = match r.identity.request_id.kind.as_str() {
        "number" => {
            let number = r
                .identity
                .request_id
                .value
                .parse::<i64>()
                .map_err(|_| invalid())?;
            if number.to_string() != r.identity.request_id.value {
                return Err(invalid());
            }
            serde_json::json!(number)
        }
        "text" => serde_json::json!(r.identity.request_id.value),
        _ => return Err(invalid()),
    };
    if raw_identity
        != &json!({"requestId":native_id,"nativeSessionId":r.identity.native_session_id,"nativeTurnId":r.identity.native_turn_id,"itemId":r.identity.item_id})
    {
        return Err(invalid());
    }
    let mut prior = s.record.clone();
    prior.last_observation_digest = if s.revision == 1 {
        String::new()
    } else {
        let p = store
            .load_command_evidence(
                &super::key(s.record.binding.run_id, s.record.binding.action_id),
                &format!("native-observation.{}.{}", a.dispatch_id, s.revision - 1),
            )
            .map_err(persistence)?
            .ok_or_else(invalid)?;
        let p: NativeDispatchRecord = serde_json::from_value(p.projection).map_err(persistence)?;
        if p.revision + 1 != s.revision || p.binding != s.record.binding {
            return Err(invalid());
        }
        p.last_observation_digest
    };
    if hash(&(&event.payload["kind"], &event.payload["payload"], &prior))?
        != s.record.last_observation_digest
    {
        return Err(invalid());
    }
    Ok(())
}
fn authenticate_snapshot_shape(store: &Store, s: &InputSnapshot) -> Result<()> {
    bounded(s)?;
    authenticate_origin(store, &s.origin)?;
    if s.revision == 0
        || s.command_id.is_empty()
        || !hex(&s.command_digest)
        || s.requests.is_empty()
        || s.requests.len() > MAX_INPUTS
    {
        return Err(invalid());
    }
    for (id, r) in &s.requests {
        if id != &r.id
            || r.id.is_nil()
            || r.revision == 0
            || r.revision > s.revision
            || r.deadline_ms == 0
            || !hex(&r.request_digest)
            || !hex(&r.identity_digest)
            || !hex(&r.profile_digest)
            || r.questions.iter().any(|q| q.is_secret)
        {
            return Err(invalid());
        }
        codeswitch_providers::session::validate_input_questions(&r.questions)
            .map_err(persistence)?;
        if redact_value(&json(&r.questions)?) != json(&r.questions)? {
            return Err(invalid());
        }
        authenticate_source(store, &s.origin, r)?;
        if let Some(a) = &r.answer {
            validate_answers(r, &a.request)?;
            if a.digest != answer_digest(&r.request_digest, &a.request.answers)?
                || a.intent_revision == 0
                || a.intent_revision > s.revision
                || a.claim_id.is_some() != (a.wire_digest.is_some() && a.byte_count.is_some())
                || a.wire_digest.as_ref().is_some_and(|d| !hex(d))
                || a.byte_count.is_some_and(|n| n == 0 || n > 32768)
                || (a.queued && a.claim_id.is_none())
                || (a.written.is_some() && !a.queued)
            {
                return Err(invalid());
            }
        }
    }
    Ok(())
}
fn original_shape(store: &Store, dispatch: Uuid, command: &str) -> Result<Option<InputSnapshot>> {
    let Some(p) = store
        .load_command_evidence(&key(dispatch), command)
        .map_err(persistence)?
    else {
        return Ok(None);
    };
    #[cfg(feature = "fixture-dispatch")]
    let p = if command.starts_with("worker-input-answer:") {
        let mode = INTENT_FAULT.with(|slot| {
            slot.borrow()
                .as_ref()
                .filter(|(d, _)| *d == dispatch)
                .map(|(_, m)| m.clone())
        });
        match mode.as_deref() {
            Some("missing") => return Ok(None),
            Some("mismatch") => {
                let mut bad = p;
                bad.projection["commandDigest"] = json!("0".repeat(64));
                bad
            }
            _ => p,
        }
    } else {
        p
    };
    let s: InputSnapshot = serde_json::from_value(p.projection.clone()).map_err(persistence)?;
    authenticate_snapshot_shape(store, &s)?;
    if s.origin.attempt.dispatch_id != dispatch
        || s.command_id != command
        || p.result.revision != s.revision
        || p.result.duplicate
        || p.events.len() != 1
        || p.events[0].kind != "workerInputChanged"
        || p.events[0].project_id != s.origin.attempt.project_id.to_string()
        || p.events[0].payload != p.projection
        || p.events[0].sequence == 0
    {
        return Err(invalid());
    }
    Ok(Some(s))
}
// Authenticate each copied User intent against its own immutable command. The
// source loader deliberately performs shape/source checks without recursively
// traversing copied answer proofs; the caller checks every bounded current row.
fn authenticate_intents(store: &Store, s: &InputSnapshot, fresh: bool) -> Result<()> {
    for r in s.requests.values() {
        let Some(a) = &r.answer else { continue };
        let command = answer_command(&a.request.command_id);
        let is_original = s.command_id == command && s.revision == a.intent_revision;
        let original = if fresh && is_original {
            s.clone()
        } else {
            original_shape(store, s.origin.attempt.dispatch_id, &command)?.ok_or_else(invalid)?
        };
        let original_record = original.requests.get(&r.id).ok_or_else(invalid)?;
        let intent = original_record.answer.as_ref().ok_or_else(invalid)?;
        let mut expected = r.clone();
        expected.revision = original_record.revision;
        expected.answer = Some(intent.clone());
        expected.resolved = original_record.resolved;
        expected.invalidated = original_record.invalidated;
        expected.unknown = original_record.unknown;
        if original.revision != a.intent_revision
            || original.command_digest != hash(&a.request)?
            || a.request.expected_revision.checked_add(1) != Some(original.revision)
            || original_record.revision != original.revision
            || original_record.resolved
            || original_record.invalidated
            || original_record.unknown
            || json(&original.origin)? != json(&s.origin)?
            || json(&expected)? != json(original_record)?
            || intent.request != a.request
            || intent.digest != a.digest
            || intent.intent_revision != a.intent_revision
            || intent.claim_id.is_some()
            || intent.wire_digest.is_some()
            || intent.byte_count.is_some()
            || intent.queued
            || intent.written.is_some()
        {
            return Err(invalid());
        }
    }
    Ok(())
}
fn original(store: &Store, dispatch: Uuid, command: &str) -> Result<Option<InputSnapshot>> {
    let Some(s) = original_shape(store, dispatch, command)? else {
        return Ok(None);
    };
    authenticate_intents(store, &s, false)?;
    Ok(Some(s))
}
pub(super) fn read(store: &Store, dispatch: Uuid) -> Result<Option<InputSnapshot>> {
    let head = store.load_projection(&key(dispatch)).map_err(persistence)?;
    let latest = store
        .latest_command_id(&key(dispatch))
        .map_err(persistence)?;
    match (head, latest) {
        (None, None) => Ok(None),
        (Some(h), Some(c)) => {
            let s = original(store, dispatch, &c)?.ok_or_else(invalid)?;
            if h.revision != s.revision || h.value != json(&s)? {
                return Err(invalid());
            }
            Ok(Some(s))
        }
        _ => Err(invalid()),
    }
}
pub(super) fn commit(
    store: &Store,
    gate: &DispatchGuard<'_>,
    command: &str,
    command_digest: &str,
    mut next: InputSnapshot,
) -> Result<InputSnapshot> {
    if let Some(old) = original(store, next.origin.attempt.dispatch_id, command)? {
        if old.command_digest != command_digest {
            return Err(invalid());
        }
        return Ok(old);
    }
    let prior = read(store, next.origin.attempt.dispatch_id)?;
    let revision = prior.as_ref().map_or(0, |p| p.revision);
    if revision != next.revision {
        return Err(invalid());
    }
    next.revision = revision
        .checked_add(1)
        .filter(|v| *v < i64::MAX as u64)
        .ok_or_else(invalid)?;
    next.command_id = command.into();
    next.command_digest = command_digest.into();
    authenticate_snapshot_shape(store, &next)?;
    authenticate_intents(store, &next, true)?;
    let value = json(&next)?;
    #[cfg(feature = "fixture-dispatch")]
    fixture_check(
        next.origin.attempt.dispatch_id,
        command,
        FixtureDispatchFailure::BeforeCommit,
    )?;
    store
        .commit_with_inventory_with_dispatch(
            gate,
            &key(next.origin.attempt.dispatch_id),
            revision,
            command,
            &value,
            &[NewEvent::new(
                next.origin.attempt.project_id.to_string(),
                "workerInputChanged",
                value.clone(),
            )],
            &[],
            &[],
            &CommitInventory::project(&next.origin.attempt.project_id.to_string(), 1),
        )
        .map_err(persistence)?;
    #[cfg(feature = "fixture-dispatch")]
    fixture_check(
        next.origin.attempt.dispatch_id,
        command,
        FixtureDispatchFailure::AfterCommit,
    )?;
    original(store, next.origin.attempt.dispatch_id, command)?.ok_or_else(invalid)
}
fn state(r: &InputRecord) -> WorkerInputPhase {
    if r.answer.as_ref().is_some_and(|a| a.written.is_some()) {
        WorkerInputPhase::Written
    } else if r.unknown {
        WorkerInputPhase::Unknown
    } else if r.invalidated {
        WorkerInputPhase::Invalidated
    } else if r.resolved {
        WorkerInputPhase::Resolved
    } else if r.answer.as_ref().is_some_and(|a| a.queued) {
        WorkerInputPhase::Queued
    } else if r.answer.is_some() {
        WorkerInputPhase::IntentRecorded
    } else {
        WorkerInputPhase::AwaitingUser
    }
}
pub(super) fn request_view(r: &InputRecord) -> WorkerInputRequestView {
    WorkerInputRequestView {
        input_id: r.id,
        request_digest: r.request_digest.clone(),
        identity_digest: r.identity_digest.clone(),
        profile_digest: r.profile_digest.clone(),
        revision: r.revision,
        binding: r.binding.clone(),
        native_identity: Some(r.identity.clone()),
        questions: Some(r.questions.clone()),
        content: WorkerInputContent::FullSafe,
        deadline_ms: r.deadline_ms,
        phase: state(r),
        answer_available: false,
        native_resolved: r.resolved,
        answer_command_id: r.answer.as_ref().map(|a| a.request.command_id.clone()),
        answer_digest: r.answer.as_ref().map(|a| a.digest.clone()),
    }
}
pub(super) fn answer_receipt_at(
    s: &InputSnapshot,
    r: &InputRecord,
) -> Result<WorkerInputAnswerReceipt> {
    let a = r.answer.as_ref().ok_or_else(invalid)?;
    Ok(WorkerInputAnswerReceipt {
        command_id: a.request.command_id.clone(),
        request: a.request.clone(),
        revision: s.revision,
        state: if a.written.is_some() {
            WorkerInputAnswerState::Written
        } else if r.unknown || r.invalidated || r.resolved {
            WorkerInputAnswerState::ReconciliationRequired
        } else {
            WorkerInputAnswerState::Persisted
        },
        message: None,
    })
}
/// Exact original User intent lookup, with no owner requirement and no reply work.
/// The current authenticated progress may have advanced; original intent cannot change.
pub fn answer_receipt(
    service: &CoordinatorService,
    session: &CoreSession,
    input: &WorkerInputAnswerInput,
) -> Result<Option<WorkerInputAnswerReceipt>> {
    validate_answer_shape(input)?;
    let store = &service.store;
    let _gate = store.dispatch_guard().map_err(persistence)?;
    let core = ExecutionAuthority::new(store).snapshot()?;
    if core.core_instance != Some(session.instance())
        || core.core_generation != session.generation()
    {
        return Err(invalid());
    }
    let Some(old) = original(store, input.dispatch_id, &answer_command(&input.command_id))? else {
        return Ok(None);
    };
    let r = old.requests.get(&input.input_id).ok_or_else(invalid)?;
    if r.answer.as_ref().is_none_or(|a| a.request != *input) {
        return Err(invalid());
    }
    let current = read(store, input.dispatch_id)?.ok_or_else(invalid)?;
    let r = current.requests.get(&input.input_id).ok_or_else(invalid)?;
    if r.answer.as_ref().is_none_or(|a| a.request != *input) {
        return Err(invalid());
    }
    answer_receipt_at(&current, r).map(Some)
}

#[cfg(test)]
#[path = "worker_input_tests.rs"]
mod tests;
