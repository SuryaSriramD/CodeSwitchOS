//! Resumable conversion of original bounded journal snapshots. Legacy bytes stay
//! untouched; recovered observations are explicitly historical, never raw events.
use crate::{
    chat_evidence::*, execution::CoreSession, service::CoordinatorService, working_copy, Error,
    Provider, Result,
};
use codeswitch_storage::{
    BlobStore, CommitInventory, InventoryAttribution, InventoryOwnership, NewEvent,
    ProjectionGuard, ProjectionUpdate,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const JOURNAL: &str = "desktop.direct-chat-journal.v1";
const STATE: &str = "ordinary-chat.journal-backfill.v1";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JournalEvidenceSource {
    pub projection_key: String,
    pub command_id: String,
    pub revision: u64,
    pub snapshot_sha256: String,
    pub entry_sha256: String,
    pub conversation_index: usize,
    pub turn_index: usize,
    pub entry_index: usize,
    pub legacy_event_sequence: Option<u64>,
    pub omissions: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SourceCursor {
    command_id: String,
    revision: u64,
    snapshot_sha256: String,
    conversation: usize,
    turn: usize,
    entry: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChatBackfillProgress {
    pub format: u32,
    pub revision: u64,
    pub through_journal_revision: u64,
    pub after_journal_revision: u64,
    source: Option<SourceCursor>,
    pub recovered_observations: u64,
    pub repeated_snapshots: u64,
    pub empty_conversation_snapshots: u64,
    pub unrepresented_journal_revisions: u64,
    #[serde(default)]
    pub deleted_project_snapshot_entries: u64,
    pub complete: bool,
    pub execution_available: bool,
}
struct Entry {
    identity: ChatEvidenceIdentity,
    kind: String,
    text: String,
    sequence: Option<u64>,
    omissions: Vec<String>,
}

impl CoordinatorService {
    pub fn chat_evidence_backfill_progress(
        &self,
        session: &CoreSession,
    ) -> Result<Option<ChatBackfillProgress>> {
        working_copy::check_session(self, session)?;
        read_state(self)
    }

    /// Freeze the immutable source watermark after legacy recovery and before
    /// accepting the first live canonical turn. Even an empty source is durable.
    pub fn initialize_chat_evidence_backfill(
        &self,
        session: &CoreSession,
    ) -> Result<ChatBackfillProgress> {
        working_copy::check_session(self, session)?;
        if let Some(state) = read_state(self)? {
            return Ok(state);
        }
        let mut state = initial_state(self)?;
        save_state(self, session, &mut state)?;
        read_state(self)?.ok_or_else(|| invalid("Backfill initialization was not retained."))
    }

    /// Visit at most 32 legacy entries. Each new canonical append and its cursor
    /// commit atomically; repeated snapshots only advance the durable cursor.
    /// Calling again after a lost reply continues the original frozen source set.
    pub fn backfill_chat_evidence_step(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        limit: usize,
    ) -> Result<ChatBackfillProgress> {
        if !(1..=32).contains(&limit) {
            return Err(invalid(
                "Choose between one and 32 historical observations.",
            ));
        }
        working_copy::check_session(self, session)?;
        let mut state = self.initialize_chat_evidence_backfill(session)?;
        if state.complete {
            return Ok(state);
        }
        let mut cached: Option<(String, Value)> = None;
        let mut dirty = false;
        for _ in 0..limit {
            if state.source.is_none() {
                let page = self
                    .store
                    .command_ids_page(
                        JOURNAL,
                        (state.after_journal_revision > 0).then_some(state.after_journal_revision),
                        Some(state.through_journal_revision),
                        1,
                    )
                    .map_err(persist)?;
                let Some(entry) = page.entries.first() else {
                    state.complete = true;
                    dirty = true;
                    break;
                };
                let original = self
                    .store
                    .load_command_evidence(JOURNAL, &entry.command_id)
                    .map_err(persist)?
                    .ok_or_else(|| invalid("Original journal response is unavailable."))?;
                if original.result.revision != entry.revision {
                    return Err(invalid("Original journal revision is inconsistent."));
                }
                state.unrepresented_journal_revisions += entry
                    .revision
                    .saturating_sub(state.after_journal_revision + 1);
                let snapshot_sha256 = digest(&original.projection)?;
                cached = Some((entry.command_id.clone(), original.projection));
                state.source = Some(SourceCursor {
                    command_id: entry.command_id.clone(),
                    revision: entry.revision,
                    snapshot_sha256,
                    conversation: 0,
                    turn: 0,
                    entry: 0,
                });
            }
            let cursor = state.source.as_ref().expect("selected source");
            if cached
                .as_ref()
                .is_none_or(|(command, _)| command != &cursor.command_id)
            {
                let original = self
                    .store
                    .load_command_evidence(JOURNAL, &cursor.command_id)
                    .map_err(persist)?
                    .ok_or_else(|| invalid("Original journal response is unavailable."))?;
                if original.result.revision != cursor.revision
                    || digest(&original.projection)? != cursor.snapshot_sha256
                {
                    return Err(invalid("Original journal source changed."));
                }
                cached = Some((cursor.command_id.clone(), original.projection));
            }
            let snapshot = &cached.as_ref().expect("loaded source").1;
            let cursor = state.source.as_mut().expect("selected source");
            let entry = next_entry(snapshot, cursor, &mut state.empty_conversation_snapshots)?;
            let Some(entry) = entry else {
                state.after_journal_revision = cursor.revision;
                state.source = None;
                dirty = true;
                continue;
            };
            let entry_digest = digest(&(
                "legacyJournalEntryV1",
                entry.identity.project_id,
                entry.identity.conversation_id,
                entry.identity.turn_id,
                entry.identity.originating_request_id,
                &entry.identity.provider,
                &entry.kind,
                entry.sequence,
                &entry.text,
            ))?;
            let command_id = deterministic_id("command", &entry_digest);
            let event_id = deterministic_id("event", &entry_digest);
            let conversation = entry.identity.conversation_id;
            let project = entry.identity.project_id;
            let lifecycle =
                crate::project_lifecycle::project_lifecycle_snapshot(&self.store, project)?;
            match lifecycle.state {
                crate::project_lifecycle::ProjectLifecycleState::Deleting => {
                    return Err(Error::Permission(
                        "Historical recovery is paused while project deletion is pending.".into(),
                    ));
                }
                crate::project_lifecycle::ProjectLifecycleState::Deleted => {
                    // No historical text/raw or reconstructed turn is persisted.
                    // Commit omission plus cursor against the exact tombstone.
                    let omitted = NewEvent::new(
                        project.to_string(),
                        "projectHistoryOmitted",
                        json!({
                            "format":1, "projectId":project, "lifecycleGeneration":lifecycle.generation,
                            "reason":"projectDeleted", "sourceCommandId":cursor.command_id,
                            "sourceRevision":cursor.revision, "conversationIndex":cursor.conversation,
                            "turnIndex":cursor.turn, "entryIndex":cursor.entry - 1,
                        }),
                    );
                    state.deleted_project_snapshot_entries += 1;
                    save_state_with_omission(
                        self,
                        session,
                        &mut state,
                        Some((omitted, lifecycle.projection_guard)),
                    )?;
                    dirty = false;
                    continue;
                }
                crate::project_lifecycle::ProjectLifecycleState::Active => {}
            }
            // The original receipt and typed entry digest establish coalescing;
            // neither a matching UUID nor a newer projection alone suffices.
            if let Some(original) = self
                .store
                .load_command_evidence(&head_key(conversation), &command_key(command_id))
                .map_err(persist)?
            {
                let batch = decode_batch(&self.store, original, project, conversation)?;
                let same = batch.events.len() == 1
                    && matches!(&batch.events[0].data, ChatEvidenceData::HistoricalSnapshot { source, .. } if source.entry_sha256 == entry_digest);
                if !same {
                    return Err(invalid(
                        "Historical observation identity already names different evidence.",
                    ));
                }
                state.repeated_snapshots += 1;
                dirty = true;
                continue;
            }
            let source = JournalEvidenceSource {
                projection_key: JOURNAL.into(),
                command_id: cursor.command_id.clone(),
                revision: cursor.revision,
                snapshot_sha256: cursor.snapshot_sha256.clone(),
                entry_sha256: entry_digest,
                conversation_index: cursor.conversation,
                turn_index: cursor.turn,
                entry_index: cursor.entry - 1,
                legacy_event_sequence: entry.sequence,
                omissions: entry.omissions,
            };
            let expected_revision = self
                .store
                .load_projection(&head_key(conversation))
                .map_err(persist)?
                .map_or(0, |head| head.revision);
            let request = AppendChatEvidence {
                command_id, expected_revision, identity: entry.identity,
                observations: vec![ChatObservationInput { event_id, source_event_id: None, data: ChatEvidenceData::HistoricalSnapshot { source, entry_kind: entry.kind, text: entry.text }, normalized_pre_redacted: false, raw: RawChatEvidenceInput::Unavailable { reason: "Original journal retained a bounded normalized view, not raw provider protocol bytes.".into() } }],
            };
            state.recovered_observations += 1;
            let previous = state.revision;
            state.revision += 1;
            self.append_chat_evidence_with_checkpoint(
                session,
                blobs,
                &request,
                Some(ProjectionUpdate {
                    key: STATE.into(),
                    expected_revision: previous,
                    value: json!(state),
                }),
            )?;
            dirty = false;
        }
        if dirty {
            save_state(self, session, &mut state)?;
        }
        read_state(self)?.ok_or_else(|| invalid("Backfill progress was not retained."))
    }
}

fn initial_state(service: &CoordinatorService) -> Result<ChatBackfillProgress> {
    let _gate = service.store.dispatch_guard().map_err(persist)?;
    let page = service
        .store
        .command_ids_page(JOURNAL, None, None, 1)
        .map_err(persist)?;
    let through = page.through_revision.unwrap_or(0);
    if let Some(head) = service.store.load_projection(JOURNAL).map_err(persist)? {
        let command = service.store.latest_command_id(JOURNAL).map_err(persist)?.ok_or_else(|| invalid("Current journal has no original immutable response; source reconciliation is required."))?;
        let original = service
            .store
            .load_command_evidence(JOURNAL, &command)
            .map_err(persist)?
            .ok_or_else(|| invalid("Original journal response is unavailable."))?;
        if original.result.revision != head.revision
            || original.result.revision != through
            || original.projection != head.value
        {
            return Err(invalid("Current journal differs from its immutable response; source reconciliation is required."));
        }
    }
    Ok(ChatBackfillProgress {
        format: 1,
        revision: 0,
        through_journal_revision: through,
        after_journal_revision: 0,
        source: None,
        recovered_observations: 0,
        repeated_snapshots: 0,
        empty_conversation_snapshots: 0,
        unrepresented_journal_revisions: 0,
        deleted_project_snapshot_entries: 0,
        complete: through == 0,
        execution_available: false,
    })
}
fn read_state(service: &CoordinatorService) -> Result<Option<ChatBackfillProgress>> {
    service
        .store
        .load_projection(STATE)
        .map_err(persist)?
        .map(|head| {
            let state: ChatBackfillProgress =
                serde_json::from_value(head.value).map_err(persist)?;
            if state.format != 1
                || state.revision != head.revision
                || state.after_journal_revision > state.through_journal_revision
                || state.execution_available
                || state.source.as_ref().is_some_and(|source| {
                    source.revision <= state.after_journal_revision
                        || source.revision > state.through_journal_revision
                })
            {
                return Err(invalid("Backfill cursor is inconsistent."));
            }
            Ok(state)
        })
        .transpose()
}
fn save_state(
    service: &CoordinatorService,
    session: &CoreSession,
    state: &mut ChatBackfillProgress,
) -> Result<()> {
    save_state_with_omission(service, session, state, None)
}

fn save_state_with_omission(
    service: &CoordinatorService,
    session: &CoreSession,
    state: &mut ChatBackfillProgress,
    omission: Option<(NewEvent, ProjectionGuard)>,
) -> Result<()> {
    let gate = service.store.dispatch_guard().map_err(persist)?;
    let core = working_copy::check_session(service, session)?;
    let previous = state.revision;
    state.revision += 1;
    let attribution = InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    };
    let mut guards = vec![ProjectionGuard {
        key: crate::execution::KEY.into(),
        expected_revision: core,
    }];
    let mut events = Vec::new();
    if let Some((event, guard)) = omission {
        guards.push(guard);
        events.push(event);
    }
    // Cursor and omission audits contain only maintenance metadata and remain
    // application-owned after deletion; no project content is reintroduced.
    let event_inventory = vec![attribution.clone(); events.len()];
    service
        .store
        .commit_with_inventory_with_dispatch(
            &gate,
            STATE,
            previous,
            &format!("chat-backfill-cursor:{}:{}", state.revision, digest(state)?),
            &json!(state),
            &events,
            &[],
            &guards,
            &CommitInventory {
                primary: attribution.clone(),
                companions: Default::default(),
                command: attribution,
                events: event_inventory,
            },
        )
        .map_err(persist)?;
    Ok(())
}

fn next_entry(
    snapshot: &Value,
    cursor: &mut SourceCursor,
    empty: &mut u64,
) -> Result<Option<Entry>> {
    let conversations = array(snapshot, "conversations")?;
    loop {
        if cursor.conversation == conversations.len() {
            return Ok(None);
        }
        let conversation = conversations
            .get(cursor.conversation)
            .ok_or_else(|| invalid("Historical conversation cursor is invalid."))?;
        // Even an empty imported view must carry known project/conversation
        // ownership before its source position can be passed as inspected.
        let project_id = id(conversation, "projectId")?;
        let conversation_id = id(conversation, "id")?;
        let turns = array(conversation, "turns")?;
        if cursor.turn == turns.len() {
            if turns.is_empty() {
                *empty += 1;
            }
            cursor.conversation += 1;
            cursor.turn = 0;
            cursor.entry = 0;
            continue;
        }
        let turn = turns
            .get(cursor.turn)
            .ok_or_else(|| invalid("Historical turn cursor is invalid."))?;
        let events = array(turn, "events")?;
        if cursor.entry == events.len() + 2 {
            cursor.turn += 1;
            cursor.entry = 0;
            continue;
        }
        let provider = match conversation.get("provider").and_then(Value::as_str) {
            None | Some("codex") => Provider::Codex,
            Some("claude") => Provider::Claude,
            _ => return Err(invalid("Historical provider is unsupported.")),
        };
        let identity = ChatEvidenceIdentity {
            project_id,
            conversation_id,
            turn_id: id(turn, "id")?,
            originating_request_id: id(turn, "commandId")?,
            run_id: None,
            provider,
            // A conversation's later native session cannot be attributed to an
            // earlier turn. Transport identity remains explicitly unavailable.
            native_session_id: None,
            account_binding: None,
            runtime_version: None,
            runtime_fingerprint: None,
            admission_id: None,
            requested_model: optional_text(
                turn.get("requestedSettings")
                    .and_then(|settings| settings.get("model")),
            )?,
            requested_effort: optional_text(
                turn.get("requestedSettings")
                    .and_then(|settings| settings.get("effort")),
            )?,
            effective_model: optional_text(turn.get("effectiveModel"))?,
            effective_effort: optional_text(turn.get("effectiveEffort"))?,
        };
        let (kind, text, sequence) = match cursor.entry {
            0 => ("userMessage".into(), text(turn, "prompt")?.into(), None),
            1 => ("turnState".into(), serde_json::to_string(&json!({"phase":turn.get("phase"),"error":turn.get("error"),"usage":turn.get("usage"),"requestedSettings":turn.get("requestedSettings"),"launchSettings":turn.get("launchSettings"),"effectiveModel":turn.get("effectiveModel"),"effectiveEffort":turn.get("effectiveEffort")})).map_err(persist)?, None),
            index => {
                let event = events.get(index - 2).ok_or_else(|| invalid("Historical event cursor is invalid."))?;
                let sequence = event.get("sequence").and_then(Value::as_u64).filter(|value| *value > 0).ok_or_else(|| invalid("Historical event sequence is invalid."))?;
                (text(event, "kind")?.into(), text(event, "text")?.into(), Some(sequence))
            }
        };
        let mut omissions = vec!["Raw provider protocol was not present in the original journal.".into(), "The original view was bounded; unavailable earlier entries and full text are not reconstructed.".into(), "Provider/account/runtime binding for this earlier observation is unverified.".into(), "Other journal collections and empty imported-history conversations remain in their original records.".into()];
        if conversation.get("provider").is_none() {
            omissions
                .push("Provider field was absent; the legacy schema default was Codex.".into());
        }
        if events
            .first()
            .and_then(|event| event.get("sequence"))
            .and_then(Value::as_u64)
            .is_some_and(|sequence| sequence > 1)
        {
            omissions.push("This snapshot starts after earlier view events; other original snapshots may retain them.".into());
        }
        cursor.entry += 1;
        return Ok(Some(Entry {
            identity,
            kind,
            text,
            sequence,
            omissions,
        }));
    }
}
fn array<'a>(value: &'a Value, field: &str) -> Result<&'a Vec<Value>> {
    value
        .get(field)
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("Historical journal shape is unsupported."))
}
fn text<'a>(value: &'a Value, field: &str) -> Result<&'a str> {
    value
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("Historical journal text is unavailable."))
}
fn id(value: &Value, field: &str) -> Result<Uuid> {
    let id = Uuid::parse_str(text(value, field)?)
        .map_err(|_| invalid("Historical identity is invalid."))?;
    if id.is_nil() {
        return Err(invalid("Historical identity is missing."));
    }
    Ok(id)
}
fn optional_text(value: Option<&Value>) -> Result<Option<String>> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if text.len() <= 1024 => Ok(Some(text.clone())),
        _ => Err(invalid("Historical model metadata is invalid.")),
    }
}
fn deterministic_id(domain: &str, digest: &str) -> Uuid {
    let bytes = Sha256::digest(format!(
        "CodeSwitchOS/journal-backfill/v1/{domain}/{digest}"
    ));
    let mut id = [0; 16];
    id.copy_from_slice(&bytes[..16]);
    Uuid::from_bytes(id)
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persist)?)
    ))
}
fn invalid(message: &str) -> Error {
    Error::InvalidInput(message.into())
}
fn persist(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}

#[cfg(test)]
#[path = "chat_evidence_backfill_tests.rs"]
mod tests;
