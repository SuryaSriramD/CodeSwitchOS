//! Exact continuation evidence joins, not continuation/verification authority.
//! Desktop owns its actual checkpoint DTO and supplies only pure projections.
use super::*;
use codeswitch_storage::ordinary_archive::{ArchiveDomainKind, ArchiveDomainView};
use std::time::{Duration, Instant};

const MAX_SOURCE_BYTES: usize = 2 * 1024 * 1024;
const MAX_ELAPSED: Duration = Duration::from_secs(5);
fn elapsed(start: Instant) -> Result<()> {
    if start.elapsed() >= MAX_ELAPSED {
        return Err(invalid(
            "Checkpoint evidence exceeded its read deadline; no partial preview is available.",
        ));
    }
    Ok(())
}
fn charge(total: &mut usize, body: &[u8], record: &impl serde::Serialize) -> Result<()> {
    *total = total
        .checked_add(body.len())
        .and_then(|n| n.checked_add(serde_json::to_vec(record).ok()?.len()))
        .filter(|n| *n <= MAX_SOURCE_BYTES)
        .ok_or_else(|| invalid("Checkpoint source exceeds its 2 MiB canonical byte budget."))?;
    Ok(())
}
fn same<T: PartialEq>(
    a: &codeswitch_storage::ordinary_archive::ArchiveBodyView<T>,
    b: &codeswitch_storage::ordinary_archive::ArchiveBodyView<T>,
) -> bool {
    a.revision == b.revision
        && a.epoch == b.epoch
        && a.lifecycle_revision == b.lifecycle_revision
        && a.record == b.record
        && a.body == b.body
}
impl CoordinatorService {
    /// One scope and dispatch gate covers the authenticated header, exact
    /// handoff body and final source checks. Callbacks must be pure native code:
    /// no Store recursion, outward effects or publication of partial values.
    /// A locator is a selection, never ownership or execution authority. None
    /// allows a historical header-only interpretation with explicit omissions.
    #[allow(clippy::too_many_arguments)]
    pub fn ordinary_history_checkpoint<T>(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        project: Uuid,
        conversation: Uuid,
        locate: impl FnOnce(&ArchiveConversationView) -> Result<Option<Uuid>>,
        project_evidence: impl FnOnce(&ArchiveConversationView, Option<&ArchiveDomainView>) -> Result<T>,
    ) -> Result<ArchiveRecordRead<T>> {
        if project.is_nil() || conversation.is_nil() {
            return Err(invalid("Choose an exact saved conversation checkpoint."));
        }
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.ordinary_history_checkpoint_with_dispatch(
            &gate,
            session,
            blobs,
            project,
            conversation,
            locate,
            project_evidence,
        )
    }

    /// Same exact reader for a native compound operation retaining its original
    /// dispatch guard. Never reacquire the gate from inside an export callback.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn ordinary_history_checkpoint_with_dispatch<T>(
        &self,
        gate: &codeswitch_storage::DispatchGuard<'_>,
        session: &CoreSession,
        blobs: &BlobStore,
        project: Uuid,
        conversation: Uuid,
        locate: impl FnOnce(&ArchiveConversationView) -> Result<Option<Uuid>>,
        project_evidence: impl FnOnce(&ArchiveConversationView, Option<&ArchiveDomainView>) -> Result<T>,
    ) -> Result<ArchiveRecordRead<T>> {
        self.ordinary_history_checkpoint_bounded_with_dispatch(
            gate,
            session,
            blobs,
            project,
            conversation,
            (MAX_SOURCE_BYTES as u64, MAX_SOURCE_BYTES as u64),
            locate,
            project_evidence,
        )
    }
    /// Caller may lower each authenticated original body limit. The limit is
    /// enforced before BlobStore reads, including the final source rechecks.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn ordinary_history_checkpoint_bounded_with_dispatch<T>(
        &self,
        gate: &codeswitch_storage::DispatchGuard<'_>,
        session: &CoreSession,
        blobs: &BlobStore,
        project: Uuid,
        conversation: Uuid,
        body_limits: (u64, u64),
        locate: impl FnOnce(&ArchiveConversationView) -> Result<Option<Uuid>>,
        project_evidence: impl FnOnce(&ArchiveConversationView, Option<&ArchiveDomainView>) -> Result<T>,
    ) -> Result<ArchiveRecordRead<T>> {
        if body_limits.0 == 0
            || body_limits.0 > MAX_SOURCE_BYTES as u64
            || body_limits.1 > MAX_SOURCE_BYTES as u64
        {
            return Err(invalid("Checkpoint source byte limits are invalid."));
        }
        if project.is_nil() || conversation.is_nil() {
            return Err(invalid("Choose an exact saved conversation checkpoint."));
        }
        let start = Instant::now();
        self.ordinary_history_scope(session, &[project])?;
        let Some(activation) = self
            .store
            .read_archive_activation_with_dispatch(gate)
            .map_err(persist)?
        else {
            return Ok(ArchiveRecordRead::RecoveryRequired {
                reason: RecoveryReason::ArchiveUnavailable,
            });
        };
        elapsed(start)?;
        let header = match self
            .store
            .read_archive_conversation_bounded(gate, blobs, project, conversation, body_limits.0)
            .map_err(persist)?
        {
            ArchiveRecordRead::Present(value) => value,
            ArchiveRecordRead::RecoveryRequired { reason } => {
                return Ok(ArchiveRecordRead::RecoveryRequired { reason })
            }
        };
        if header.revision == 0
            || header.epoch != activation.epoch()
            || header.record.project_id != project
            || header.record.conversation_id != conversation
        {
            return Ok(unavailable());
        }
        let mut bytes = 0;
        charge(&mut bytes, &header.body, &header.record)?;
        elapsed(start)?;
        let selected = locate(&header)?;
        elapsed(start)?;
        let domain = if let Some(id) = selected {
            if id.is_nil() {
                return Err(invalid("The checkpoint handoff identity is invalid."));
            }
            let value = match self
                .store
                .read_archive_domain_bounded(
                    gate,
                    blobs,
                    ArchiveDomainKind::Handoff,
                    project,
                    id,
                    body_limits.1,
                )
                .map_err(persist)?
            {
                ArchiveRecordRead::Present(value) => value,
                ArchiveRecordRead::RecoveryRequired { reason } => {
                    return Ok(ArchiveRecordRead::RecoveryRequired { reason })
                }
            };
            if value.revision == 0
                || value.epoch != header.epoch
                || value.lifecycle_revision != header.lifecycle_revision
                || value.record.project_id != project
                || value.record.id != id
                || value.record.kind != ArchiveDomainKind::Handoff
            {
                return Ok(unavailable());
            }
            charge(&mut bytes, &value.body, &value.record)?;
            Some(value)
        } else {
            None
        };
        elapsed(start)?;
        let output = project_evidence(&header, domain.as_ref())?;
        elapsed(start)?;
        // Do not expose the projection if source or access changed, including
        // an out-of-band body loss during a trusted native callback.
        self.ordinary_history_scope(session, &[project])?;
        match self
            .store
            .read_archive_conversation_bounded(gate, blobs, project, conversation, body_limits.0)
            .map_err(persist)?
        {
            ArchiveRecordRead::Present(value) if same(&header, &value) => {}
            _ => return Ok(unavailable()),
        }
        if let Some(prior) = &domain {
            match self
                .store
                .read_archive_domain_bounded(
                    gate,
                    blobs,
                    ArchiveDomainKind::Handoff,
                    project,
                    prior.record.id,
                    body_limits.1,
                )
                .map_err(persist)?
            {
                ArchiveRecordRead::Present(value) if same(prior, &value) => {}
                _ => return Ok(unavailable()),
            }
        }
        self.ordinary_history_scope(session, &[project])?;
        let current = self
            .store
            .read_archive_activation_with_dispatch(gate)
            .map_err(persist)?;
        if !current.is_some_and(|value| {
            value.epoch() == activation.epoch()
                && value.activation_id() == activation.activation_id()
        }) {
            return Ok(unavailable());
        }
        elapsed(start)?;
        Ok(ArchiveRecordRead::Present(output))
    }
}

#[cfg(test)]
#[path = "ordinary_history_checkpoint_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "ordinary_history_checkpoint_export_tests.rs"]
mod export_tests;

#[path = "ordinary_history_checkpoint_search.rs"]
mod search;
pub use search::{OrdinaryCheckpointSearch, OrdinaryCheckpointSelection};

#[cfg(test)]
#[path = "ordinary_history_checkpoint_learning_tests.rs"]
mod learning_tests;
