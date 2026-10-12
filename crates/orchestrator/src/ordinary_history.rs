//! Project-scoped archive observations. These reads never claim a request,
//! activate migration, reconstruct a live owner or release a writer.
use crate::{execution::CoreSession, service::CoordinatorService, working_copy, Error, Result};
use codeswitch_storage::{
    ordinary_archive::{
        ArchiveActiveTurnView, ArchiveCatalogPage, ArchiveCatalogQuery, ArchiveConversationView,
        ArchiveLatestTurnView, ArchiveRecordRead, ArchiveTurnPage, ArchiveTurnPageRequest,
        ExactRequestRead, RecoveryReason,
    },
    BlobStore,
};
use std::collections::BTreeSet;
use uuid::Uuid;

#[path = "ordinary_history_checkpoint.rs"]
mod checkpoint;
pub use checkpoint::{OrdinaryCheckpointSearch, OrdinaryCheckpointSelection};

#[path = "ordinary_history_turn_original.rs"]
mod turn_original;

#[path = "ordinary_history_identity_migration.rs"]
mod identity_migration;
pub use identity_migration::OrdinaryHistoryIdentityMigration;

#[path = "ordinary_history_identity.rs"]
mod identity;

#[path = "ordinary_history_evaluation_read.rs"]
mod evaluation_read;
pub use evaluation_read::OrdinaryHistoryEvaluationSource;

#[path = "ordinary_history_domains.rs"]
mod domains;
pub use domains::{
    DomainOriginNativeRun, OrdinaryHistoryAuxiliaryValidator, OrdinaryHistoryDomainBackfillRun,
    OrdinaryHistoryDomainBackfillSource, OrdinaryHistoryDomainBackfillValidator,
    OrdinaryHistoryDomainUpdateSource, OrdinaryHistoryRequestDomain,
    PreparedOrdinaryHistoryAuxiliaryBackfill, PreparedOrdinaryHistoryDomainBackfill,
    PreparedOrdinaryHistoryDomainUpdate,
};

#[path = "ordinary_history_append.rs"]
mod append;
pub use append::{
    NativeOrdinaryOutputBatch, NativeOrdinaryOutputChildSource, NativeOrdinaryOutputCodec,
    NativeOrdinaryOutputEvidenceProgress, NativeOrdinaryOutputInspection, NativeOrdinaryRequest,
    NativeOrdinarySend, NativeOrdinarySendControl, NativeOrdinarySendObservation,
    NativeOrdinarySendStarts, OrdinaryOutputCodecBody, OrdinaryOutputCodecInput,
    OrdinarySendBookkeeping, OrdinarySendDisposition, OrdinarySendStartEntry,
    OrdinarySendStartStage, OrdinaryStartupCleanup, OrdinaryStartupOutput, OrdinaryStartupProgress,
    PreparedNativeOrdinaryOutputChild, PreparedOrdinaryHistoryAppend, PreparedOrdinaryStartup,
};

#[path = "ordinary_history_reads.rs"]
mod reads;
pub use reads::{
    OrdinaryHistoryFoldRequest, OrdinaryHistoryMode, OrdinaryHistoryOriginalView,
    OrdinaryHistoryWorkingContent, OrdinaryHistoryWorkingView,
};

#[path = "ordinary_history_mutation.rs"]
mod mutation;
pub use mutation::{
    OrdinaryHistoryUpdateContent, OrdinaryHistoryUpdateSource, PreparedOrdinaryHistoryUpdate,
};

#[cfg(test)]
#[path = "ordinary_history_publication_tests.rs"]
mod publication_tests;

/// Native-only request. The renderer cannot supply a catalog or an access grant.
#[derive(Clone, Debug)]
pub struct OrdinaryHistoryRequest {
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub original_request_id: Option<Uuid>,
    pub limit: usize,
    pub cursor: Option<String>,
}

/// Independently authenticated operation observations and a bounded closed-turn
/// page captured beneath one dispatch gate. Page absence is never inactivity.
#[derive(Debug)]
pub struct OrdinaryHistoryView {
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub active: ArchiveRecordRead<ArchiveActiveTurnView>,
    /// Failure to read a body does not erase its authenticated active identity.
    pub active_request: Option<Result<ExactRequestRead>>,
    pub requested: Option<Result<ExactRequestRead>>,
    pub content: Result<ArchiveRecordRead<OrdinaryHistoryContent>>,
}
#[derive(Debug)]
pub struct OrdinaryHistoryContent {
    pub conversation: ArchiveConversationView,
    pub latest: ArchiveLatestTurnView,
    pub history: ArchiveTurnPage,
}

fn persist(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}
fn invalid(message: &str) -> Error {
    Error::InvalidInput(message.into())
}
fn unavailable<T>() -> ArchiveRecordRead<T> {
    ArchiveRecordRead::RecoveryRequired {
        reason: RecoveryReason::AuthenticationUnavailable,
    }
}

impl CoordinatorService {
    // Caller holds this Store's dispatch guard for the complete read. Catalog
    // and lifecycle authorization must happen before searching or loading blobs.
    fn ordinary_history_scope(&self, session: &CoreSession, projects: &[Uuid]) -> Result<()> {
        if projects.is_empty()
            || projects.len() > 64
            || projects.iter().any(Uuid::is_nil)
            || projects.iter().collect::<BTreeSet<_>>().len() != projects.len()
        {
            return Err(invalid(
                "Choose between one and 64 distinct saved projects.",
            ));
        }
        working_copy::check_session(self, session)?;
        let catalog = self.project_catalog(session)?;
        for project in projects {
            if !catalog
                .projects
                .iter()
                .any(|saved| saved.id == project.to_string())
            {
                return Err(Error::Permission(
                    "This project is no longer available.".into(),
                ));
            }
            crate::project_lifecycle::active_project_fence(&self.store, *project)?;
        }
        Ok(())
    }

    pub fn ordinary_history_catalog(
        &self,
        session: &CoreSession,
        query: &ArchiveCatalogQuery,
    ) -> Result<ArchiveRecordRead<ArchiveCatalogPage>> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.ordinary_history_scope(session, &query.project_ids)?;
        self.store
            .archive_catalog_page(&gate, query)
            .map_err(persist)
    }

    /// Original-request recovery has no fallback to visible transcript rows or
    /// an absent catalog entry. Every unsuccessful exact read stays recovery-only.
    pub fn ordinary_history_request(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        project: Uuid,
        request: Uuid,
    ) -> Result<ExactRequestRead> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.ordinary_history_scope(session, &[project])?;
        self.store
            .read_ordinary_archive_request_with_dispatch(&gate, blobs, project, request)
            .map_err(persist)
    }

    pub fn ordinary_history_view(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        request: &OrdinaryHistoryRequest,
    ) -> Result<OrdinaryHistoryView> {
        if request.conversation_id.is_nil()
            || request.original_request_id.is_some_and(|id| id.is_nil())
            || !(1..=100).contains(&request.limit)
        {
            return Err(invalid(
                "Choose an exact conversation and between one and 100 history turns.",
            ));
        }
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.ordinary_history_view_with_dispatch(&gate, session, blobs, request)
    }

    fn ordinary_history_view_with_dispatch(
        &self,
        gate: &codeswitch_storage::DispatchGuard,
        session: &CoreSession,
        blobs: &BlobStore,
        request: &OrdinaryHistoryRequest,
    ) -> Result<OrdinaryHistoryView> {
        self.store.validate_dispatch_guard(gate).map_err(persist)?;
        self.ordinary_history_scope(session, &[request.project_id])?;
        let active = self
            .store
            .read_archive_active_turn(gate, request.project_id, request.conversation_id)
            .map_err(persist)?;
        let active_request = match &active {
            ArchiveRecordRead::Present(view) => view.record.identity.as_ref().map(|identity| {
                let value = self
                    .store
                    .read_ordinary_archive_request_with_dispatch(
                        gate,
                        blobs,
                        request.project_id,
                        identity.request_id,
                    )
                    .map_err(persist)?;
                match &value {
                    ExactRequestRead::Present {
                        request: original,
                        turn,
                        ..
                    } if original.identity != *identity || turn.identity != *identity => {
                        Ok(ExactRequestRead::RecoveryRequired {
                            reason: RecoveryReason::AuthenticationUnavailable,
                        })
                    }
                    _ => Ok(value),
                }
            }),
            ArchiveRecordRead::RecoveryRequired { .. } => None,
        };
        let requested = request.original_request_id.map(|id| {
            let value = self.store.read_ordinary_archive_request_with_dispatch(gate, blobs, request.project_id, id).map_err(persist)?;
            if matches!(&value, ExactRequestRead::Present { request: original, .. } | ExactRequestRead::Redacted { request: original, .. } if original.identity.conversation_id != request.conversation_id) {
                return Ok(ExactRequestRead::RecoveryRequired { reason: RecoveryReason::AuthenticationUnavailable });
            }
            Ok(value)
        });
        let content = (|| {
            macro_rules! read {
                ($value:expr) => {
                    match $value.map_err(persist)? {
                        ArchiveRecordRead::Present(value) => value,
                        ArchiveRecordRead::RecoveryRequired { reason } => {
                            return Ok(ArchiveRecordRead::RecoveryRequired { reason })
                        }
                    }
                };
            }
            let conversation = read!(self.store.read_archive_conversation(
                gate,
                blobs,
                request.project_id,
                request.conversation_id
            ));
            let latest = read!(self.store.read_archive_latest_turn(
                gate,
                blobs,
                request.project_id,
                request.conversation_id
            ));
            if conversation.epoch != latest.epoch
                || conversation.lifecycle_revision != latest.lifecycle_revision
                || conversation.revision != latest.conversation_revision
                || matches!(&active, ArchiveRecordRead::Present(active) if active.epoch != conversation.epoch || active.lifecycle_revision != conversation.lifecycle_revision)
            {
                return Ok(unavailable());
            }
            let history = read!(self.store.archive_turn_page(
                gate,
                blobs,
                &ArchiveTurnPageRequest {
                    project_id: request.project_id,
                    conversation_id: request.conversation_id,
                    limit: request.limit,
                    cursor: request.cursor.clone(),
                }
            ));
            // Failed or oversized history remains separate from the original
            // active identity and exact-request recovery; no bytes are truncated.
            let mut bytes = conversation.body.len();
            let sizes = latest
                .turn
                .iter()
                .map(|turn| turn.body.len())
                .chain(history.turns.iter().map(|turn| turn.body.len()))
                .chain(active_request.iter().chain(requested.iter()).filter_map(
                    |value| match value {
                        Ok(ExactRequestRead::Present { body, .. }) => Some(body.len()),
                        _ => None,
                    },
                ));
            for size in sizes {
                bytes = bytes
                    .checked_add(size)
                    .ok_or_else(|| invalid("History read exceeds the response budget."))?;
            }
            if bytes > 16 * 1024 * 1024 {
                return Err(invalid("History read exceeds 16 MiB. Request a smaller page or inspect the original request separately."));
            }
            Ok(ArchiveRecordRead::Present(OrdinaryHistoryContent {
                conversation,
                latest,
                history,
            }))
        })();
        Ok(OrdinaryHistoryView {
            project_id: request.project_id,
            conversation_id: request.conversation_id,
            active,
            active_request,
            requested,
            content,
        })
    }
}

#[cfg(test)]
#[path = "ordinary_history_tests.rs"]
mod tests;

#[path = "ordinary_history_source_census.rs"]
mod source_census;
pub use source_census::OrdinaryHistorySourceCensus;
