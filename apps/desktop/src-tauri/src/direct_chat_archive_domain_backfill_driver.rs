//! Bounded original migration operation using the actual desktop DTO validator.
//! No IPC or startup activation caller is introduced here.
use super::*;
use codeswitch_orchestrator::ordinary_history::OrdinaryHistoryDomainBackfillRun;
use codeswitch_storage::ordinary_archive::{
    ArchiveDomainBackfillProgress, ArchiveDomainBackfillStep,
};

/// This same retained owner is called again after an uncertain reply. Resources
/// and application locks remain held; no error or Drop signals writer release.
pub(in crate::direct_chat::archive_codec) struct OriginBackfillDriver {
    _backend: Backend,
    native: OrdinaryHistoryDomainBackfillRun,
}
impl OriginBackfillDriver {
    pub(in crate::direct_chat::archive_codec) fn open(
        backend: &Backend,
        project: Uuid,
    ) -> Result<Self> {
        let retained = Backend {
            service: Arc::clone(&backend.service),
            session: Arc::clone(&backend.session),
            blobs: Arc::clone(&backend.blobs),
            workspace_root: backend.workspace_root.clone(),
            _application_lock: backend
                ._application_lock
                .try_clone()
                .map_err(|_| "Application ownership is unavailable")?,
        };
        let native = retained
            .service
            .open_ordinary_history_domain_backfill_with_auxiliary(
                &retained.session,
                &retained.blobs,
                project,
                validate_source,
                super::super::auxiliary_origins::validate_source,
            )
            .map_err(|e| e.to_string())?;
        Ok(Self {
            _backend: retained,
            native,
        })
    }
    pub(in crate::direct_chat::archive_codec) fn progress(&self) -> &ArchiveDomainBackfillProgress {
        self.native.progress()
    }
    /// Exactly one original domain is considered per call. Caller cancellation
    /// simply stops stepping; it cannot discard an uncertain original receipt.
    pub(in crate::direct_chat::archive_codec) fn step(
        &mut self,
    ) -> Result<ArchiveDomainBackfillStep> {
        self.native.step().map_err(|e| e.to_string())
    }
}
