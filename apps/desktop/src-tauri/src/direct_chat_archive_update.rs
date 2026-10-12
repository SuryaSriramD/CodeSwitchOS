//! Native adapter from authenticated bounded archive records to the actual
//! desktop DTO builder. It prepares content only, with no inference authority.
use super::*;
use codeswitch_orchestrator::ordinary_history::{
    OrdinaryHistoryUpdateContent, OrdinaryHistoryUpdateSource, PreparedOrdinaryHistoryUpdate,
};
use codeswitch_storage::{
    ordinary_archive::{
        ActiveTurnRecord, ArchiveRecordChange, IndexedConversationRecord, IndexedTurnRecord,
    },
    BlobRef, BlobStore,
};

/// Consistency fence copied from authenticated native reads. This is neither a
/// publication receipt nor permission; the native callback compares it again.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(super) struct RecordBinding {
    epoch: Uuid,
    lifecycle_revision: u64,
    conversation_revision: u64,
    conversation: IndexedConversationRecord,
    turn_revision: u64,
    turn: IndexedTurnRecord,
    active_revision: u64,
    active: ActiveTurnRecord,
}
impl RecordBinding {
    pub(super) fn from_entry(entry: &working_set::WorkingEntry) -> Result<Self> {
        let working_set::WorkingLookup::Present((head, latest)) = entry.baselines() else {
            return Err("Original archived content needs an exact read.".into());
        };
        let working_set::WorkingLookup::Present(active) = entry.active() else {
            return Err("Original archived ownership needs an exact read.".into());
        };
        Self::from_views(head, latest, active)
    }
    fn from_source(source: &OrdinaryHistoryUpdateSource) -> Result<Self> {
        Self::from_views(&source.conversation, &source.latest, &source.active)
    }
    fn from_views(
        head: &ArchiveConversationView,
        latest: &ArchiveLatestTurnView,
        active: &codeswitch_storage::ordinary_archive::ArchiveActiveTurnView,
    ) -> Result<Self> {
        let last = latest
            .turn
            .as_ref()
            .ok_or("Original latest turn is unavailable.")?;
        checked(
            head.epoch == latest.epoch
                && head.epoch == active.epoch
                && head.lifecycle_revision == latest.lifecycle_revision
                && head.lifecycle_revision == active.lifecycle_revision
                && latest.conversation_revision == head.revision
                && head.record.project_id == last.record.identity.project_id
                && head.record.conversation_id == last.record.identity.conversation_id
                && active.record.project_id == head.record.project_id
                && active.record.conversation_id == head.record.conversation_id,
        )?;
        Ok(Self {
            epoch: head.epoch,
            lifecycle_revision: head.lifecycle_revision,
            conversation_revision: head.revision,
            conversation: head.record.clone(),
            turn_revision: last.revision,
            turn: last.record.clone(),
            active_revision: active.revision,
            active: active.record.clone(),
        })
    }
    fn after(mut self, changes: &[ArchiveRecordChange]) -> Result<Self> {
        let mut seen = BTreeSet::new();
        for change in changes {
            checked(seen.insert(change.key()))?;
            let next = change.expected_revision().checked_add(1).ok_or(INVALID)?;
            match change {
                ArchiveRecordChange::Conversation {
                    expected_revision,
                    record,
                } => {
                    checked(
                        *expected_revision == self.conversation_revision
                            && record.key() == self.conversation.key(),
                    )?;
                    self.conversation_revision = next;
                    self.conversation = record.clone();
                }
                ArchiveRecordChange::Turn {
                    expected_revision,
                    record,
                } => {
                    checked(
                        *expected_revision == self.turn_revision
                            && record.identity == self.turn.identity,
                    )?;
                    self.turn_revision = next;
                    self.turn = record.clone();
                }
                ArchiveRecordChange::ActiveTurn {
                    expected_revision,
                    record,
                } => {
                    checked(*expected_revision == self.active_revision && record == &self.active)?;
                    self.active_revision = next;
                }
                ArchiveRecordChange::Domain { .. } => return invalid(),
            }
        }
        Ok(self)
    }
    pub(super) fn matches(&self, entry: &working_set::WorkingEntry) -> Result<()> {
        checked(Self::from_entry(entry)? == *self)
    }
    fn retained_bytes(&self) -> Result<usize> {
        serde_json::to_vec(self)
            .map(|bytes| bytes.len())
            .map_err(|e| e.to_string())
    }
}
pub(super) struct BoundUpdate {
    pub(super) prepared: PreparedOrdinaryHistoryUpdate,
    pub(super) expected: RecordBinding,
    pub(super) metadata_bytes: usize,
}

fn builder_error(error: String) -> codeswitch_orchestrator::Error {
    codeswitch_orchestrator::Error::InvalidInput(error)
}
fn body_reference(body: &[u8]) -> BlobRef {
    BlobRef {
        hash: format!("{:x}", Sha256::digest(body)),
        size: body.len() as u64,
    }
}

/// Callers retain the returned original operation through an uncertain save.
/// Neither a renderer-selected publication UUID nor a whole Journal is accepted.
/// A historical conversation without an authenticated original working-copy
/// binding remains inspectable, but cannot invent one through a content update.
pub(super) fn prepare(
    service: &Arc<CoordinatorService>,
    session: &CoreSession,
    blobs: &Arc<BlobStore>,
    header: &Conversation,
    original_request: Uuid,
    turn: mutation::TurnUpdate<'_>,
) -> Result<PreparedOrdinaryHistoryUpdate> {
    prepare_internal(
        service,
        session,
        blobs,
        header,
        original_request,
        turn,
        None,
    )
    .map(|value| value.prepared)
}
/// The caller's exact cache baseline must still equal the native snapshot. The
/// expected result is derived inside that callback from typed record changes;
/// the unrelated publication-primary receipt revision is never used.
pub(super) fn prepare_with_binding(
    service: &Arc<CoordinatorService>,
    session: &CoreSession,
    blobs: &Arc<BlobStore>,
    header: &Conversation,
    original_request: Uuid,
    turn: mutation::TurnUpdate<'_>,
    baseline: &RecordBinding,
) -> Result<BoundUpdate> {
    prepare_internal(
        service,
        session,
        blobs,
        header,
        original_request,
        turn,
        Some(baseline),
    )
}
fn prepare_internal(
    service: &Arc<CoordinatorService>,
    session: &CoreSession,
    blobs: &Arc<BlobStore>,
    header: &Conversation,
    original_request: Uuid,
    turn: mutation::TurnUpdate<'_>,
    baseline: Option<&RecordBinding>,
) -> Result<BoundUpdate> {
    let project = uuid(&header.project_id)?;
    let mut expected = None;
    let prepared = service
        .prepare_ordinary_history_update(session, blobs, project, original_request, |source| {
            let current = RecordBinding::from_source(source).map_err(builder_error)?;
            if baseline.is_some_and(|baseline| baseline != &current) {
                return Err(builder_error(
                    "The cached original records changed before preparation.".into(),
                ));
            }
            let original_header =
                decode_conversation(&source.conversation).map_err(builder_error)?;
            let original_header = original_header.decoded().conversation_without_turns();
            let original_turn = decode_latest_turn(&source.latest, &source.conversation)
                .map_err(builder_error)?
                .ok_or_else(|| builder_error("The original latest turn is unavailable.".into()))?;
            let original_turn = original_turn.decoded();
            let copy = original_header.working_copy.as_ref().ok_or_else(|| {
                builder_error(
                    "The original conversation has no authenticated working-copy binding.".into(),
                )
            })?;
            let root = original_header
                .working_copy_root
                .as_deref()
                .ok_or_else(|| {
                    builder_error("The original working-copy location needs recovery.".into())
                })?;
            let planned = mutation::update(mutation::UpdateInput {
                baseline: mutation::ExistingConversation {
                    header: &source.conversation,
                    latest: &source.latest,
                    active: &source.active,
                },
                original: mutation::OriginalRequest {
                    identity: &source.original.identity,
                    provider: original_header.provider,
                    prompt: &original_turn.prompt,
                    requested_settings: &original_turn.requested_settings,
                    parallel_enabled: original_turn.parallel_enabled,
                    working_copy_id: original_turn.working_copy_id.as_deref(),
                    working_copy: copy,
                    working_copy_root: root,
                    selected_skill: original_turn.selected_skill.as_ref(),
                    recall: original_turn.recall.as_ref(),
                },
                header,
                turn,
            })
            .map_err(builder_error)?;
            let header_ref = body_reference(planned.header_body());
            let turn_ref = planned.turn_body().map(body_reference);
            let changes = planned
                .bind_staged_bodies(&header_ref, turn_ref.as_ref())
                .map_err(builder_error)?;
            expected = Some(current.after(&changes).map_err(builder_error)?);
            Ok(OrdinaryHistoryUpdateContent {
                conversation_body: planned.header_body().to_vec(),
                turn_body: planned.turn_body().map(<[u8]>::to_vec),
                changes,
            })
        })
        .map_err(|error| error.to_string())?;
    let expected = expected.ok_or("The native update did not capture its original records.")?;
    let metadata_bytes = expected.retained_bytes()?;
    Ok(BoundUpdate {
        prepared,
        expected,
        metadata_bytes,
    })
}
