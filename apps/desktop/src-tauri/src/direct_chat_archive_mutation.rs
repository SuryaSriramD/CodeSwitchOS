//! Pure bounded content planning for the ordinary archive. Inputs must come from
//! the native caller's authenticated snapshot/original request; this builder
//! checks consistency only. It cannot admit a request, clear an owner, stage a
//! blob, or publish storage. Whole Journals and transcript reconstruction are
//! deliberately absent from this interface.
use super::*;
use codeswitch_orchestrator::working_copy::WorkingCopyBinding;
use codeswitch_storage::ordinary_archive::{
    ActiveTurnRecord, ArchiveActiveTurnView, ArchiveRecordChange, CatalogMetadata,
    IndexedConversationRecord, IndexedTurnRecord, INDEXED_RECORD_FORMAT,
};
use codeswitch_storage::BlobRef;
use std::{io::Write, path::Path};

const LIVE_BODY_BUDGET: usize = 8 * 1024 * 1024;
const MUTATION_INVALID: &str =
    "The original conversation update no longer matches its archive records.";
fn require(condition: bool) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(MUTATION_INVALID.into())
    }
}

/// Original native request facts, not a grant or a request reconstructed from
/// the proposed new body. The service must independently recheck its native
/// claim/owner and these original bindings beneath its dispatch/lifecycle gate.
pub(crate) struct OriginalRequest<'a> {
    pub identity: &'a RequestIdentity,
    pub provider: ChatProvider,
    pub prompt: &'a str,
    pub requested_settings: &'a ModelSettings,
    pub parallel_enabled: bool,
    pub working_copy_id: Option<&'a str>,
    pub working_copy: &'a WorkingCopyBinding,
    pub working_copy_root: &'a Path,
    pub selected_skill: Option<&'a codeswitch_orchestrator::skills::SkillVersionRef>,
    pub recall: Option<&'a codeswitch_orchestrator::recall::RecallSelection>,
}
pub(crate) struct ExistingConversation<'a> {
    pub header: &'a ArchiveConversationView,
    pub latest: &'a ArchiveLatestTurnView,
    pub active: &'a ArchiveActiveTurnView,
}
pub(crate) enum AppendBaseline<'a> {
    /// Native service must prove original absence; these numbers do not do so.
    New {
        epoch: Uuid,
        lifecycle_revision: u64,
    },
    Existing(ExistingConversation<'a>),
}
pub(crate) struct AppendInput<'a> {
    pub baseline: AppendBaseline<'a>,
    pub original: OriginalRequest<'a>,
    /// Explicit header DTO: turns must be empty.
    pub header: &'a Conversation,
    pub turn: &'a Turn,
}
pub(crate) enum TurnUpdate<'a> {
    /// Retains exact original bytes, including omitted legacy defaults.
    PreserveOriginal,
    Replace(&'a Turn),
}
pub(crate) struct UpdateInput<'a> {
    pub baseline: ExistingConversation<'a>,
    pub original: OriginalRequest<'a>,
    pub header: &'a Conversation,
    pub turn: TurnUpdate<'a>,
}

struct HeaderChange {
    expected_revision: u64,
    body: Box<[u8]>,
    catalog: CatalogMetadata,
    first_turn: RequestIdentity,
    last_turn_ordinal: u64,
    closed_through_ordinal: u64,
    redaction_generation: u64,
}
struct TurnChange {
    expected_revision: u64,
    body: Box<[u8]>,
    ordinal: u64,
    closed: bool,
}
struct HeldActiveChange {
    expected_revision: u64,
    record: ActiveTurnRecord,
}
/// Even an unchanged/omitted record remains an original read guard. The native
/// service rechecks complete values, not only the records selected for writing.
pub(crate) struct BaselineGuards {
    header: Option<(u64, IndexedConversationRecord)>,
    latest_turn: Option<(u64, IndexedTurnRecord)>,
    active: Option<(u64, ActiveTurnRecord)>,
}
impl BaselineGuards {
    pub(crate) fn header(&self) -> Option<(u64, &IndexedConversationRecord)> {
        self.header
            .as_ref()
            .map(|(revision, record)| (*revision, record))
    }
    pub(crate) fn latest_turn(&self) -> Option<(u64, &IndexedTurnRecord)> {
        self.latest_turn
            .as_ref()
            .map(|(revision, record)| (*revision, record))
    }
    pub(crate) fn active(&self) -> Option<(u64, &ActiveTurnRecord)> {
        self.active
            .as_ref()
            .map(|(revision, record)| (*revision, record))
    }
    fn absent() -> Self {
        Self {
            header: None,
            latest_turn: None,
            active: None,
        }
    }
    fn existing(value: &ExistingConversation<'_>) -> Self {
        Self {
            header: Some((value.header.revision, value.header.record.clone())),
            latest_turn: value
                .latest
                .turn
                .as_ref()
                .map(|turn| (turn.revision, turn.record.clone())),
            active: Some((value.active.revision, value.active.record.clone())),
        }
    }
}
/// Immutable planned bytes and exact revision expectations. A returned plan is
/// not storage authority; the service must compare every baseline again before
/// staging these bytes and committing their complete typed publication.
pub(crate) struct LiveArchiveMutation {
    epoch: Uuid,
    lifecycle_revision: u64,
    identity: RequestIdentity,
    baselines: BaselineGuards,
    header: HeaderChange,
    turn: Option<TurnChange>,
    active: Option<HeldActiveChange>,
}
impl LiveArchiveMutation {
    pub(crate) fn epoch(&self) -> Uuid {
        self.epoch
    }
    pub(crate) fn lifecycle_revision(&self) -> u64 {
        self.lifecycle_revision
    }
    pub(crate) fn identity(&self) -> &RequestIdentity {
        &self.identity
    }
    pub(crate) fn baselines(&self) -> &BaselineGuards {
        &self.baselines
    }
    pub(crate) fn header_body(&self) -> &[u8] {
        &self.header.body
    }
    pub(crate) fn turn_body(&self) -> Option<&[u8]> {
        self.turn.as_ref().map(|turn| turn.body.as_ref())
    }

    /// Assemble records only from the exact references returned by the native
    /// service after it stages the planned bodies. This does no blob I/O and
    /// cannot turn a content hash into publication/admission authority.
    pub(crate) fn bind_staged_bodies(
        &self,
        header: &BlobRef,
        turn: Option<&BlobRef>,
    ) -> Result<Vec<ArchiveRecordChange>> {
        reference_matches(header, &self.header.body)?;
        require(self.turn.is_some() == turn.is_some())?;
        let mut changes = vec![ArchiveRecordChange::Conversation {
            expected_revision: self.header.expected_revision,
            record: IndexedConversationRecord {
                format: INDEXED_RECORD_FORMAT,
                project_id: self.identity.project_id,
                conversation_id: self.identity.conversation_id,
                body: header.clone(),
                catalog: self.header.catalog.clone(),
                first_turn: Some(self.header.first_turn.clone()),
                last_turn_ordinal: self.header.last_turn_ordinal,
                closed_through_ordinal: self.header.closed_through_ordinal,
                redaction_generation: self.header.redaction_generation,
            },
        }];
        if let (Some(planned), Some(body)) = (&self.turn, turn) {
            reference_matches(body, &planned.body)?;
            changes.push(ArchiveRecordChange::Turn {
                expected_revision: planned.expected_revision,
                record: IndexedTurnRecord {
                    format: INDEXED_RECORD_FORMAT,
                    identity: self.identity.clone(),
                    body: body.clone(),
                    ordinal: planned.ordinal,
                    closed: planned.closed,
                },
            });
        }
        if let Some(active) = &self.active {
            changes.push(ArchiveRecordChange::ActiveTurn {
                expected_revision: active.expected_revision,
                record: active.record.clone(),
            });
        }
        for change in &changes {
            change.validate().map_err(|_| MUTATION_INVALID)?;
        }
        Ok(changes)
    }
}
fn reference_matches(reference: &BlobRef, body: &[u8]) -> Result<()> {
    require(
        reference.size == body.len() as u64
            && reference.hash == format!("{:x}", Sha256::digest(body)),
    )
}
struct BoundedBytes {
    bytes: Vec<u8>,
    remaining: usize,
}
impl Write for BoundedBytes {
    fn write(&mut self, value: &[u8]) -> std::io::Result<usize> {
        if value.len() > self.remaining {
            return Err(std::io::Error::other(
                "Archive content exceeds the publication budget",
            ));
        }
        self.bytes.extend_from_slice(value);
        self.remaining -= value.len();
        Ok(value.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn bounded_value(value: &impl Serialize, budget: usize) -> Result<Value> {
    let mut target = BoundedBytes {
        bytes: Vec::new(),
        remaining: budget,
    };
    serde_json::to_writer(&mut target, value)
        .map_err(|_| "Archive content exceeds the publication budget.")?;
    serde_json::from_slice(&target.bytes).map_err(|_| MUTATION_INVALID.into())
}
fn canonical_body(value: &Value, budget: usize) -> Result<Box<[u8]>> {
    let body = bytes(value)?;
    require(body.len() <= budget)?;
    Ok(body.into_boxed_slice())
}
fn encode_header(header: &Conversation) -> Result<Box<[u8]>> {
    require(header.turns.is_empty())?;
    let mut value = bounded_value(header, LIVE_BODY_BUDGET)?;
    require(
        value
            .as_object_mut()
            .ok_or(MUTATION_INVALID)?
            .remove("turns")
            .is_some(),
    )?;
    canonical_body(&value, LIVE_BODY_BUDGET)
}
fn encode_turn(turn: &Turn, budget: usize) -> Result<Box<[u8]>> {
    canonical_body(&bounded_value(turn, budget)?, budget)
}
fn original_matches(original: &OriginalRequest<'_>, turn: &Turn) -> Result<()> {
    original.identity.validate().map_err(|_| MUTATION_INVALID)?;
    binding(original.working_copy, original.identity.project_id)?;
    original.requested_settings.validate_shape()?;
    require(
        !original.working_copy_root.as_os_str().is_empty()
            && original.working_copy_id.unwrap_or("original")
                == original.working_copy.working_copy_id
            && uuid(&turn.id)? == original.identity.turn_id
            && uuid(&turn.command_id)? == original.identity.request_id
            && turn.prompt == original.prompt
            && &turn.requested_settings == original.requested_settings
            && turn.parallel_enabled == original.parallel_enabled
            && turn.working_copy_id.as_deref() == original.working_copy_id
            && turn.selected_skill.as_ref() == original.selected_skill
            && turn.recall.as_ref() == original.recall,
    )
}
fn header_matches(header: &Conversation, original: &OriginalRequest<'_>) -> Result<()> {
    require(
        header.turns.is_empty()
            && uuid(&header.id)? == original.identity.conversation_id
            && uuid(&header.project_id)? == original.identity.project_id
            && header.provider == original.provider,
    )?;
    if let Some(copy) = &header.working_copy {
        require(copy == original.working_copy)?;
    }
    if let Some(root) = &header.working_copy_root {
        require(root == original.working_copy_root)?;
    }
    Ok(())
}
fn existing(
    baseline: &ExistingConversation<'_>,
    original: &OriginalRequest<'_>,
    proposed: &Conversation,
) -> Result<Option<HistoricalBody<Turn>>> {
    let old = decode_conversation(baseline.header)?;
    let old = old.decoded().conversation_without_turns();
    header_matches(old, original)?;
    header_matches(proposed, original)?;
    require(
        baseline.header.revision > 0
            && baseline.header.revision < i64::MAX as u64
            && !baseline.header.epoch.is_nil()
            && baseline.header.lifecycle_revision <= i64::MAX as u64
            && baseline.active.revision > 0
            && baseline.active.revision < i64::MAX as u64
            && baseline.active.epoch == baseline.header.epoch
            && baseline.active.lifecycle_revision == baseline.header.lifecycle_revision
            && baseline.active.record.project_id == original.identity.project_id
            && baseline.active.record.conversation_id == original.identity.conversation_id
            && old.working_copy == proposed.working_copy
            && old.working_copy_root == proposed.working_copy_root
            && proposed.updated_at >= old.updated_at,
    )?;
    baseline
        .active
        .record
        .validate()
        .map_err(|_| MUTATION_INVALID)?;
    if let Some(turn) = &baseline.latest.turn {
        require(turn.revision > 0 && turn.revision < i64::MAX as u64)?;
    }
    decode_latest_turn(baseline.latest, baseline.header)
}
fn facts(
    identity: &RequestIdentity,
    header: &Conversation,
    first: RequestIdentity,
    ordinal: u64,
    closed: u64,
    phase: &Phase,
) -> HeaderFacts {
    HeaderFacts {
        project_id: identity.project_id,
        conversation_id: identity.conversation_id,
        metadata: HeaderMetadata {
            title: header.title.clone(),
            provider: archive_provider(header.provider),
            updated_at: header.updated_at,
            phase: Some(archive_phase(phase)),
        },
        first_turn: Some(first),
        last_turn_ordinal: ordinal,
        closed_through_ordinal: closed,
    }
}
fn header_change(
    expected_revision: u64,
    body: Box<[u8]>,
    facts: HeaderFacts,
    attention: bool,
    redaction_generation: u64,
) -> Result<HeaderChange> {
    header_body(&body, &facts)?;
    require(redaction_generation > 0 && redaction_generation <= i64::MAX as u64)?;
    Ok(HeaderChange {
        expected_revision,
        body,
        catalog: CatalogMetadata {
            title: facts.metadata.title,
            provider: facts.metadata.provider,
            updated_at: facts.metadata.updated_at,
            phase: facts.metadata.phase,
            needs_attention: attention,
        },
        first_turn: facts.first_turn.ok_or(MUTATION_INVALID)?,
        last_turn_ordinal: facts.last_turn_ordinal,
        closed_through_ordinal: facts.closed_through_ordinal,
        redaction_generation,
    })
}
fn attention(turn: &Turn) -> bool {
    turn.requests
        .iter()
        .any(|request| request.state == RequestState::Awaiting)
}
fn held(identity: &RequestIdentity, expected_revision: u64) -> HeldActiveChange {
    HeldActiveChange {
        expected_revision,
        record: ActiveTurnRecord {
            format: INDEXED_RECORD_FORMAT,
            project_id: identity.project_id,
            conversation_id: identity.conversation_id,
            identity: Some(identity.clone()),
        },
    }
}

pub(crate) fn append(input: AppendInput<'_>) -> Result<LiveArchiveMutation> {
    original_matches(&input.original, input.turn)?;
    header_matches(input.header, &input.original)?;
    require(
        matches!(input.turn.phase, Phase::Queued | Phase::Preparing)
            && !input.turn.prompt.trim().is_empty()
            && input.turn.prompt.len() <= 32 * 1024,
    )?;
    let identity = input.original.identity;
    let (
        epoch,
        lifecycle_revision,
        header_revision,
        active_revision,
        first,
        ordinal,
        closed,
        redaction,
    ) = match &input.baseline {
        AppendBaseline::New {
            epoch,
            lifecycle_revision,
        } => {
            require(
                !epoch.is_nil()
                    && *lifecycle_revision <= i64::MAX as u64
                    && input.header.working_copy.as_ref() == Some(input.original.working_copy)
                    && input.header.working_copy_root.as_deref()
                        == Some(input.original.working_copy_root),
            )?;
            (*epoch, *lifecycle_revision, 0, 0, identity.clone(), 1, 0, 1)
        }
        AppendBaseline::Existing(baseline) => {
            let latest = existing(baseline, &input.original, input.header)?;
            require(
                baseline.active.record.identity.is_none()
                    && baseline.header.record.closed_through_ordinal
                        == baseline.header.record.last_turn_ordinal,
            )?;
            if let Some(last) = &latest {
                require(!last.decoded().phase.active())?;
                let last = baseline.latest.turn.as_ref().ok_or(MUTATION_INVALID)?;
                require(
                    last.record.closed
                        && last.record.identity.turn_id != identity.turn_id
                        && last.record.identity.request_id != identity.request_id,
                )?;
            }
            if let Some(first) = &baseline.header.record.first_turn {
                require(
                    first.turn_id != identity.turn_id && first.request_id != identity.request_id,
                )?;
            }
            let ordinal = baseline
                .header
                .record
                .last_turn_ordinal
                .checked_add(1)
                .filter(|n| *n <= i64::MAX as u64)
                .ok_or(MUTATION_INVALID)?;
            (
                baseline.header.epoch,
                baseline.header.lifecycle_revision,
                baseline.header.revision,
                baseline.active.revision,
                baseline
                    .header
                    .record
                    .first_turn
                    .clone()
                    .unwrap_or_else(|| identity.clone()),
                ordinal,
                baseline.header.record.closed_through_ordinal,
                baseline.header.record.redaction_generation,
            )
        }
    };
    let baselines = match &input.baseline {
        AppendBaseline::New { .. } => BaselineGuards::absent(),
        AppendBaseline::Existing(value) => BaselineGuards::existing(value),
    };
    let header_bytes = encode_header(input.header)?;
    let turn_bytes = encode_turn(input.turn, LIVE_BODY_BUDGET - header_bytes.len())?;
    turn_body(&turn_bytes, identity, ordinal, false)?;
    let header = header_change(
        header_revision,
        header_bytes,
        facts(
            identity,
            input.header,
            first,
            ordinal,
            closed,
            &input.turn.phase,
        ),
        attention(input.turn),
        redaction,
    )?;
    Ok(LiveArchiveMutation {
        epoch,
        lifecycle_revision,
        identity: identity.clone(),
        baselines,
        header,
        turn: Some(TurnChange {
            expected_revision: 0,
            body: turn_bytes,
            ordinal,
            closed: false,
        }),
        active: Some(held(identity, active_revision)),
    })
}

pub(crate) fn update(input: UpdateInput<'_>) -> Result<LiveArchiveMutation> {
    let prior =
        existing(&input.baseline, &input.original, input.header)?.ok_or(MUTATION_INVALID)?;
    let saved = input
        .baseline
        .latest
        .turn
        .as_ref()
        .ok_or(MUTATION_INVALID)?;
    require(
        saved.revision > 0
            && saved.revision < i64::MAX as u64
            && saved.record.identity == *input.original.identity
            && saved.record.ordinal == input.baseline.header.record.last_turn_ordinal,
    )?;
    original_matches(&input.original, prior.decoded())?;
    let active = match &input.baseline.active.record.identity {
        Some(identity) => {
            require(identity == input.original.identity)?;
            Some(held(identity, input.baseline.active.revision))
        }
        None => {
            require(saved.record.closed)?;
            None
        }
    };
    let header_bytes = encode_header(input.header)?;
    let replacement;
    let (turn, changed) = match input.turn {
        TurnUpdate::PreserveOriginal => (prior.decoded(), None),
        TurnUpdate::Replace(turn) => {
            original_matches(&input.original, turn)?;
            replacement = encode_turn(turn, LIVE_BODY_BUDGET - header_bytes.len())?;
            if saved.record.closed {
                require(replacement.as_ref() == saved.body.as_slice())?;
            }
            if replacement.as_ref() == saved.body.as_slice() {
                (turn, None)
            } else {
                (turn, Some(replacement))
            }
        }
    };
    let closed = !turn.phase.active();
    let prior_closed = input.baseline.header.record.closed_through_ordinal;
    require(if saved.record.closed {
        prior_closed == saved.record.ordinal
    } else {
        prior_closed.checked_add(1) == Some(saved.record.ordinal)
    })?;
    let closed_through = if closed {
        saved.record.ordinal
    } else {
        prior_closed
    };
    if let Some(body) = &changed {
        turn_body(body, input.original.identity, saved.record.ordinal, closed)?;
    }
    let header = header_change(
        input.baseline.header.revision,
        header_bytes,
        facts(
            input.original.identity,
            input.header,
            input
                .baseline
                .header
                .record
                .first_turn
                .clone()
                .ok_or(MUTATION_INVALID)?,
            saved.record.ordinal,
            closed_through,
            &turn.phase,
        ),
        attention(turn),
        input.baseline.header.record.redaction_generation,
    )?;
    Ok(LiveArchiveMutation {
        epoch: input.baseline.header.epoch,
        lifecycle_revision: input.baseline.header.lifecycle_revision,
        identity: input.original.identity.clone(),
        baselines: BaselineGuards::existing(&input.baseline),
        header,
        turn: changed.map(|body| TurnChange {
            expected_revision: saved.revision,
            body,
            ordinal: saved.record.ordinal,
            closed,
        }),
        active,
    })
}

#[cfg(test)]
#[path = "direct_chat_archive_mutation_tests.rs"]
mod tests;
