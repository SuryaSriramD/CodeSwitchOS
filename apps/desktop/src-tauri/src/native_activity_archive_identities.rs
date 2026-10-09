//! Actual cached migration owner retained in the setup-created native ledger.
//! Ticket loss leaves source index, pending recipes and exact resources held.
use super::{
    resources::{Resources, Scope},
    *,
};
use crate::application_lock::ApplicationLockLease;
use codeswitch_orchestrator::{
    execution::CoreSession, ordinary_history::OrdinaryHistoryIdentityMigration,
    service::CoordinatorService,
};
use codeswitch_storage::{
    ordinary_archive::{ArchiveIdentityRunPhase, ArchiveIdentityRunStep},
    BlobStore,
};
use std::sync::Weak;

pub(crate) struct Task {
    resources: Arc<Resources>,
    owner: Weak<NativeActivity>,
    epoch: Uuid,
    manifest: String,
    generation: u64,
    slot: Mutex<Slot>,
}
struct Slot {
    opened: bool,
    native: Option<OrdinaryHistoryIdentityMigration>,
}
pub(crate) struct Original {
    ticket: Ticket,
    task: Arc<Task>,
}
impl Original {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn retain(
        owner: &Arc<NativeActivity>,
        epoch: Uuid,
        manifest: String,
        service: &Arc<CoordinatorService>,
        core: &Arc<CoreSession>,
        blobs: &Arc<BlobStore>,
        locks: &ApplicationLockLease,
    ) -> Result<Self> {
        let mut ticket = owner.admit(Family::ArchiveIdentities, epoch)?;
        let resources = ticket.bind_original(
            service,
            core,
            blobs,
            locks,
            Scope::ArchiveIdentities {
                epoch,
                manifest_digest: manifest.clone(),
            },
        )?;
        let task = Arc::new(Task {
            resources,
            owner: Arc::downgrade(owner),
            epoch,
            manifest,
            generation: ticket.generation,
            slot: Mutex::new(Slot {
                opened: false,
                native: None,
            }),
        });
        {
            let mut inner = owner.lock()?;
            ticket.exact(&mut inner)?;
            // One global frozen pass per app instance. A different epoch cannot
            // bypass an unfinished/lost cached owner or its retained index bound.
            if inner.capture.is_some() || !inner.archive_identities.is_empty() {
                return Err(UNAVAILABLE.into());
            }
            next(&mut inner)?;
            inner.archive_identities.insert(epoch, Arc::clone(&task));
        }
        ticket.begin()?;
        Ok(Self { ticket, task })
    }
    pub(crate) fn open(&mut self) -> Result<()> {
        let mut slot = self.task.slot.lock().map_err(|_| UNAVAILABLE)?;
        self.before()?;
        if slot.opened {
            return Err(UNAVAILABLE.into());
        }
        slot.opened = true;
        // Ledger custody and spent open are installed before parsing originals.
        let native = self
            .task
            .resources
            .service()
            .open_ordinary_history_identity_migration(self.task.resources.session())
            .map_err(|e| e.to_string())?;
        if native.epoch() != self.task.epoch || native.manifest_digest() != self.task.manifest {
            return Err(UNAVAILABLE.into());
        }
        slot.native = Some(native);
        Ok(())
    }
    fn before(&self) -> Result<()> {
        let mut inner = self.ticket.owner.lock()?;
        if !self.ticket.exact(&mut inner)?.attempted
            || !inner
                .archive_identities
                .get(&self.task.epoch)
                .is_some_and(|task| Arc::ptr_eq(task, &self.task))
            || !inner
                .resources
                .get(&(Family::ArchiveIdentities, self.task.epoch))
                .is_some_and(|r| Arc::ptr_eq(r, &self.task.resources))
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        Ok(())
    }
    pub(crate) fn step(&mut self) -> Result<ArchiveIdentityRunStep> {
        let mut slot = self.task.slot.lock().map_err(|_| UNAVAILABLE)?;
        // No ledger lock crosses native Store work. Existing admitted steps
        // invalidate collection observations before any source/receipt access.
        self.before()?;
        slot.native
            .as_mut()
            .ok_or(UNAVAILABLE)?
            .step()
            .map_err(|e| e.to_string())
    }
}
impl Task {
    fn observe(&self) -> Result<Option<ArchiveIdentityRunPhase>> {
        let slot = self.slot.try_lock().map_err(|_| UNAVAILABLE)?;
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let inner = owner.lock()?;
        let entry = inner
            .entries
            .get(&(Family::ArchiveIdentities, self.epoch))
            .ok_or(UNAVAILABLE)?;
        if entry.generation != self.generation
            || !entry.attempted
            || !inner
                .archive_identities
                .get(&self.epoch)
                .is_some_and(|task| std::ptr::eq(task.as_ref(), self))
            || !inner
                .resources
                .get(&(Family::ArchiveIdentities, self.epoch))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(slot
            .native
            .as_ref()
            .map(OrdinaryHistoryIdentityMigration::phase))
    }
}
/// Exact family observation only. Even CompleteIdentityCoverage remains held;
/// missing/open-failed/poisoned state can never be reported as native absence.
pub(crate) struct IdentitiesObservation {
    activity: Observation,
    tasks: Vec<(Arc<Task>, Option<ArchiveIdentityRunPhase>)>,
}
#[allow(dead_code)] // Full native collection and activation remain unavailable.
impl Collection {
    pub(crate) fn observe_archive_identities(&self) -> Result<IdentitiesObservation> {
        let activity = self.observe()?;
        let tasks = {
            let inner = self.owner.lock()?;
            if inner
                .entries
                .values()
                .filter(|v| v.family == Family::ArchiveIdentities)
                .count()
                != inner.archive_identities.len()
            {
                return Err(UNAVAILABLE.into());
            }
            inner
                .archive_identities
                .values()
                .cloned()
                .collect::<Vec<_>>()
        };
        let tasks = tasks
            .into_iter()
            .map(|task| task.observe().map(|view| (task, view)))
            .collect::<Result<Vec<_>>>()?;
        self.revalidate(&activity)?;
        Ok(IdentitiesObservation { activity, tasks })
    }
    pub(crate) fn revalidate_archive_identities(&self, old: &IdentitiesObservation) -> Result<()> {
        self.revalidate(&old.activity)?;
        for (task, view) in &old.tasks {
            if task.observe()? != *view {
                return Err(UNAVAILABLE.into());
            }
        }
        self.revalidate(&old.activity)
    }
}
#[cfg(test)]
#[path = "native_activity_archive_identities_tests.rs"]
mod tests;
