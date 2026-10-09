//! Exact old-turn recovery independent of current active/latest discovery.
//! Pure native projections cannot transmit a reply or reconstruct a live owner.
use super::*;
use codeswitch_storage::ordinary_archive::{ArchiveTurnIdentity, RequestProvenance};

fn same(a: &OrdinaryHistoryOriginalView, b: &OrdinaryHistoryOriginalView) -> bool {
    let header = &a.conversation;
    let other = &b.conversation;
    header.record == other.record
        && header.body == other.body
        && header.revision == other.revision
        && header.epoch == other.epoch
        && header.lifecycle_revision == other.lifecycle_revision
        && matches!((&a.original, &b.original), (
            ExactRequestRead::Present { request:a, turn:at, body:ab },
            ExactRequestRead::Present { request:b, turn:bt, body:bb }
        ) if a == b && at == bt && ab == bb)
}
impl CoordinatorService {
    /// Selector and both original bodies are captured under one dispatch guard.
    /// `project_reply` must be pure native code, with no Store recursion or
    /// effects. Its result is withheld until exact source/access revalidation.
    #[allow(clippy::too_many_arguments)]
    pub fn ordinary_history_turn_original<T>(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        project: Uuid,
        conversation: Uuid,
        turn: Uuid,
        project_reply: impl FnOnce(&OrdinaryHistoryOriginalView) -> Result<T>,
    ) -> Result<ArchiveRecordRead<T>> {
        if [project, conversation, turn].iter().any(Uuid::is_nil) {
            return Err(invalid("Choose the exact original conversation and turn."));
        }
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let budget = self.store.evidence_read_budget(&gate).map_err(persist)?;
        self.ordinary_history_scope(session, &[project])?;
        let Some(activation) = self
            .store
            .read_archive_activation_with_dispatch(&gate)
            .map_err(persist)?
        else {
            return Ok(unavailable());
        };
        let selector = match self
            .store
            .read_archive_turn_identity(&gate, project, conversation, turn)
            .map_err(persist)?
        {
            ArchiveRecordRead::Present(value) => value,
            ArchiveRecordRead::RecoveryRequired { reason } => {
                return Ok(ArchiveRecordRead::RecoveryRequired { reason })
            }
        };
        if selector.epoch != activation.epoch() {
            return Ok(unavailable());
        }
        let read = || -> Result<ArchiveRecordRead<OrdinaryHistoryOriginalView>> {
            let header = match self
                .store
                .read_archive_conversation(&gate, blobs, project, conversation)
                .map_err(persist)?
            {
                ArchiveRecordRead::Present(value) => value,
                ArchiveRecordRead::RecoveryRequired { reason } => {
                    return Ok(ArchiveRecordRead::RecoveryRequired { reason })
                }
            };
            let original = self
                .store
                .read_ordinary_archive_request_with_dispatch(
                    &gate,
                    blobs,
                    project,
                    selector.identity.request_id,
                )
                .map_err(persist)?;
            if !matches!(&original, ExactRequestRead::Present { request, turn, .. }
                if request.identity == selector.identity
                    && turn.identity == selector.identity
                    && !matches!(request.provenance, RequestProvenance::RetainedInput { .. }))
                || header.epoch != selector.epoch
                || header.lifecycle_revision != selector.lifecycle_revision
            {
                return Ok(unavailable());
            }
            Ok(ArchiveRecordRead::Present(OrdinaryHistoryOriginalView {
                conversation: header,
                original,
            }))
        };
        // Storage may classify unavailable content while retaining a sticky budget
        // refusal. Preserve that refusal before mapping the observation.
        let observed = read();
        budget.check().map_err(persist)?;
        let view = match observed? {
            ArchiveRecordRead::Present(value) => value,
            ArchiveRecordRead::RecoveryRequired { reason } => {
                return Ok(ArchiveRecordRead::RecoveryRequired { reason })
            }
        };
        budget.check().map_err(persist)?;
        let result = project_reply(&view)?;
        self.ordinary_history_scope(session, &[project])?;
        let observed = read();
        budget.check().map_err(persist)?;
        let again = match observed? {
            ArchiveRecordRead::Present(value) => value,
            ArchiveRecordRead::RecoveryRequired { reason } => {
                return Ok(ArchiveRecordRead::RecoveryRequired { reason })
            }
        };
        budget.check().map_err(persist)?;
        if !same(&view, &again)
            || !matches!(
                self.store.read_archive_turn_identity(&gate, project, conversation, turn).map_err(persist)?,
                ArchiveRecordRead::Present(ArchiveTurnIdentity { identity, revision, epoch, lifecycle_revision })
                    if identity == selector.identity && revision == selector.revision
                        && epoch == selector.epoch && lifecycle_revision == selector.lifecycle_revision
            )
        {
            return Ok(unavailable());
        }
        self.ordinary_history_scope(session, &[project])?;
        if !self
            .store
            .read_archive_activation_with_dispatch(&gate)
            .map_err(persist)?
            .is_some_and(|current| {
                current.epoch() == activation.epoch()
                    && current.activation_id() == activation.activation_id()
            })
        {
            return Ok(unavailable());
        }
        budget.check().map_err(persist)?;
        Ok(ArchiveRecordRead::Present(result))
    }
}

#[cfg(test)]
#[path = "ordinary_history_turn_original_tests.rs"]
mod tests;
