//! Native original-request content updates. The retained operation freezes one
//! publication identity and bounded bytes; it never claims Fresh or releases an
//! active writer. Desktop DTO validation precedes preparation through a callback.
use super::*;
use codeswitch_storage::{
    ordinary_archive::{ArchivePublicationReceipt, ArchiveRecordChange, ProtectedRequestRecord},
    BlobRef, DispatchGuard, ProjectionGuard,
};
use sha2::{Digest, Sha256};
use std::sync::Arc;

const MAX_UPDATE_BYTES: usize = 8 * 1024 * 1024;

/// A bounded authenticated view supplied directly to the native DTO builder.
/// These observations cannot be supplied by the renderer as write authority.
pub struct OrdinaryHistoryUpdateSource {
    pub original: ProtectedRequestRecord,
    pub conversation: ArchiveConversationView,
    pub latest: ArchiveLatestTurnView,
    pub active: ArchiveActiveTurnView,
}
/// Native builder output. References must exactly match the supplied bytes;
/// scope, original identity, closed history and all baselines are checked again.
pub struct OrdinaryHistoryUpdateContent {
    pub conversation_body: Vec<u8>,
    pub turn_body: Option<Vec<u8>>,
    pub changes: Vec<ArchiveRecordChange>,
}
/// No Clone/Serde, caller-selected publication identity, or dispatch permit.
/// Retain this original object through an uncertain reply and retry it exactly.
pub struct PreparedOrdinaryHistoryUpdate {
    service: Arc<CoordinatorService>,
    blobs: Arc<BlobStore>,
    publication: Uuid,
    core: (Uuid, u64),
    source: OrdinaryHistoryUpdateSource,
    content: OrdinaryHistoryUpdateContent,
    guards: Vec<ProjectionGuard>,
}
impl PreparedOrdinaryHistoryUpdate {
    pub fn identity(&self) -> &codeswitch_storage::ordinary_archive::RequestIdentity {
        &self.source.original.identity
    }
    /// Bounded source/content bytes retained by this native recipe. DTO/object
    /// overhead is additionally bounded by the caller's finite operation count.
    pub fn retained_body_bytes(&self) -> usize {
        self.source
            .conversation
            .body
            .len()
            .saturating_add(
                self.source
                    .latest
                    .turn
                    .as_ref()
                    .map_or(0, |turn| turn.body.len()),
            )
            .saturating_add(self.content.conversation_body.len())
            .saturating_add(self.content.turn_body.as_ref().map_or(0, Vec::len))
    }
    pub fn publication_id(&self) -> Uuid {
        self.publication
    }
    pub fn original_request_id(&self) -> Uuid {
        self.source.original.identity.request_id
    }
}
fn required<T>(value: ArchiveRecordRead<T>) -> Result<T> {
    match value {
        ArchiveRecordRead::Present(value) => Ok(value),
        ArchiveRecordRead::RecoveryRequired { .. } => Err(invalid(
            "The original conversation records need recovery before an update can be saved.",
        )),
    }
}
fn ensure(value: bool) -> Result<()> {
    if value {
        Ok(())
    } else {
        Err(invalid(
            "The conversation update differs from its original authenticated records.",
        ))
    }
}
fn reference(body: &[u8]) -> BlobRef {
    BlobRef {
        hash: format!("{:x}", Sha256::digest(body)),
        size: body.len() as u64,
    }
}
fn validate_source(source: &OrdinaryHistoryUpdateSource) -> Result<()> {
    let id = &source.original.identity;
    id.validate().map_err(persist)?;
    source.original.validate().map_err(persist)?;
    let head = &source.conversation;
    let active = &source.active;
    let last = source
        .latest
        .turn
        .as_ref()
        .ok_or_else(|| invalid("The original latest turn is unavailable."))?;
    ensure(
        head.revision > 0
            && active.revision > 0
            && last.revision > 0
            && !head.epoch.is_nil()
            && head.epoch == source.latest.epoch
            && head.epoch == active.epoch
            && head.lifecycle_revision == source.latest.lifecycle_revision
            && head.lifecycle_revision == active.lifecycle_revision
            && head.revision == source.latest.conversation_revision
            && head.record.project_id == id.project_id
            && head.record.conversation_id == id.conversation_id
            && last.record.identity == *id
            && last.record.ordinal == head.record.last_turn_ordinal
            && last.record.closed == (last.record.ordinal <= head.record.closed_through_ordinal)
            && active.record.project_id == id.project_id
            && active.record.conversation_id == id.conversation_id
            && active
                .record
                .identity
                .as_ref()
                .is_none_or(|identity| identity == id)
            && (active.record.identity.is_some() || last.record.closed)
            && reference(&head.body) == head.record.body
            && reference(&last.body) == last.record.body,
    )?;
    head.record.validate().map_err(persist)?;
    active.record.validate().map_err(persist)?;
    last.record.validate().map_err(persist)
}
fn validate_content(
    source: &OrdinaryHistoryUpdateSource,
    content: &OrdinaryHistoryUpdateContent,
) -> Result<()> {
    validate_source(source)?;
    ensure(!content.conversation_body.is_empty() && (1..=3).contains(&content.changes.len()))?;
    let total = content
        .conversation_body
        .len()
        .checked_add(content.turn_body.as_ref().map_or(0, Vec::len));
    ensure(total.is_some_and(|size| size <= MAX_UPDATE_BYTES))?;
    let head = &source.conversation;
    let last = source
        .latest
        .turn
        .as_ref()
        .ok_or_else(|| invalid("The original latest turn is unavailable."))?;
    let (mut header, mut turn, mut active) = (None, None, false);
    for change in &content.changes {
        change.validate().map_err(persist)?;
        match change {
            ArchiveRecordChange::Conversation {
                expected_revision,
                record,
            } => {
                ensure(
                    header.is_none()
                        && *expected_revision == head.revision
                        && record.project_id == head.record.project_id
                        && record.conversation_id == head.record.conversation_id
                        && record.first_turn == head.record.first_turn
                        && record.last_turn_ordinal == head.record.last_turn_ordinal
                        && record.redaction_generation == head.record.redaction_generation
                        && record.catalog.provider == head.record.catalog.provider
                        && record.catalog.updated_at >= head.record.catalog.updated_at
                        && record.body == reference(&content.conversation_body),
                )?;
                header = Some(record);
            }
            ArchiveRecordChange::Turn {
                expected_revision,
                record,
            } => {
                ensure(
                    turn.is_none()
                        && *expected_revision == last.revision
                        && record.identity == last.record.identity
                        && record.ordinal == last.record.ordinal
                        && (!last.record.closed || record == &last.record)
                        && content
                            .turn_body
                            .as_ref()
                            .is_some_and(|body| !body.is_empty() && record.body == reference(body)),
                )?;
                turn = Some(record);
            }
            ArchiveRecordChange::ActiveTurn {
                expected_revision,
                record,
            } => {
                ensure(
                    !active
                        && *expected_revision == source.active.revision
                        && record == &source.active.record
                        && record.identity.is_some(),
                )?;
                active = true;
            }
            ArchiveRecordChange::Domain { .. } => {
                return Err(invalid(
                    "An original turn update cannot change another history domain.",
                ))
            }
        }
    }
    let header = header
        .ok_or_else(|| invalid("The conversation header is missing from its original update."))?;
    ensure(turn.is_some() == content.turn_body.is_some())?;
    let new_turn = turn.unwrap_or(&last.record);
    ensure(
        header.closed_through_ordinal
            == if new_turn.closed {
                last.record.ordinal
            } else {
                head.record.closed_through_ordinal
            }
            && header.closed_through_ordinal >= head.record.closed_through_ordinal,
    )?;
    Ok(())
}
fn guards(source: &OrdinaryHistoryUpdateSource) -> Vec<ProjectionGuard> {
    let mut guards = vec![
        ProjectionGuard {
            key: source.conversation.record.key(),
            expected_revision: source.conversation.revision,
        },
        ProjectionGuard {
            key: source.active.record.key(),
            expected_revision: source.active.revision,
        },
    ];
    // Store publication adds the authenticated lifecycle guard. Duplicating its
    // key here would reject the complete transaction. The retained lifecycle
    // revision is still compared by same_source under this dispatch gate.
    if let Some(last) = &source.latest.turn {
        guards.push(ProjectionGuard {
            key: last.record.key(),
            expected_revision: last.revision,
        });
    }
    guards
}
fn same_source(a: &OrdinaryHistoryUpdateSource, b: &OrdinaryHistoryUpdateSource) -> bool {
    a.original == b.original
        && a.conversation.epoch == b.conversation.epoch
        && a.conversation.lifecycle_revision == b.conversation.lifecycle_revision
        && a.conversation.revision == b.conversation.revision
        && a.conversation.record == b.conversation.record
        && a.conversation.body == b.conversation.body
        && a.active.revision == b.active.revision
        && a.active.record == b.active.record
        && match (&a.latest.turn, &b.latest.turn) {
            (Some(a), Some(b)) => {
                a.revision == b.revision && a.record == b.record && a.body == b.body
            }
            _ => false,
        }
}
impl CoordinatorService {
    /// Read only: prove the exact already-committed original child. This cannot
    /// stage content, publish a missing receipt, or settle any execution owner.
    pub(crate) fn authenticate_ordinary_history_update_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        session: &CoreSession,
        original: &codeswitch_storage::ordinary_archive::RequestIdentity,
        prepared: &PreparedOrdinaryHistoryUpdate,
    ) -> Result<()> {
        ensure(
            std::ptr::eq(self, prepared.service.as_ref())
                && prepared.core == (session.instance(), session.generation())
                && &prepared.source.original.identity == original,
        )?;
        self.ordinary_history_scope(session, &[original.project_id])?;
        let receipt = self
            .store
            .read_archive_update_receipt(
                gate,
                prepared.publication,
                original.request_id,
                original.project_id,
                &prepared.content.changes,
                &prepared.guards,
            )
            .map_err(persist)?
            .ok_or_else(|| invalid("Original child publication is not committed."))?;
        ensure(receipt.publication_id == prepared.publication)
    }

    fn ordinary_update_source(
        &self,
        gate: &DispatchGuard<'_>,
        blobs: &BlobStore,
        project: Uuid,
        request: Uuid,
    ) -> Result<OrdinaryHistoryUpdateSource> {
        let original = match self
            .store
            .read_ordinary_archive_request_with_dispatch(gate, blobs, project, request)
            .map_err(persist)?
        {
            ExactRequestRead::Present { request, .. } => request,
            _ => {
                return Err(invalid(
                    "The original request is unavailable for a content update.",
                ))
            }
        };
        let conversation = original.identity.conversation_id;
        let source = OrdinaryHistoryUpdateSource {
            conversation: required(
                self.store
                    .read_archive_conversation(gate, blobs, project, conversation)
                    .map_err(persist)?,
            )?,
            latest: required(
                self.store
                    .read_archive_latest_turn(gate, blobs, project, conversation)
                    .map_err(persist)?,
            )?,
            active: required(
                self.store
                    .read_archive_active_turn(gate, project, conversation)
                    .map_err(persist)?,
            )?,
            original,
        };
        validate_source(&source)?;
        Ok(source)
    }
    /// The callback receives fresh native observations and must validate the
    /// desktop DTO's immutable input/copy/provider fields before returning bytes.
    /// Preparation has no blob writes and never calls a provider.
    pub fn prepare_ordinary_history_update(
        self: &Arc<Self>,
        session: &CoreSession,
        blobs: &Arc<BlobStore>,
        project: Uuid,
        request: Uuid,
        build: impl FnOnce(&OrdinaryHistoryUpdateSource) -> Result<OrdinaryHistoryUpdateContent>,
    ) -> Result<PreparedOrdinaryHistoryUpdate> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.prepare_ordinary_history_update_with_dispatch(
            &gate, session, blobs, project, request, build,
        )
    }
    pub(in crate::ordinary_history) fn prepare_ordinary_history_update_with_dispatch(
        self: &Arc<Self>,
        gate: &DispatchGuard<'_>,
        session: &CoreSession,
        blobs: &Arc<BlobStore>,
        project: Uuid,
        request: Uuid,
        build: impl FnOnce(&OrdinaryHistoryUpdateSource) -> Result<OrdinaryHistoryUpdateContent>,
    ) -> Result<PreparedOrdinaryHistoryUpdate> {
        self.ordinary_history_scope(session, &[project])?;
        let source = self.ordinary_update_source(gate, blobs, project, request)?;
        let content = build(&source)?;
        validate_content(&source, &content)?;
        Ok(PreparedOrdinaryHistoryUpdate {
            service: Arc::clone(self),
            blobs: Arc::clone(blobs),
            publication: Uuid::new_v4(),
            core: (session.instance(), session.generation()),
            guards: guards(&source),
            source,
            content,
        })
    }
    /// An original receipt is recovered before current content reads or staging.
    /// A new publication requires exact original baselines beneath the same
    /// lifecycle/dispatch fence. This returns observations only, never Fresh.
    pub fn publish_ordinary_history_update(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        prepared: &PreparedOrdinaryHistoryUpdate,
    ) -> Result<ArchivePublicationReceipt> {
        ensure(
            std::ptr::eq(self, prepared.service.as_ref())
                && std::ptr::eq(blobs, prepared.blobs.as_ref()),
        )?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let id = &prepared.source.original.identity;
        self.ordinary_history_scope(session, &[id.project_id])?;
        ensure(prepared.core == (session.instance(), session.generation()))?;
        if let Some(receipt) = self
            .store
            .read_archive_update_receipt(
                &gate,
                prepared.publication,
                id.request_id,
                id.project_id,
                &prepared.content.changes,
                &prepared.guards,
            )
            .map_err(persist)?
        {
            return Ok(receipt);
        }
        let source = self.ordinary_update_source(&gate, blobs, id.project_id, id.request_id)?;
        ensure(same_source(&prepared.source, &source))?;
        validate_content(&source, &prepared.content)?;
        blob_intent::retain(self, session, &gate, prepared)?;
        let header = blobs
            .put(&prepared.content.conversation_body)
            .map_err(persist)?;
        ensure(header == reference(&prepared.content.conversation_body))?;
        #[cfg(test)]
        blob_intent::at(blob_intent::Point::HeaderStored)?;
        if let Some(body) = &prepared.content.turn_body {
            ensure(blobs.put(body).map_err(persist)? == reference(body))?;
        }
        #[cfg(test)]
        blob_intent::at(blob_intent::Point::BodiesStored)?;
        working_copy::check_session(self, session)?;
        // The fixed guards define retry identity. The native current-core guard
        // is enforced by the shared dispatch gate and the check immediately above;
        // changing it in publication inputs would make original retries conflict.
        let receipt = self
            .store
            .publish_archive_update(
                &gate,
                blobs,
                prepared.publication,
                id.request_id,
                id.project_id,
                &prepared.content.changes,
                &prepared.guards,
            )
            .map_err(persist)?;
        #[cfg(test)]
        blob_intent::at(blob_intent::Point::Committed)?;
        Ok(receipt)
    }
}

#[cfg(test)]
#[path = "ordinary_history_mutation_tests.rs"]
mod tests;

#[path = "ordinary_history_mutation_blob_intent.rs"]
pub(super) mod blob_intent;
