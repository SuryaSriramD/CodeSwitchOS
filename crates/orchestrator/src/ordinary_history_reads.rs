//! Authorized bounded observations for startup, working sets and exact domains.
//! None of these values initializes an archive or grants execution authority.
use super::*;
use codeswitch_storage::ordinary_archive::{ArchiveDomainKind, ArchiveDomainView, RequestIdentity};
use serde::Serialize;

#[path = "ordinary_history_fold.rs"]
mod fold;
pub use fold::OrdinaryHistoryFoldRequest;

const WORKING_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OrdinaryHistoryMode {
    Legacy,
    Frozen {
        epoch: Uuid,
        manifest_digest: String,
    },
    Activated {
        epoch: Uuid,
        activation_id: Uuid,
    },
}

/// Active identity survives an independent exact-body or content failure. This
/// contains no transcript page, cache fallback, inferred owner or freshness.
#[derive(Debug)]
pub struct OrdinaryHistoryWorkingView {
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub active: Result<ArchiveRecordRead<ArchiveActiveTurnView>>,
    pub active_request: Option<Result<ExactRequestRead>>,
    pub content: Result<ArchiveRecordRead<OrdinaryHistoryWorkingContent>>,
}
#[derive(Debug)]
pub struct OrdinaryHistoryWorkingContent {
    pub conversation: ArchiveConversationView,
    pub latest: ArchiveLatestTurnView,
}

/// Exact original-request content and header, independent of active/latest
/// controls or transcript pages. The original can remain explicitly redacted.
#[derive(Debug)]
pub struct OrdinaryHistoryOriginalView {
    pub conversation: ArchiveConversationView,
    pub original: ExactRequestRead,
}

fn exact_identity(value: ExactRequestRead, identity: &RequestIdentity) -> ExactRequestRead {
    let matches = match &value {
        ExactRequestRead::Present { request, turn, .. } => {
            request.identity == *identity && turn.identity == *identity
        }
        ExactRequestRead::Redacted { request, tombstone } => {
            request.identity == *identity && tombstone.identity == *identity
        }
        ExactRequestRead::RecoveryRequired { .. } => true,
    };
    if matches {
        value
    } else {
        ExactRequestRead::RecoveryRequired {
            reason: RecoveryReason::AuthenticationUnavailable,
        }
    }
}
fn encoded_bytes(value: &impl Serialize) -> Result<usize> {
    serde_json::to_vec(value)
        .map(|bytes| bytes.len())
        .map_err(persist)
}
fn add_bytes(total: &mut usize, size: usize, maximum: usize) -> Result<()> {
    *total = total
        .checked_add(size)
        .filter(|size| *size <= maximum)
        .ok_or_else(|| invalid("The exact history read exceeds its byte budget."))?;
    Ok(())
}
fn exact_bytes(value: &ExactRequestRead) -> Result<usize> {
    let mut bytes = 0;
    match value {
        ExactRequestRead::Present {
            request,
            turn,
            body,
        } => {
            add_bytes(&mut bytes, encoded_bytes(request)?, WORKING_BYTES)?;
            add_bytes(&mut bytes, encoded_bytes(turn)?, WORKING_BYTES)?;
            add_bytes(&mut bytes, body.len(), WORKING_BYTES)?;
        }
        ExactRequestRead::Redacted { request, tombstone } => {
            add_bytes(&mut bytes, encoded_bytes(request)?, WORKING_BYTES)?;
            add_bytes(&mut bytes, encoded_bytes(tombstone)?, WORKING_BYTES)?;
        }
        ExactRequestRead::RecoveryRequired { .. } => {}
    }
    Ok(bytes)
}
fn content_bytes(value: &OrdinaryHistoryWorkingContent) -> Result<usize> {
    let mut bytes = encoded_bytes(&value.conversation.record)?;
    add_bytes(&mut bytes, value.conversation.body.len(), WORKING_BYTES)?;
    if let Some(turn) = &value.latest.turn {
        add_bytes(&mut bytes, encoded_bytes(&turn.record)?, WORKING_BYTES)?;
        add_bytes(&mut bytes, turn.body.len(), WORKING_BYTES)?;
    }
    Ok(bytes)
}
/// Canonical bytes are bounded, not an exact Rust heap allocation measurement.
/// Keep independent active identity first, exact active body next, then content.
fn bound_working_view(view: &mut OrdinaryHistoryWorkingView) -> Result<()> {
    let mut bytes = match &view.active {
        Ok(ArchiveRecordRead::Present(value)) => encoded_bytes(&value.record)?,
        _ => 0,
    };
    let active_cost = match &view.active_request {
        Some(Ok(value)) => {
            exact_bytes(value).and_then(|size| add_bytes(&mut bytes, size, WORKING_BYTES))
        }
        _ => Ok(()),
    };
    if let Err(error) = active_cost {
        view.active_request = Some(Err(error));
    }
    let content_cost = match &view.content {
        Ok(ArchiveRecordRead::Present(value)) => {
            content_bytes(value).and_then(|size| add_bytes(&mut bytes, size, WORKING_BYTES))
        }
        _ => Ok(()),
    };
    if let Err(error) = content_cost {
        view.content = Err(error);
    }
    Ok(())
}

impl CoordinatorService {
    /// Check before any legacy startup recovery write. Legacy means the
    /// authenticated activation and freeze readers both proved absence; format
    /// numbers or missing mutable projections alone never choose this branch.
    pub fn ordinary_history_mode(&self, session: &CoreSession) -> Result<OrdinaryHistoryMode> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        working_copy::check_session(self, session)?;
        let mode = if let Some(value) = self
            .store
            .read_archive_activation_with_dispatch(&gate)
            .map_err(persist)?
        {
            OrdinaryHistoryMode::Activated {
                epoch: value.epoch(),
                activation_id: value.activation_id(),
            }
        } else if let Some(value) = self
            .store
            .read_archive_migration_freeze(&gate)
            .map_err(persist)?
        {
            OrdinaryHistoryMode::Frozen {
                epoch: value.manifest.epoch,
                manifest_digest: value.manifest.digest().map_err(persist)?,
            }
        } else {
            OrdinaryHistoryMode::Legacy
        };
        working_copy::check_session(self, session)?;
        Ok(mode)
    }

    /// Exact domain identity only. Missing historical data stays recovery-only;
    /// there is no map enumeration or fabricated legacy proposal locator.
    pub fn ordinary_history_domain(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        project: Uuid,
        kind: ArchiveDomainKind,
        id: Uuid,
    ) -> Result<ArchiveRecordRead<ArchiveDomainView>> {
        self.ordinary_history_auxiliary_read(session, blobs, project, kind, id, |value| {
            Ok(value.clone())
        })
    }

    /// Reading an older question's original cannot depend on the current latest
    /// turn, active pointer or a visible page. Missing content remains explicit.
    pub fn ordinary_history_original_view(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        project: Uuid,
        conversation: Uuid,
        request: Uuid,
    ) -> Result<ArchiveRecordRead<OrdinaryHistoryOriginalView>> {
        if conversation.is_nil() || request.is_nil() {
            return Err(invalid(
                "Choose an exact conversation and original request.",
            ));
        }
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.ordinary_history_original_view_with_dispatch(
            &gate,
            session,
            blobs,
            project,
            conversation,
            request,
        )
    }

    pub(super) fn ordinary_history_original_view_with_dispatch(
        &self,
        gate: &codeswitch_storage::DispatchGuard,
        session: &CoreSession,
        blobs: &BlobStore,
        project: Uuid,
        conversation: Uuid,
        request: Uuid,
    ) -> Result<ArchiveRecordRead<OrdinaryHistoryOriginalView>> {
        self.store.validate_dispatch_guard(gate).map_err(persist)?;
        self.ordinary_history_scope(session, &[project])?;
        let header = match self
            .store
            .read_archive_conversation(gate, blobs, project, conversation)
            .map_err(persist)?
        {
            ArchiveRecordRead::Present(value) => value,
            ArchiveRecordRead::RecoveryRequired { reason } => {
                return Ok(ArchiveRecordRead::RecoveryRequired { reason })
            }
        };
        let original = self
            .store
            .read_ordinary_archive_request_with_dispatch(gate, blobs, project, request)
            .map_err(persist)?;
        let identity = match &original {
            ExactRequestRead::Present { request, turn, .. }
                if request.identity == turn.identity =>
            {
                &request.identity
            }
            ExactRequestRead::Redacted { request, tombstone }
                if request.identity == tombstone.identity =>
            {
                &request.identity
            }
            ExactRequestRead::RecoveryRequired { .. } => {
                let ExactRequestRead::RecoveryRequired { reason } = original else {
                    unreachable!()
                };
                return Ok(ArchiveRecordRead::RecoveryRequired { reason });
            }
            _ => return Ok(unavailable()),
        };
        if identity.project_id != project
            || identity.conversation_id != conversation
            || identity.request_id != request
        {
            return Ok(unavailable());
        }
        let mut bytes = encoded_bytes(&header.record)?;
        add_bytes(&mut bytes, header.body.len(), WORKING_BYTES)?;
        add_bytes(&mut bytes, exact_bytes(&original)?, WORKING_BYTES)?;
        self.ordinary_history_scope(session, &[project])?;
        Ok(ArchiveRecordRead::Present(OrdinaryHistoryOriginalView {
            conversation: header,
            original,
        }))
    }

    pub fn ordinary_history_working_view(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        project: Uuid,
        conversation: Uuid,
    ) -> Result<OrdinaryHistoryWorkingView> {
        if conversation.is_nil() {
            return Err(invalid("Choose an exact conversation."));
        }
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.ordinary_history_scope(session, &[project])?;
        let active = self
            .store
            .read_archive_active_turn(&gate, project, conversation)
            .map_err(persist);
        let active_request = match &active {
            Ok(ArchiveRecordRead::Present(value)) => {
                value.record.identity.as_ref().map(|identity| {
                    self.store
                        .read_ordinary_archive_request_with_dispatch(
                            &gate,
                            blobs,
                            project,
                            identity.request_id,
                        )
                        .map(|value| exact_identity(value, identity))
                        .map_err(persist)
                })
            }
            _ => None,
        };
        let content = (|| {
            let conversation = match self
                .store
                .read_archive_conversation(&gate, blobs, project, conversation)
                .map_err(persist)?
            {
                ArchiveRecordRead::Present(value) => value,
                ArchiveRecordRead::RecoveryRequired { reason } => {
                    return Ok(ArchiveRecordRead::RecoveryRequired { reason })
                }
            };
            let latest = match self
                .store
                .read_archive_latest_turn(
                    &gate,
                    blobs,
                    project,
                    conversation.record.conversation_id,
                )
                .map_err(persist)?
            {
                ArchiveRecordRead::Present(value) => value,
                ArchiveRecordRead::RecoveryRequired { reason } => {
                    return Ok(ArchiveRecordRead::RecoveryRequired { reason })
                }
            };
            if !fold::same_latest_scope(&conversation, &latest)
                || matches!(&active, Ok(ArchiveRecordRead::Present(value)) if value.epoch != conversation.epoch || value.lifecycle_revision != conversation.lifecycle_revision)
            {
                return Ok(unavailable());
            }
            Ok(ArchiveRecordRead::Present(OrdinaryHistoryWorkingContent {
                conversation,
                latest,
            }))
        })();
        self.ordinary_history_scope(session, &[project])?;
        let mut view = OrdinaryHistoryWorkingView {
            project_id: project,
            conversation_id: conversation,
            active,
            active_request,
            content,
        };
        bound_working_view(&mut view)?;
        Ok(view)
    }
}

#[cfg(test)]
#[path = "ordinary_history_reads_tests.rs"]
pub(super) mod tests;

#[path = "ordinary_history_auxiliary_read.rs"]
mod auxiliary_read;
