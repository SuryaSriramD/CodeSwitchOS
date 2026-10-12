//! Canonical ordinary-chat observations. Durable acknowledgments and historical
//! references never authorize provider dispatch or recreate a native writer.
use crate::{
    execution::CoreSession, service::CoordinatorService, working_copy, Error, Provider, Result,
};
use codeswitch_storage::{
    redact_text, redact_value, BlobRef, BlobStore, CommitInventory, InventoryResource, NewEvent,
    ProjectionGuard,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use uuid::Uuid;

const FORMAT: u32 = 1;
const NATIVE_FORMAT: u32 = 2;
#[path = "chat_evidence_native_transport.rs"]
mod native_transport;
pub use native_transport::{
    NativeTransportCleanup, NativeTransportObservation, NativeTransportStream,
};
pub(crate) const EVENT_KIND: &str = "ordinaryChatEvidence";
const MAX_EVENTS: usize = 32;
const MAX_REQUEST_BYTES: usize = 1024 * 1024;
const MAX_PAGE_BATCHES: usize = 16;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChatEvidenceIdentity {
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub turn_id: Uuid,
    pub originating_request_id: Uuid,
    pub run_id: Option<Uuid>,
    pub provider: Provider,
    pub native_session_id: Option<String>,
    pub account_binding: Option<String>,
    pub runtime_version: Option<String>,
    pub runtime_fingerprint: Option<String>,
    pub requested_model: Option<String>,
    pub effective_model: Option<String>,
    pub requested_effort: Option<String>,
    pub effective_effort: Option<String>,
    /// References the native admission ledger; a reference cannot grant dispatch.
    pub admission_id: Option<Uuid>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ChatEvidenceData {
    /// Exact native capture facts; raw bytes are explicitly omitted. This does
    /// not establish provider success, command success or owner settlement.
    NativeTransportBatch {
        observation: NativeTransportObservation,
    },
    UserMessage {
        text: String,
    },
    AssistantMessage {
        text: String,
        complete: bool,
    },
    ProviderObservation {
        name: String,
        summary: String,
    },
    /// An observed provider protocol result, distinct from an independently run
    /// native check. Missing exit codes never imply success.
    ProviderCommandResult {
        command: String,
        output: String,
        exit_code: Option<i32>,
    },
    FileObservation {
        summary: String,
        paths: Vec<String>,
    },
    TurnStatus {
        phase: String,
        detail: Option<String>,
    },
    CheckpointReference {
        reference: String,
    },
    /// A recovered bounded UI snapshot, never a recreated raw protocol event or
    /// independent command/check result. Source bytes remain in their old receipt.
    HistoricalSnapshot {
        source: crate::chat_evidence_backfill::JournalEvidenceSource,
        entry_kind: String,
        text: String,
    },
}

/// Only trusted adapter code constructs these inputs; they are not IPC requests.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase", deny_unknown_fields)]
// Captured values preserve permitted parsed provider JSON after explicit
// credential redaction; discarded wire framing/bytes are not reconstructed.
pub enum RawChatEvidenceInput {
    Captured {
        value: Value,
        #[serde(default, skip_serializing_if = "is_false")]
        pre_redacted: bool,
    },
    Omitted {
        reason: String,
    },
    Unavailable {
        reason: String,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChatObservationInput {
    pub event_id: Uuid,
    pub source_event_id: Option<String>,
    pub data: ChatEvidenceData,
    #[serde(default, skip_serializing_if = "is_false")]
    pub normalized_pre_redacted: bool,
    pub raw: RawChatEvidenceInput,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppendChatEvidence {
    pub command_id: Uuid,
    pub expected_revision: u64,
    pub identity: ChatEvidenceIdentity,
    pub observations: Vec<ChatObservationInput>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase", deny_unknown_fields)]
pub enum RawChatEvidence {
    Captured {
        blob: BlobRef,
        redacted: bool,
        redaction_version: u32,
    },
    Omitted {
        reason: String,
    },
    Unavailable {
        reason: String,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChatEvidenceEvent {
    pub format: u32,
    pub command_id: Uuid,
    pub event_id: Uuid,
    /// Canonical append order. Historical backfill keeps original ordering in
    /// its source reference; this is not a reconstructed provider timestamp.
    pub conversation_sequence: u64,
    pub identity: ChatEvidenceIdentity,
    pub source_event_id: Option<String>,
    pub core_instance: Uuid,
    pub core_generation: u64,
    /// Application persistence time; never presented as a provider timestamp.
    pub recorded_at: String,
    pub data: ChatEvidenceData,
    pub normalized_redacted: bool,
    pub raw: RawChatEvidence,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChatEvidenceReceipt {
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub command_id: Uuid,
    pub revision: u64,
    pub first_conversation_sequence: u64,
    pub last_conversation_sequence: u64,
    pub request_digest: String,
    pub duplicate: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Head {
    format: u32,
    receipt: ChatEvidenceReceipt,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatEvidenceBatch {
    pub receipt: ChatEvidenceReceipt,
    pub events: Vec<ChatEvidenceEvent>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatEvidencePage {
    pub batches: Vec<ChatEvidenceBatch>,
    pub next_revision: Option<u64>,
    pub through_revision: Option<u64>,
    pub has_more: bool,
    pub execution_available: bool,
}

impl CoordinatorService {
    /// Append before acknowledging accepted input or showing an observation as
    /// durably retained. Caller keeps the same complete request on a lost reply.
    pub fn append_chat_evidence(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        request: &AppendChatEvidence,
    ) -> Result<ChatEvidenceReceipt> {
        self.append_chat_evidence_with_checkpoint(session, blobs, request, None)
    }

    pub(crate) fn append_chat_evidence_with_checkpoint(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        request: &AppendChatEvidence,
        checkpoint: Option<codeswitch_storage::ProjectionUpdate>,
    ) -> Result<ChatEvidenceReceipt> {
        self.append_chat_evidence_internal(session, blobs, request, checkpoint, false)
    }

    fn append_chat_evidence_internal(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        request: &AppendChatEvidence,
        checkpoint: Option<codeswitch_storage::ProjectionUpdate>,
        native: bool,
    ) -> Result<ChatEvidenceReceipt> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.append_chat_evidence_with_dispatch(&gate, session, blobs, request, checkpoint, native)
    }
    fn append_chat_evidence_with_dispatch(
        &self,
        gate: &codeswitch_storage::DispatchGuard<'_>,
        session: &CoreSession,
        blobs: &BlobStore,
        request: &AppendChatEvidence,
        checkpoint: Option<codeswitch_storage::ProjectionUpdate>,
        native: bool,
    ) -> Result<ChatEvidenceReceipt> {
        validate_request(request)?;
        let contains_native = request
            .observations
            .iter()
            .any(|o| matches!(o.data, ChatEvidenceData::NativeTransportBatch { .. }));
        if native != contains_native
            || (native && (checkpoint.is_some() || request.observations.len() != 1))
        {
            return Err(invalid(
                "Native transport evidence requires its retained original output batch.",
            ));
        }
        let format = if native { NATIVE_FORMAT } else { FORMAT };
        if request.observations.iter().any(|observation| {
            matches!(
                observation.data,
                ChatEvidenceData::HistoricalSnapshot { .. }
            )
        }) && checkpoint.is_none()
        {
            return Err(invalid(
                "Historical snapshots require the authenticated backfill path.",
            ));
        }
        if checkpoint
            .as_ref()
            .is_some_and(|update| update.key != "ordinary-chat.journal-backfill.v1")
            || checkpoint.is_some()
                && request.observations.iter().any(|observation| {
                    !matches!(
                        observation.data,
                        ChatEvidenceData::HistoricalSnapshot { .. }
                    )
                })
        {
            return Err(invalid(
                "Backfill checkpoints require only historical journal evidence.",
            ));
        }
        let request_digest = digest(request)?;
        let key = head_key(request.identity.conversation_id);
        let command = command_key(request.command_id);
        let core_revision = working_copy::check_session(self, session)?;
        let lifecycle = crate::project_lifecycle::active_project_fence(
            &self.store,
            request.identity.project_id,
        )?;
        if let Some(original) = self
            .store
            .load_command_evidence(&key, &command)
            .map_err(persist)?
        {
            let mut batch = decode_batch(
                &self.store,
                original,
                request.identity.project_id,
                request.identity.conversation_id,
            )?;
            if batch.receipt.command_id != request.command_id
                || batch.receipt.request_digest != request_digest
            {
                return Err(invalid(
                    "This evidence command already names different input.",
                ));
            }
            batch.receipt.duplicate = true;
            return Ok(batch.receipt);
        }
        let catalog = self.project_catalog(session)?;
        if !catalog
            .projects
            .iter()
            .any(|project| project.id == request.identity.project_id.to_string())
            && checkpoint.is_none()
        {
            return Err(invalid("The evidence project is not registered."));
        }
        let current = if native {
            Some(self.store.read_native_namespace_current_with_dispatch(gate, codeswitch_storage::NativeNamespaceSelection::CanonicalChatEvidence { project: request.identity.project_id, conversation: request.identity.conversation_id }).map_err(persist)?.ok_or_else(|| invalid("The original canonical evidence head is unavailable; it cannot be initialized from absence."))?)
        } else {
            self.store.load_projection(&key).map_err(persist)?
        };
        let (revision, last_sequence) = match current {
            None => (0, 0),
            Some(projection) => {
                let head: Head = serde_json::from_value(projection.value).map_err(persist)?;
                validate_head(
                    &head,
                    request.identity.project_id,
                    request.identity.conversation_id,
                )?;
                if head.receipt.revision != projection.revision {
                    return Err(invalid("Conversation evidence head changed."));
                }
                (projection.revision, head.receipt.last_conversation_sequence)
            }
        };
        if revision != request.expected_revision {
            return Err(Error::StaleRevision {
                expected: request.expected_revision,
                actual: revision,
            });
        }
        let receipt = ChatEvidenceReceipt {
            project_id: request.identity.project_id,
            conversation_id: request.identity.conversation_id,
            command_id: request.command_id,
            revision: revision.checked_add(1).ok_or_else(exhausted)?,
            first_conversation_sequence: last_sequence.checked_add(1).ok_or_else(exhausted)?,
            last_conversation_sequence: last_sequence
                .checked_add(request.observations.len() as u64)
                .ok_or_else(exhausted)?,
            request_digest,
            duplicate: false,
        };
        let mut events = Vec::new();
        let mut inventory = CommitInventory::project(
            &request.identity.project_id.to_string(),
            request.observations.len(),
        );
        if native {
            // Only non-content counts/digests/identity survive redaction. This
            // application provenance keeps the format activation recoverable.
            inventory.primary.ownership.application = true;
            inventory.command.ownership.application = true;
            inventory.events[0].ownership.application = true;
        }
        for (offset, observation) in request.observations.iter().enumerate() {
            let raw = match &observation.raw {
                RawChatEvidenceInput::Captured {
                    value,
                    pre_redacted,
                } => {
                    let sanitized = redact_value(value);
                    let blob = blobs
                        .put(&serde_json::to_vec(&sanitized).map_err(persist)?)
                        .map_err(persist)?;
                    let resource = InventoryResource::blob(&blob);
                    inventory.command.resources.push(resource.clone());
                    inventory.events[offset].resources.push(resource);
                    RawChatEvidence::Captured {
                        blob,
                        redacted: *pre_redacted || sanitized != *value,
                        redaction_version: 1,
                    }
                }
                RawChatEvidenceInput::Omitted { reason } => RawChatEvidence::Omitted {
                    reason: redact_text(reason),
                },
                RawChatEvidenceInput::Unavailable { reason } => RawChatEvidence::Unavailable {
                    reason: redact_text(reason),
                },
            };
            let normalized = serde_json::to_value(&observation.data).map_err(persist)?;
            let sanitized = redact_value(&normalized);
            let event = ChatEvidenceEvent {
                format,
                command_id: request.command_id,
                event_id: observation.event_id,
                conversation_sequence: receipt.first_conversation_sequence + offset as u64,
                identity: request.identity.clone(),
                source_event_id: observation.source_event_id.clone(),
                core_instance: session.instance(),
                core_generation: session.generation(),
                recorded_at: chrono::Utc::now().to_rfc3339(),
                data: serde_json::from_value(sanitized.clone()).map_err(persist)?,
                normalized_redacted: observation.normalized_pre_redacted || sanitized != normalized,
                raw,
            };
            events.push(NewEvent::new(
                request.identity.project_id.to_string(),
                EVENT_KIND,
                serde_json::to_value(event).map_err(persist)?,
            ));
        }
        // Receipts retain the exact raw references reachable through their event
        // ranges; the bounded head itself contains no raw content references.
        inventory
            .command
            .resources
            .sort_by(|a, b| a.identity.cmp(&b.identity));
        inventory
            .command
            .resources
            .dedup_by(|a, b| a.identity == b.identity);
        let updates: Vec<_> = checkpoint.into_iter().collect();
        for update in &updates {
            inventory.companions.insert(
                update.key.clone(),
                codeswitch_storage::InventoryAttribution {
                    ownership: codeswitch_storage::InventoryOwnership {
                        application: true,
                        projects: vec![],
                    },
                    resources: vec![],
                },
            );
        }
        let head = serde_json::to_value(Head {
            format,
            receipt: receipt.clone(),
        })
        .map_err(persist)?;
        let guards = [
            ProjectionGuard {
                key: crate::execution::KEY.into(),
                expected_revision: core_revision,
            },
            lifecycle.projection_guard,
        ];
        if native {
            self.store
                .commit_native_transport_evidence_with_dispatch(
                    gate, &key, revision, &command, &head, &events, &guards, &inventory,
                )
                .map_err(persist)?;
        } else {
            self.store
                .commit_with_inventory_with_dispatch(
                    gate, &key, revision, &command, &head, &events, &updates, &guards, &inventory,
                )
                .map_err(persist)?;
        }
        Ok(receipt)
    }

    /// Reconcile the original local persistence acknowledgment before rebasing
    /// a stale head revision. This returns metadata, never a dispatch grant.
    pub fn chat_evidence_receipt(
        &self,
        session: &CoreSession,
        project_id: Uuid,
        conversation_id: Uuid,
        command_id: Uuid,
    ) -> Result<Option<ChatEvidenceReceipt>> {
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        working_copy::check_session(self, session)?;
        crate::project_lifecycle::active_project_fence(&self.store, project_id)?;
        self.store
            .load_command_evidence(&head_key(conversation_id), &command_key(command_id))
            .map_err(persist)?
            .map(|original| {
                decode_batch(&self.store, original, project_id, conversation_id)
                    .map(|batch| batch.receipt)
            })
            .transpose()
    }

    pub fn chat_evidence_revision(
        &self,
        session: &CoreSession,
        project_id: Uuid,
        conversation_id: Uuid,
    ) -> Result<u64> {
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        working_copy::check_session(self, session)?;
        crate::project_lifecycle::active_project_fence(&self.store, project_id)?;
        match self
            .store
            .load_projection(&head_key(conversation_id))
            .map_err(persist)?
        {
            None => Ok(0),
            Some(projection) => {
                let head: Head = serde_json::from_value(projection.value).map_err(persist)?;
                validate_head(&head, project_id, conversation_id)?;
                if head.receipt.revision != projection.revision {
                    return Err(invalid("Conversation evidence head changed."));
                }
                Ok(projection.revision)
            }
        }
    }

    /// Read exact retained redacted provider JSON only through its authenticated
    /// original event reference. A caller-supplied blob hash grants no access.
    pub fn read_chat_raw_evidence(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        project_id: Uuid,
        conversation_id: Uuid,
        command_id: Uuid,
        event_id: Uuid,
    ) -> Result<Value> {
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        working_copy::check_session(self, session)?;
        crate::project_lifecycle::active_project_fence(&self.store, project_id)?;
        let original = self
            .store
            .load_command_evidence(&head_key(conversation_id), &command_key(command_id))
            .map_err(persist)?
            .ok_or_else(|| invalid("Original conversation evidence is unavailable."))?;
        let batch = decode_batch(&self.store, original, project_id, conversation_id)?;
        let event = batch
            .events
            .iter()
            .find(|event| event.event_id == event_id)
            .ok_or_else(|| invalid("Original conversation event is unavailable."))?;
        let RawChatEvidence::Captured { blob, .. } = &event.raw else {
            return Err(invalid(
                "Raw provider evidence was not retained for this event.",
            ));
        };
        serde_json::from_slice(&blobs.get(blob).map_err(persist)?).map_err(persist)
    }

    /// Page original immutable append batches, rather than a bounded UI journal.
    /// The cursor is a conversation receipt revision, not a global event offset.
    pub fn read_chat_evidence(
        &self,
        session: &CoreSession,
        project_id: Uuid,
        conversation_id: Uuid,
        after_revision: Option<u64>,
        through_revision: Option<u64>,
        limit: usize,
    ) -> Result<ChatEvidencePage> {
        if project_id.is_nil()
            || conversation_id.is_nil()
            || !(1..=MAX_PAGE_BATCHES).contains(&limit)
        {
            return Err(invalid(
                "Choose between one and 16 conversation evidence batches.",
            ));
        }
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        working_copy::check_session(self, session)?;
        crate::project_lifecycle::active_project_fence(&self.store, project_id)?;
        let key = head_key(conversation_id);
        if let Some(projection) = self.store.load_projection(&key).map_err(persist)? {
            let head: Head = serde_json::from_value(projection.value).map_err(persist)?;
            validate_head(&head, project_id, conversation_id)?;
            if head.receipt.revision != projection.revision {
                return Err(invalid("Conversation evidence head changed."));
            }
        }
        let page = self
            .store
            .command_ids_page(&key, after_revision, through_revision, limit)
            .map_err(persist)?;
        let mut batches = Vec::new();
        let mut next_revision = after_revision;
        for entry in page.entries {
            let original = self
                .store
                .load_command_evidence(&key, &entry.command_id)
                .map_err(persist)?
                .ok_or_else(|| invalid("Original conversation evidence is unavailable."))?;
            let batch = decode_batch(&self.store, original, project_id, conversation_id)?;
            if batch.receipt.revision != entry.revision
                || command_key(batch.receipt.command_id) != entry.command_id
            {
                return Err(invalid("Conversation evidence identity is inconsistent."));
            }
            next_revision = Some(entry.revision);
            batches.push(batch);
        }
        Ok(ChatEvidencePage {
            batches,
            next_revision,
            through_revision: page.through_revision,
            has_more: page.has_more,
            execution_available: false,
        })
    }
}

pub(crate) fn decode_batch(
    store: &codeswitch_storage::Store,
    original: codeswitch_storage::CommandEvidence,
    project: Uuid,
    conversation: Uuid,
) -> Result<ChatEvidenceBatch> {
    let head: Head = serde_json::from_value(original.projection.clone()).map_err(persist)?;
    if head.format == NATIVE_FORMAT {
        store
            .authenticate_native_transport_evidence(
                &head_key(conversation),
                &command_key(head.receipt.command_id),
                &codeswitch_storage::Projection {
                    revision: original.result.revision,
                    value: original.projection.clone(),
                },
            )
            .map_err(persist)?;
    }
    validate_head(&head, project, conversation)?;
    let receipt = head.receipt;
    if receipt.revision != original.result.revision
        || original.events.len() as u64
            != receipt.last_conversation_sequence - receipt.first_conversation_sequence + 1
    {
        return Err(invalid("Conversation evidence range is inconsistent."));
    }
    let mut events = Vec::new();
    for (offset, row) in original.events.into_iter().enumerate() {
        if row.project_id != project.to_string() || row.kind != EVENT_KIND {
            return Err(invalid("Conversation evidence source is inconsistent."));
        }
        let event: ChatEvidenceEvent = serde_json::from_value(row.payload).map_err(persist)?;
        if event.format != head.format
            || !matches!(event.format, FORMAT | NATIVE_FORMAT)
            || event.command_id != receipt.command_id
            || event.identity.project_id != project
            || event.identity.conversation_id != conversation
            || event.conversation_sequence != receipt.first_conversation_sequence + offset as u64
        {
            return Err(invalid("Conversation evidence identity is inconsistent."));
        }
        // Persisted shape/UUIDs are not ownership authority. Authenticate actual
        // immutable row bytes and their original attribution before any page,
        // raw read, duplicate acknowledgment, or recovery can expose this batch.
        let mut expected_ownership =
            codeswitch_storage::InventoryOwnership::project(project.to_string());
        if let ChatEvidenceData::NativeTransportBatch { observation } = &event.data {
            observation.validate()?;
            if event.format != NATIVE_FORMAT
                || !matches!(event.raw, RawChatEvidence::Omitted { .. })
            {
                return Err(invalid("Native transport evidence format is inconsistent."));
            }
            expected_ownership.application = true;
        } else if event.format != FORMAT {
            return Err(invalid("Provider evidence format is inconsistent."));
        }
        if store.event_ownership(row.sequence).map_err(persist)? != Some(expected_ownership) {
            return Err(invalid(
                "Conversation evidence event ownership is inconsistent.",
            ));
        }
        events.push(event);
    }
    Ok(ChatEvidenceBatch { receipt, events })
}
fn validate_head(head: &Head, project: Uuid, conversation: Uuid) -> Result<()> {
    let r = &head.receipt;
    if !matches!(head.format, FORMAT | NATIVE_FORMAT)
        || r.project_id != project
        || r.conversation_id != conversation
        || r.command_id.is_nil()
        || r.revision == 0
        || r.duplicate
        || r.first_conversation_sequence == 0
        || r.last_conversation_sequence < r.first_conversation_sequence
        || r.last_conversation_sequence - r.first_conversation_sequence >= MAX_EVENTS as u64
        || r.request_digest.len() != 64
        || !r
            .request_digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(invalid("Conversation evidence receipt is inconsistent."));
    }
    Ok(())
}
pub(crate) fn validate_request(request: &AppendChatEvidence) -> Result<()> {
    let identity = &request.identity;
    if request.command_id.is_nil()
        || [
            identity.project_id,
            identity.conversation_id,
            identity.turn_id,
            identity.originating_request_id,
        ]
        .iter()
        .any(Uuid::is_nil)
        || identity.run_id.is_some_and(|id| id.is_nil())
        || identity.admission_id.is_some_and(|id| id.is_nil())
        || request.expected_revision >= i64::MAX as u64
        || request.observations.is_empty()
        || request.observations.len() > MAX_EVENTS
        || serde_json::to_vec(request).map_err(persist)?.len() > MAX_REQUEST_BYTES
    {
        return Err(invalid(
            "Conversation evidence input exceeds its supported bounds.",
        ));
    }
    let identity_bytes = serde_json::to_vec(identity).map_err(persist)?;
    if identity_bytes.len() > 8192 {
        return Err(invalid(
            "Conversation provenance exceeds its supported bounds.",
        ));
    }
    codeswitch_storage::screen_bytes(&identity_bytes).map_err(persist)?;
    let mut ids = BTreeSet::new();
    for observation in &request.observations {
        if let ChatEvidenceData::NativeTransportBatch {
            observation: native,
        } = &observation.data
        {
            native.validate()?;
            if !matches!(observation.raw, RawChatEvidenceInput::Omitted { .. }) {
                return Err(invalid(
                    "Native transport content must be explicitly omitted.",
                ));
            }
        }
        if matches!(
            observation.data,
            ChatEvidenceData::HistoricalSnapshot { .. }
        ) && !matches!(observation.raw, RawChatEvidenceInput::Unavailable { .. })
        {
            return Err(invalid(
                "Historical journal snapshots cannot claim captured protocol evidence.",
            ));
        }
        if observation
            .source_event_id
            .as_ref()
            .is_some_and(|id| id.is_empty() || id.len() > 1024)
        {
            return Err(invalid(
                "Provider event identity exceeds its supported bounds.",
            ));
        }
        if observation.event_id.is_nil() || !ids.insert(observation.event_id) {
            return Err(invalid(
                "Conversation evidence event identities must be distinct.",
            ));
        }
        match &observation.raw {
            RawChatEvidenceInput::Omitted { reason }
            | RawChatEvidenceInput::Unavailable { reason }
                if reason.trim().is_empty() || reason.len() > 1024 =>
            {
                return Err(invalid("Unavailable evidence needs a bounded reason."))
            }
            _ => {}
        }
    }
    Ok(())
}
pub(crate) fn head_key(conversation: Uuid) -> String {
    format!("ordinary-chat.evidence.v1:{conversation}")
}
pub(crate) fn command_key(command: Uuid) -> String {
    format!("ordinary-chat.evidence:{command}")
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persist)?)
    ))
}
fn is_false(value: &bool) -> bool {
    !value
}
fn exhausted() -> Error {
    invalid("Conversation evidence revision exhausted.")
}
fn invalid(message: &str) -> Error {
    Error::InvalidInput(message.into())
}
fn persist(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}

#[cfg(test)]
#[path = "chat_evidence_tests.rs"]
mod tests;
