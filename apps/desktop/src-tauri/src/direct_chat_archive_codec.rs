//! Native history interpretation using the desktop's actual DTOs. Canonical
//! source bytes remain separate from serde's legacy defaults. No decoded value
//! is an admission, settlement, parent-run proof, or migration activation.
// Write adapters remain gated; the activated read-only status route is wired.
#![allow(dead_code)]
use super::*;
use codeswitch_storage::{
    ordinary_archive::{
        ArchiveConversationView, ArchiveDomainKind, ArchiveLatestTurnView, ArchiveMigrationItem,
        ArchiveMigrationItemKind as ItemKind, ArchiveMigrationItemLocator as Locator, ArchivePhase,
        ArchiveProvider, ArchiveTurnView, RequestIdentity,
    },
    DispatchGuard, Store,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[cfg(test)]
#[path = "direct_chat_archive_joined_tests.rs"]
mod joined_tests;
#[cfg(test)]
#[path = "direct_chat_archive_preparation_tests.rs"]
mod preparation_tests;
#[cfg(test)]
#[path = "direct_chat_archive_store_fixture.rs"]
mod store_fixture;

#[path = "direct_chat_archive_identity_migration.rs"]
pub(super) mod identity_migration;

#[path = "direct_chat_archive_append.rs"]
pub(super) mod append;
#[path = "direct_chat_archive_catalogue.rs"]
pub(super) mod catalogue;
#[path = "direct_chat_archive_controls.rs"]
pub(super) mod controls;
#[path = "direct_chat_archive_domains.rs"]
mod domains;
#[path = "direct_chat_archive_effects.rs"]
pub(super) mod effects;
#[path = "direct_chat_archive_evaluation.rs"]
pub(super) mod evaluation;
#[path = "direct_chat_archive_mutation.rs"]
pub(super) mod mutation;
#[path = "direct_chat_archive_output.rs"]
pub(super) mod output;
#[path = "direct_chat_archive_output_codec.rs"]
pub(super) mod output_codec;
#[path = "direct_chat_archive_pending.rs"]
pub(super) mod pending;
#[path = "direct_chat_archive_projection.rs"]
pub(super) mod projection;
#[path = "direct_chat_archive_replay.rs"]
pub(super) mod replay;
#[path = "direct_chat_archive_runtime.rs"]
pub(super) mod runtime;
#[path = "direct_chat_archive_send.rs"]
pub(super) mod send;
#[path = "direct_chat_archive_status.rs"]
pub(super) mod status;
#[path = "direct_chat_archive_submit_recovery.rs"]
pub(super) mod submit_recovery;
#[cfg(test)]
#[path = "direct_chat_archive_codec_tests.rs"]
mod tests;
#[path = "direct_chat_archive_update.rs"]
pub(super) mod update;
#[path = "direct_chat_archive_wire.rs"]
pub(super) mod wire;
#[path = "direct_chat_archive_working_set.rs"]
pub(super) mod working_set;

const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;
const INVALID: &str = "Historical conversation content requires reconciliation";
fn invalid<T>() -> Result<T> {
    Err(INVALID.into())
}
fn checked(condition: bool) -> Result<()> {
    if condition {
        Ok(())
    } else {
        invalid()
    }
}
fn canonical(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), canonical(value)))
                .collect::<BTreeMap<_, _>>()
                .into_iter()
                .collect(),
        ),
        Value::Array(values) => Value::Array(values.iter().map(canonical).collect()),
        value => value.clone(),
    }
}
fn bytes(value: &Value) -> Result<Vec<u8>> {
    serde_json::to_vec(&canonical(value)).map_err(|_| INVALID.into())
}
fn source_value(body: &[u8]) -> Result<Value> {
    checked(!body.is_empty() && body.len() <= MAX_BODY_BYTES)?;
    let value: Value = serde_json::from_slice(body).map_err(|_| INVALID)?;
    // This also rejects duplicate object members, whitespace and alternate
    // encodings before any normalized DTO can be mistaken for original bytes.
    checked(value.is_object() && bytes(&value)? == body)?;
    Ok(value)
}
fn decode<T: DeserializeOwned>(value: &Value) -> Result<T> {
    serde_json::from_value(value.clone()).map_err(|_| INVALID.into())
}
fn uuid(text: &str) -> Result<Uuid> {
    let id = Uuid::parse_str(text).map_err(|_| INVALID)?;
    checked(!id.is_nil() && id.to_string() == text)?;
    Ok(id)
}
fn id(value: &Value, key: &str) -> Result<Uuid> {
    uuid(value.get(key).and_then(Value::as_str).ok_or(INVALID)?)
}
fn digest(value: &str) -> Result<()> {
    checked(
        value.len() == 64
            && value
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
    )
}
fn binding(
    value: &codeswitch_orchestrator::working_copy::WorkingCopyBinding,
    project: Uuid,
) -> Result<()> {
    checked(
        value.project_id == project
            && !project.is_nil()
            && !value.working_copy_id.is_empty()
            && !value.root_generation.is_empty(),
    )
}
fn archive_provider(value: ChatProvider) -> ArchiveProvider {
    match value {
        ChatProvider::Codex => ArchiveProvider::Codex,
        ChatProvider::Claude => ArchiveProvider::Claude,
    }
}
fn archive_phase(value: &Phase) -> ArchivePhase {
    match value {
        Phase::Queued => ArchivePhase::Queued,
        Phase::Preparing => ArchivePhase::Preparing,
        Phase::Running => ArchivePhase::Running,
        Phase::Completed => ArchivePhase::Completed,
        Phase::Failed => ArchivePhase::Failed,
        Phase::Stopping => ArchivePhase::Stopping,
        Phase::Stopped => ArchivePhase::Stopped,
        Phase::Interrupted => ArchivePhase::Interrupted,
    }
}

/// The DTO is for interpretation only. Publishing a historical copy must use
/// original_bytes(), never serialize decoded() with newly inserted defaults.
pub(super) struct HistoricalBody<T> {
    original: Vec<u8>,
    decoded: T,
}
impl<T> HistoricalBody<T> {
    pub(super) fn original_bytes(&self) -> &[u8] {
        &self.original
    }
    pub(super) fn decoded(&self) -> &T {
        &self.decoded
    }
}
/// An explicit header wrapper: its underlying actual Conversation always has
/// zero turns. It is not a complete transcript or evidence of inactivity.
pub(super) struct ConversationHeader(Conversation);
impl ConversationHeader {
    pub(super) fn conversation_without_turns(&self) -> &Conversation {
        &self.0
    }
}
#[derive(Clone)]
pub(super) struct HeaderMetadata {
    pub title: String,
    pub provider: ArchiveProvider,
    pub updated_at: u64,
    pub phase: Option<ArchivePhase>,
}
impl HeaderMetadata {
    fn from_catalog(value: &codeswitch_storage::ordinary_archive::CatalogMetadata) -> Self {
        Self {
            title: value.title.clone(),
            provider: value.provider,
            updated_at: value.updated_at,
            phase: value.phase,
        }
    }
}
/// Header facts intentionally exclude needs_attention: the header contains no
/// pending requests. Migration must resolve that separately from the exact last
/// turn; no false/default attention state is supplied by this codec.
#[derive(Clone)]
pub(super) struct HeaderFacts {
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub metadata: HeaderMetadata,
    pub first_turn: Option<RequestIdentity>,
    pub last_turn_ordinal: u64,
    pub closed_through_ordinal: u64,
}
impl HeaderFacts {
    fn validate(&self) -> Result<()> {
        checked(!self.project_id.is_nil() && !self.conversation_id.is_nil())?;
        checked(self.metadata.title.len() <= 1024 && self.metadata.updated_at <= i64::MAX as u64)?;
        checked(
            self.last_turn_ordinal <= i64::MAX as u64
                && self.closed_through_ordinal <= self.last_turn_ordinal
                && self.first_turn.is_none() == (self.last_turn_ordinal == 0)
                && self.metadata.phase.is_none() == (self.last_turn_ordinal == 0),
        )?;
        if let Some(first) = &self.first_turn {
            first.validate().map_err(|_| INVALID)?;
            checked(
                first.project_id == self.project_id
                    && first.conversation_id == self.conversation_id,
            )?;
        }
        Ok(())
    }
}
fn checkpoint(value: &continuation::ContinuationCheckpoint, provider: ChatProvider) -> Result<()> {
    uuid(&value.command_id)?;
    uuid(&value.source_conversation_id)?;
    if let Some(id) = &value.handoff_id {
        uuid(id)?;
    }
    digest(&value.digest)?;
    checked(value.target_provider == provider && value.source_updated_at <= i64::MAX as u64)?;
    // A historical verifiedAccount/runtime is text, never a live account bind.
    Ok(())
}
fn header_body(body: &[u8], facts: &HeaderFacts) -> Result<HistoricalBody<ConversationHeader>> {
    facts.validate()?;
    let mut value = source_value(body)?;
    let object = value.as_object_mut().ok_or(INVALID)?;
    checked(!object.contains_key("turns"))?;
    object.insert("turns".into(), Value::Array(vec![]));
    let conversation: Conversation = decode(&value)?;
    checked(
        uuid(&conversation.project_id)? == facts.project_id
            && uuid(&conversation.id)? == facts.conversation_id
            && conversation.title == facts.metadata.title
            && conversation.updated_at == facts.metadata.updated_at
            && archive_provider(conversation.provider) == facts.metadata.provider,
    )?;
    conversation.settings.validate_shape()?;
    if let Some(working_copy) = &conversation.working_copy {
        binding(working_copy, facts.project_id)?;
    }
    if let Some(session) = &conversation.native_session {
        checked(
            session.provider == conversation.provider
                && !session.id.is_empty()
                && !session.runtime_version.is_empty()
                && !session.account.is_empty(),
        )?;
        // Do not call NativeSession::validate: a historical path/account must
        // not reopen the filesystem, launch a runtime, or become a live owner.
    }
    if let Some(value) = &conversation.checkpoint {
        checkpoint(value, conversation.provider)?;
    }
    if let Some(value) = &conversation.legacy_history {
        checked(
            value.project_id == facts.project_id
                && value.conversation_id == facts.conversation_id
                && !value.team_id.is_nil()
                && !value.historical_parent_agent_id.is_nil(),
        )?;
        let mut tasks = BTreeSet::new();
        for task in &value.historical_tasks {
            checked(
                !task.task_id.is_nil()
                    && !task.agent_id.is_nil()
                    && tasks.insert(task.task_id)
                    && task
                        .depends_on
                        .iter()
                        .all(|id| !id.is_nil() && *id != task.task_id),
            )?;
        }
    }
    Ok(HistoricalBody {
        original: body.to_vec(),
        decoded: ConversationHeader(conversation),
    })
}
fn turn_body(
    body: &[u8],
    identity: &RequestIdentity,
    ordinal: u64,
    closed: bool,
) -> Result<HistoricalBody<Turn>> {
    checked((1..=i64::MAX as u64).contains(&ordinal))?;
    let decoded = exact_turn_body(body, identity)?;
    checked(decoded.decoded().phase.active() != closed)?;
    Ok(decoded)
}
pub(super) fn exact_turn_body(
    body: &[u8],
    identity: &RequestIdentity,
) -> Result<HistoricalBody<Turn>> {
    identity.validate().map_err(|_| INVALID)?;
    let turn: Turn = decode(&source_value(body)?)?;
    checked(uuid(&turn.id)? == identity.turn_id && uuid(&turn.command_id)? == identity.request_id)?;
    turn.requested_settings.validate_shape()?;
    turn.launch_settings.validate_shape()?;
    if let Some(selection) = &turn.recall {
        selection.validate().map_err(|e| e.to_string())?;
    }
    let mut requests = BTreeSet::new();
    for request in &turn.requests {
        checked(!request.id.is_empty() && requests.insert(&request.id))?;
        if let Some(command) = &request.command_id {
            uuid(command)?;
        }
    }
    if let Some(delivery) = &turn.skill_delivery {
        checked(delivery.scope_command_id == identity.request_id)?;
        digest(&delivery.instruction_sha256)?;
        checked(
            turn.selected_skill
                .as_ref()
                .is_some_and(|selected| selected == &delivery.reference),
        )?;
    }
    Ok(HistoricalBody {
        original: body.to_vec(),
        decoded: turn,
    })
}

/// Pure content codecs for the native authenticated-read adapter. These check
/// DTO/index consistency, not authenticity of caller-constructed view structs.
pub(super) fn decode_conversation(
    view: &ArchiveConversationView,
) -> Result<HistoricalBody<ConversationHeader>> {
    view.record.validate().map_err(|_| INVALID)?;
    checked(
        view.body.len() as u64 == view.record.body.size
            && format!("{:x}", Sha256::digest(&view.body)) == view.record.body.hash,
    )?;
    header_body(
        &view.body,
        &HeaderFacts {
            project_id: view.record.project_id,
            conversation_id: view.record.conversation_id,
            metadata: HeaderMetadata::from_catalog(&view.record.catalog),
            first_turn: view.record.first_turn.clone(),
            last_turn_ordinal: view.record.last_turn_ordinal,
            closed_through_ordinal: view.record.closed_through_ordinal,
        },
    )
}
pub(super) fn decode_turn(
    view: &ArchiveTurnView,
    header: &ArchiveConversationView,
) -> Result<HistoricalBody<Turn>> {
    // Both bodies must already have come from the same authenticated native
    // view. Check the header too rather than trusting a serialized index alone.
    decode_conversation(header)?;
    view.record.validate().map_err(|_| INVALID)?;
    checked(
        view.body.len() as u64 == view.record.body.size
            && format!("{:x}", Sha256::digest(&view.body)) == view.record.body.hash,
    )?;
    let turn = turn_body(
        &view.body,
        &view.record.identity,
        view.record.ordinal,
        view.record.closed,
    )?;
    turn_in_header(
        &HeaderFacts {
            project_id: header.record.project_id,
            conversation_id: header.record.conversation_id,
            metadata: HeaderMetadata::from_catalog(&header.record.catalog),
            first_turn: header.record.first_turn.clone(),
            last_turn_ordinal: header.record.last_turn_ordinal,
            closed_through_ordinal: header.record.closed_through_ordinal,
        },
        &view.record.identity,
        view.record.ordinal,
        view.record.closed,
        &turn.decoded,
    )?;
    Ok(turn)
}
/// Latest-turn correlation belongs to the enclosing native snapshot, not each
/// turn record's independently advancing revision. Empty is content only and
/// never resolves the separately authenticated active-owner observation.
pub(super) fn decode_latest_turn(
    latest: &ArchiveLatestTurnView,
    header: &ArchiveConversationView,
) -> Result<Option<HistoricalBody<Turn>>> {
    checked(
        latest.epoch == header.epoch
            && latest.lifecycle_revision == header.lifecycle_revision
            && latest.conversation_revision == header.revision,
    )?;
    decode_conversation(header)?;
    match &latest.turn {
        Some(turn) => {
            checked(turn.record.ordinal == header.record.last_turn_ordinal)?;
            decode_turn(turn, header).map(Some)
        }
        None => {
            checked(header.record.last_turn_ordinal == 0)?;
            Ok(None)
        }
    }
}
fn turn_in_header(
    header: &HeaderFacts,
    identity: &RequestIdentity,
    ordinal: u64,
    closed: bool,
    turn: &Turn,
) -> Result<()> {
    header.validate()?;
    checked(
        identity.project_id == header.project_id
            && identity.conversation_id == header.conversation_id
            && ordinal > 0
            && ordinal <= header.last_turn_ordinal
            && (ordinal != 1 || header.first_turn.as_ref() == Some(identity))
            && (ordinal > header.closed_through_ordinal || closed)
            && (ordinal != header.last_turn_ordinal
                || header.metadata.phase == Some(archive_phase(&turn.phase))),
    )
}

pub(super) enum HistoricalDomain {
    Handoff(Box<continuation::HandoffRecord>),
    SourceSettlement(continuation::SourceSettlement),
    FailoverPolicy(continuation::PolicyRecord),
    ParallelProposal(parallel::ProposalReceipt),
}
/// These are unresolved requirements, not serializable grants. In particular,
/// observed phase/settled/accepted flags never resolve either requirement.
pub(super) enum NativeEvidenceRequired {
    ActiveOwner {
        project_id: Uuid,
        conversation_id: Uuid,
    },
    ProposalParentRun {
        project_id: Uuid,
        parent_run_id: Uuid,
    },
}
pub(super) enum DecodedItem {
    Header {
        body: Box<HistoricalBody<ConversationHeader>>,
        facts: HeaderFacts,
    },
    Turn {
        body: Box<HistoricalBody<Turn>>,
        identity: RequestIdentity,
        ordinal: u64,
        closed: bool,
    },
    Domain {
        body: HistoricalBody<HistoricalDomain>,
        project_id: Uuid,
        record_id: Uuid,
        evidence: Option<NativeEvidenceRequired>,
    },
    OwnerEvidenceRequired(NativeEvidenceRequired),
    EmptySource,
}
/// Borrows the exact sealed source handle. Neither this wrapper nor any DTO can
/// be deserialized into proof, advance a cursor, publish, or reconstruct owners.
pub(super) struct MappedHistoricalItem<'a> {
    source: &'a ArchiveMigrationItem,
    decoded: DecodedItem,
}
impl MappedHistoricalItem<'_> {
    pub(super) fn source(&self) -> &ArchiveMigrationItem {
        self.source
    }
    pub(super) fn decoded(&self) -> &DecodedItem {
        &self.decoded
    }
}
pub(super) fn map_observed_item<'a>(
    store: &Store,
    gate: &DispatchGuard<'_>,
    item: &'a ArchiveMigrationItem,
) -> Result<MappedHistoricalItem<'a>> {
    store
        .validate_archive_migration_item(gate, item)
        .map_err(|_| INVALID)?;
    let decoded = map_body(item.kind(), item.locator(), item.canonical_body())?;
    Ok(MappedHistoricalItem {
        source: item,
        decoded,
    })
}
fn map_body(kind: &ItemKind, locator: &Locator, body: Option<&[u8]>) -> Result<DecodedItem> {
    match (kind, locator) {
        (
            ItemKind::ConversationHeader {
                project_id,
                conversation_id,
                first_turn,
                last_turn_ordinal,
                closed_through_ordinal,
                title,
                provider,
                updated_at,
                phase,
            },
            Locator::ConversationHeader { .. },
        ) => {
            let facts = HeaderFacts {
                project_id: *project_id,
                conversation_id: *conversation_id,
                metadata: HeaderMetadata {
                    title: title.clone(),
                    provider: *provider,
                    updated_at: *updated_at,
                    phase: *phase,
                },
                first_turn: first_turn.clone(),
                last_turn_ordinal: *last_turn_ordinal,
                closed_through_ordinal: *closed_through_ordinal,
            };
            Ok(DecodedItem::Header {
                body: Box::new(header_body(body.ok_or(INVALID)?, &facts)?),
                facts,
            })
        }
        (
            ItemKind::Turn {
                identity,
                ordinal,
                closed,
            },
            Locator::Turn { turn_index, .. },
        ) => {
            checked(turn_index.checked_add(1) == Some(*ordinal))?;
            Ok(DecodedItem::Turn {
                body: Box::new(turn_body(
                    body.ok_or(INVALID)?,
                    identity,
                    *ordinal,
                    *closed,
                )?),
                identity: identity.clone(),
                ordinal: *ordinal,
                closed: *closed,
            })
        }
        (
            ItemKind::ActiveTurn {
                project_id,
                conversation_id,
            },
            Locator::ActiveTurn { .. },
        ) => {
            checked(body.is_none() && !project_id.is_nil() && !conversation_id.is_nil())?;
            Ok(DecodedItem::OwnerEvidenceRequired(
                NativeEvidenceRequired::ActiveOwner {
                    project_id: *project_id,
                    conversation_id: *conversation_id,
                },
            ))
        }
        (
            ItemKind::Domain {
                kind,
                project_id,
                record_id,
                parent_turn_id,
            },
            Locator::Domain { domain, map_key },
        ) if kind == domain => domains::map(
            *kind,
            map_key,
            *project_id,
            *record_id,
            *parent_turn_id,
            body.ok_or(INVALID)?,
        ),
        (ItemKind::EmptySource, Locator::EmptySource) if body.is_none() => {
            Ok(DecodedItem::EmptySource)
        }
        _ => invalid(),
    }
}
/// Same-source association is essential: a turn from another journal revision
/// cannot supply missing first/last facts or a globally unique proposal owner.
pub(super) fn validate_header_turn(
    header: &MappedHistoricalItem<'_>,
    turn: &MappedHistoricalItem<'_>,
) -> Result<()> {
    checked(
        header.source.manifest_digest() == turn.source.manifest_digest()
            && header.source.source() == turn.source.source(),
    )?;
    let (
        Locator::ConversationHeader {
            conversation_index: h,
        },
        Locator::Turn {
            conversation_index: t,
            ..
        },
    ) = (header.source.locator(), turn.source.locator())
    else {
        return invalid();
    };
    checked(h == t)?;
    let (
        DecodedItem::Header { facts, .. },
        DecodedItem::Turn {
            body,
            identity,
            ordinal,
            closed,
        },
    ) = (&header.decoded, &turn.decoded)
    else {
        return invalid();
    };
    turn_in_header(facts, identity, *ordinal, *closed, &body.decoded)
}

#[path = "direct_chat_archive_domain_backfill.rs"]
pub(super) mod domain_backfill;

#[path = "direct_chat_archive_auxiliary.rs"]
pub(super) mod auxiliary;
#[path = "direct_chat_archive_continuation.rs"]
pub(super) mod handoff;

#[path = "direct_chat_archive_auxiliary_origins.rs"]
pub(super) mod auxiliary_origins;

#[path = "direct_chat_archive_service.rs"]
pub(in crate::direct_chat) mod service;
