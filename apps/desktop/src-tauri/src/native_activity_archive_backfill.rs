//! One original historical archive pass in the existing app-instance ledger.
//! Completion is historical accounting only; no path retires this live owner.
use super::{
    resources::{Resources, Scope},
    *,
};
use crate::application_lock::ApplicationLockLease;
use codeswitch_orchestrator::{execution::CoreSession, service::CoordinatorService};
use codeswitch_storage::{ordinary_archive::ArchiveDomainBackfillProgress, BlobStore};

pub(crate) type SourceCensusSlot =
    Arc<Mutex<Option<codeswitch_orchestrator::ordinary_history::OrdinaryHistorySourceCensus>>>;

pub(crate) struct Original {
    ticket: Ticket,
    resources: Arc<Resources>,
    scope: Scope,
}

impl Original {
    /// The exact authenticated frozen descriptor is selected before this call.
    /// Admission closes before cloning resources or opening the full census.
    /// Project is this family's native operation key, never a fabricated request.
    pub(crate) fn retain(
        owner: &Arc<NativeActivity>,
        scope: Scope,
        service: &Arc<CoordinatorService>,
        session: &Arc<CoreSession>,
        blobs: &Arc<BlobStore>,
        application_lock: &ApplicationLockLease,
    ) -> Result<Self> {
        let Scope::ArchiveBackfill { project, .. } = &scope else {
            return Err(UNAVAILABLE.into());
        };
        let mut ticket = owner.admit(Family::ArchiveBackfill, *project)?;
        let resources =
            ticket.bind_original(service, session, blobs, application_lock, scope.clone())?;
        ticket.begin()?;
        Ok(Self {
            ticket,
            resources,
            scope,
        })
    }

    /// Retain the actual source run slot in this family's original Resources
    /// before opening any source. The OnceLock also spends the only open.
    pub(crate) fn retain_source_slot(&mut self) -> Result<SourceCensusSlot> {
        let mut inner = self.ticket.owner.lock()?;
        self.ticket.exact(&mut inner)?;
        // Frozen source ranges are application-wide. A different project key
        // must not allocate another cache or bypass a lost source operation.
        if inner.resources.iter().any(|((family, _), resource)| {
            *family == Family::ArchiveBackfill && resource.archive_source_census.get().is_some()
        }) {
            return Err(UNAVAILABLE.into());
        }
        let slot = Arc::new(Mutex::new(None));
        next(&mut inner)?;
        self.resources
            .archive_source_census
            .set(Arc::clone(&slot))
            .map_err(|_| UNAVAILABLE)?;
        Ok(slot)
    }
    #[cfg(test)]
    pub(crate) fn poison_source_ledger_for_test(&self) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _original = self.ticket.owner.inner.lock().unwrap();
            panic!("disposable census ledger poison");
        }));
    }
    pub(crate) fn verify_source_slot(&self, slot: &SourceCensusSlot) -> Result<()> {
        if !self
            .resources
            .archive_source_census
            .get()
            .is_some_and(|original| Arc::ptr_eq(original, slot))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn bound_source(
        &self,
        inner: &mut Inner,
        progress: &codeswitch_storage::ordinary_archive::ArchiveSourceCensusProgress,
    ) -> Result<()> {
        if self.scope
            != (Scope::ArchiveBackfill {
                project: progress.project_id,
                epoch: progress.epoch,
                manifest_digest: progress.manifest_digest.clone(),
            })
            || !self.ticket.exact(inner)?.attempted
            || !inner
                .resources
                .get(&(Family::ArchiveBackfill, self.ticket.original))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
            || self.resources.archive_source_census.get().is_none()
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    pub(crate) fn verify_source(
        &self,
        progress: &codeswitch_storage::ordinary_archive::ArchiveSourceCensusProgress,
    ) -> Result<()> {
        let mut inner = self.ticket.owner.lock()?;
        self.bound_source(&mut inner, progress)
    }
    pub(crate) fn before_source_step(
        &mut self,
        progress: &codeswitch_storage::ordinary_archive::ArchiveSourceCensusProgress,
    ) -> Result<()> {
        let mut inner = self.ticket.owner.lock()?;
        self.bound_source(&mut inner, progress)?;
        next(&mut inner)?;
        Ok(())
    }

    fn bound(&self, inner: &mut Inner, progress: &ArchiveDomainBackfillProgress) -> Result<()> {
        if self.scope
            != (Scope::ArchiveBackfill {
                project: progress.project_id,
                epoch: progress.epoch,
                manifest_digest: progress.manifest_digest.clone(),
            })
            || !self.ticket.exact(inner)?.attempted
            || !inner
                .resources
                .get(&(Family::ArchiveBackfill, self.ticket.original))
                .is_some_and(|resource| Arc::ptr_eq(resource, &self.resources))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }

    pub(crate) fn verify(&self, progress: &ArchiveDomainBackfillProgress) -> Result<()> {
        let mut inner = self.ticket.owner.lock()?;
        self.bound(&mut inner, progress)
    }

    /// Existing admitted work stays visible even if collection has closed new
    /// admission. Any attempt invalidates its prior observation, including a
    /// failed or lost-ACK step. No ledger lock is held across Store/callback IO.
    pub(crate) fn before_step(&mut self, progress: &ArchiveDomainBackfillProgress) -> Result<()> {
        let mut inner = self.ticket.owner.lock()?;
        self.bound(&mut inner, progress)?;
        next(&mut inner)?;
        Ok(())
    }
}
// Ticket::drop retains LostRecoveryRequired and the same resources in the
// existing ledger. There is deliberately no completion/retirement constructor.

#[cfg(test)]
#[path = "native_activity_archive_backfill_tests.rs"]
mod tests;
