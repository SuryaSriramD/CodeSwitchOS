//! Bounded original migration operation using the actual desktop DTO validator.
//! No IPC or startup activation caller is introduced here.
use super::*;
use crate::native_activity::{archive_backfill, resources::Scope, NativeActivity};
use codeswitch_orchestrator::ordinary_history::{
    OrdinaryHistoryDomainBackfillRun, OrdinaryHistoryMode,
};
use codeswitch_storage::ordinary_archive::{
    ArchiveDomainBackfillProgress, ArchiveDomainBackfillStep,
};

/// This same retained owner is called again after an uncertain reply. Resources
/// and application locks remain held; no error or Drop signals writer release.
pub(in crate::direct_chat::archive_codec) struct OriginBackfillDriver<
    Native = OrdinaryHistoryDomainBackfillRun,
> {
    _backend: Backend,
    native: Native,
    activity: archive_backfill::Original,
}
impl OriginBackfillDriver {
    pub(in crate::direct_chat::archive_codec) fn open(
        backend: &Backend,
        activity: &Arc<NativeActivity>,
        project: Uuid,
    ) -> Result<Self> {
        // This exact read does not open a migration or write any content. An
        // absent/activated/corrupt freeze never creates a new activity scope.
        let OrdinaryHistoryMode::Frozen {
            epoch,
            manifest_digest,
        } = backend
            .service
            .ordinary_history_mode(&backend.session)
            .map_err(|e| e.to_string())?
        else {
            return Err("Original frozen archive migration is unavailable".into());
        };
        let activity = archive_backfill::Original::retain(
            activity,
            Scope::ArchiveBackfill {
                project,
                epoch,
                manifest_digest,
            },
            &backend.service,
            &backend.session,
            &backend.blobs,
            &backend._application_lock,
        )?;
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
        activity.verify(native.progress())?;
        Ok(Self {
            _backend: retained,
            native,
            activity,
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
        self.activity.before_step(self.native.progress())?;
        let result = self.native.step().map_err(|e| e.to_string());
        self.activity.verify(self.native.progress())?;
        result
    }
}

// This is a mode of the same original backfill driver/admission, not a second
// native registry. The actual native operation is also retained by Resources.
type SourceSlot =
    Arc<Mutex<Option<codeswitch_orchestrator::ordinary_history::OrdinaryHistorySourceCensus>>>;
impl OriginBackfillDriver {
    pub(in crate::direct_chat::archive_codec) fn open_source_pages(
        backend: &Backend,
        owner: &Arc<NativeActivity>,
        project: Uuid,
    ) -> Result<OriginBackfillDriver<SourceSlot>> {
        Self::source_pages(backend, owner, project, None)
    }
    /// Cold recovery joins the same native family/resource slot as a fresh
    /// census. A saved run ID selects history; it grants no restored lease.
    pub(in crate::direct_chat::archive_codec) fn reopen_source_pages(
        backend: &Backend,
        owner: &Arc<NativeActivity>,
        project: Uuid,
        epoch: Uuid,
        original_run: Uuid,
    ) -> Result<OriginBackfillDriver<SourceSlot>> {
        Self::source_pages(backend, owner, project, Some((epoch, original_run)))
    }
    fn source_pages(
        backend: &Backend,
        owner: &Arc<NativeActivity>,
        project: Uuid,
        original: Option<(Uuid, Uuid)>,
    ) -> Result<OriginBackfillDriver<SourceSlot>> {
        let OrdinaryHistoryMode::Frozen {
            epoch,
            manifest_digest,
        } = backend
            .service
            .ordinary_history_mode(&backend.session)
            .map_err(|e| e.to_string())?
        else {
            return Err("Original frozen archive migration is unavailable".into());
        };
        if original.is_some_and(|(selected_epoch, run)| selected_epoch != epoch || run.is_nil()) {
            return Err("Original frozen archive census is unavailable".into());
        }
        let mut activity = archive_backfill::Original::retain(
            owner,
            Scope::ArchiveBackfill {
                project,
                epoch,
                manifest_digest,
            },
            &backend.service,
            &backend.session,
            &backend.blobs,
            &backend._application_lock,
        )?;
        // Admission and original slot custody precede native opening. A failed
        // open leaves None held; a replacement driver cannot adopt/remint it.
        let slot = activity.retain_source_slot()?;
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
        #[cfg(test)]
        source_tests::before_slot_lock(&slot);
        let mut retained_original = slot
            .lock()
            .map_err(|_| "Original source census is unavailable")?;
        if retained_original.is_some() {
            return Err("Original source census is already occupied".into());
        }
        #[cfg(test)]
        source_tests::before_native_open();
        let native = if let Some((epoch, original_run)) = original {
            retained.service.reopen_ordinary_history_source_census(
                &retained.session,
                &retained.blobs,
                project,
                epoch,
                original_run,
            )
        } else {
            retained.service.open_ordinary_history_source_census(
                &retained.session,
                &retained.blobs,
                project,
            )
        }
        .map_err(|e| e.to_string())?;
        // Store the actual run before the fallible ledger/scope postcheck.
        // Error/poison retains its fixed original recipe in Resources.
        *retained_original = Some(native);
        #[cfg(test)]
        source_tests::after_native_install(&activity);
        activity.verify_source(
            retained_original
                .as_ref()
                .expect("installed original")
                .progress(),
        )?;
        drop(retained_original);
        Ok(OriginBackfillDriver {
            _backend: retained,
            native: slot,
            activity,
        })
    }
}
impl OriginBackfillDriver<SourceSlot> {
    pub(in crate::direct_chat::archive_codec) fn source_progress(
        &self,
    ) -> Result<codeswitch_storage::ordinary_archive::ArchiveSourceCensusProgress> {
        self.activity.verify_source_slot(&self.native)?;
        let slot = self
            .native
            .lock()
            .map_err(|_| "Original source census is unavailable")?;
        let native = slot
            .as_ref()
            .ok_or("Original source census is unavailable")?;
        self.activity.verify_source(native.progress())?;
        Ok(native.progress().clone())
    }
    pub(in crate::direct_chat::archive_codec) fn step_source_pages(
        &mut self,
    ) -> Result<codeswitch_storage::ordinary_archive::ArchiveSourceCensusStep> {
        self.activity.verify_source_slot(&self.native)?;
        let mut slot = self
            .native
            .lock()
            .map_err(|_| "Original source census is unavailable")?;
        let native = slot
            .as_mut()
            .ok_or("Original source census is unavailable")?;
        self.activity.before_source_step(native.progress())?;
        let result = native.step().map_err(|e| e.to_string());
        self.activity.verify_source(native.progress())?;
        result
    }
}

#[cfg(test)]
#[path = "direct_chat_archive_source_census_tests.rs"]
mod source_tests;
