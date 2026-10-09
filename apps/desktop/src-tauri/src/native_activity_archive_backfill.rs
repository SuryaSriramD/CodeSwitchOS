//! One original historical archive pass in the existing app-instance ledger.
//! Completion is historical accounting only; no path retires this live owner.
use super::{
    resources::{Resources, Scope},
    *,
};
use crate::application_lock::ApplicationLockLease;
use codeswitch_orchestrator::{execution::CoreSession, service::CoordinatorService};
use codeswitch_storage::{ordinary_archive::ArchiveDomainBackfillProgress, BlobStore};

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
