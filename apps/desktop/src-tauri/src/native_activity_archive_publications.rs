//! Custody of the actual pending archive containers, in the original app ledger.
//! No serialized recipe, status, phase or empty durable table constructs this join.
use super::{
    resources::{Resources, Scope},
    *,
};
use crate::application_lock::ApplicationLockLease;
use crate::direct_chat::{ArchivePendingPublications, ArchivePendingSnapshot};
use codeswitch_orchestrator::{execution::CoreSession, service::CoordinatorService};
use codeswitch_storage::BlobStore;
use std::sync::Weak;

pub(crate) struct Admission {
    ticket: Ticket,
    resources: Arc<Resources>,
}
/// Kept separately by ChatService. Losing it keeps the actual pending container
/// and its original Send/process/resources in the ledger, marked recovery-only.
pub(crate) struct Owner {
    retained: Option<(Ticket, Arc<Resources>)>,
}
/// The container has weak back-links, so ledger -> resources -> container never
/// cycles back into the ledger. This cannot be reconstructed from a saved ID.
pub(crate) struct Link {
    owner: Weak<NativeActivity>,
    resources: Weak<Resources>,
    original: Uuid,
    generation: u64,
}
impl Admission {
    pub(crate) fn retain(
        owner: &Arc<NativeActivity>,
        original: Uuid,
        service: &Arc<CoordinatorService>,
        session: &Arc<CoreSession>,
        blobs: &Arc<BlobStore>,
        locks: &ApplicationLockLease,
    ) -> Result<Self> {
        let mut ticket = owner.admit(Family::ArchivePublications, original)?;
        let resources =
            ticket.bind_original(service, session, blobs, locks, Scope::ArchivePublications)?;
        Ok(Self { ticket, resources })
    }
    pub(crate) fn link(&self) -> Link {
        Link {
            owner: Arc::downgrade(&self.ticket.owner),
            resources: Arc::downgrade(&self.resources),
            original: self.ticket.original,
            generation: self.ticket.generation,
        }
    }
    pub(crate) fn install(
        mut self,
        pending: Arc<Mutex<ArchivePendingPublications>>,
    ) -> Result<Owner> {
        // Check the actual container's original weak binding before taking the
        // activity mutex (the producer lock order is pending -> activity).
        let pending_guard = pending.try_lock().map_err(|_| UNAVAILABLE)?;
        if !pending_guard.activity_matches(
            &self.link(),
            self.resources.service(),
            self.resources.session(),
            self.resources.blobs(),
        ) {
            return Err(UNAVAILABLE.into());
        }
        {
            let mut inner = self.ticket.owner.lock()?;
            if self.ticket.exact(&mut inner)?.attempted
                || !inner
                    .resources
                    .get(&(Family::ArchivePublications, self.ticket.original))
                    .is_some_and(|v| Arc::ptr_eq(v, &self.resources))
            {
                return Err(UNAVAILABLE.into());
            }
            self.resources
                .archive_publications
                .set(Arc::clone(&pending))
                .map_err(|_| UNAVAILABLE)?;
            next(&mut inner)?;
        }
        drop(pending_guard);
        self.ticket.begin()?;
        Ok(Owner {
            retained: Some((self.ticket, self.resources)),
        })
    }
}
impl Owner {
    /// Called only after actual ChatService startup recovery has returned.
    /// Until then even an installed empty container remains a held obligation.
    pub(crate) fn startup_complete(&self) -> Result<()> {
        let Some((ticket, resources)) = &self.retained else {
            #[cfg(test)]
            return Ok(());
            #[cfg(not(test))]
            return Err(UNAVAILABLE.into());
        };
        let mut inner = ticket.owner.lock()?;
        if !ticket.exact(&mut inner)?.attempted
            || resources.archive_publications.get().is_none()
            || !inner
                .resources
                .get(&(ticket.family, ticket.original))
                .is_some_and(|r| Arc::ptr_eq(r, resources))
            || resources
                .archive_publications_ready
                .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        resources
            .archive_publications_ready
            .store(true, std::sync::atomic::Ordering::Release);
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn fixture() -> Self {
        Self { retained: None }
    }
}
impl Link {
    pub(crate) fn same_original(&self, other: &Self) -> bool {
        self.original == other.original
            && self.generation == other.generation
            && Weak::ptr_eq(&self.owner, &other.owner)
            && Weak::ptr_eq(&self.resources, &other.resources)
    }

    fn before(&self, new: bool) -> Result<()> {
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let resources = self.resources.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        let key = (Family::ArchivePublications, self.original);
        if (new && inner.capture.is_some())
            || !inner.entries.get(&key).is_some_and(|e| {
                e.generation == self.generation && e.state == State::Held && e.attempted
            })
            || !inner
                .resources
                .get(&key)
                .is_some_and(|r| Arc::ptr_eq(r, &resources))
            || resources.archive_publications.get().is_none()
            || !resources
                .archive_publications_ready
                .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        Ok(())
    }
    pub(crate) fn before_new(&self) -> Result<()> {
        self.before(true)
    }
    pub(crate) fn before_existing(&self) -> Result<()> {
        self.before(false)
    }
    pub(crate) fn note_negative(&self) {
        let _ = self.before(false);
    }
}

struct Member {
    pending: Arc<Mutex<ArchivePendingPublications>>,
    snapshot: ArchivePendingSnapshot,
}
/// Observation of this fixed producer only. All other missing coverage and
/// persisted original-owner reconciliation remain separate prerequisites.
pub(crate) struct PublicationsObservation {
    activity: Observation,
    members: Vec<Member>,
    empty: bool,
}
#[allow(dead_code)] // No activation collector until every mandatory producer joins.
impl Collection {
    pub(crate) fn observe_archive_publications(&self) -> Result<PublicationsObservation> {
        let activity = self.observe()?;
        let mut members = Vec::new();
        let mut empty = true;
        // Never hold the activity mutex while waiting on a pending container.
        // Producers hold pending first, then briefly invalidate activity.
        for entry in activity
            .entries
            .iter()
            .filter(|e| e.family == Family::ArchivePublications)
        {
            let resources = activity
                .resources
                .get(&(entry.family, entry.original))
                .ok_or(UNAVAILABLE)?;
            let pending = resources.archive_publications.get().ok_or(UNAVAILABLE)?;
            let snapshot = pending
                .try_lock()
                .map_err(|_| UNAVAILABLE)?
                .activity_snapshot();
            empty &= entry.state == State::Held
                && entry.attempted
                && snapshot.is_empty()
                && resources
                    .archive_publications_ready
                    .load(std::sync::atomic::Ordering::Acquire);
            members.push(Member {
                pending: Arc::clone(pending),
                snapshot,
            });
        }
        self.revalidate(&activity)?;
        Ok(PublicationsObservation {
            activity,
            members,
            empty,
        })
    }
    /// True describes only all original, still-held registered containers. A lost
    /// owner, missing container or locked/poisoned mutex cannot become absence.
    /// This is not a backup/activation capability and does not clear MissingCoverage.
    pub(crate) fn archive_publications_empty(
        &self,
        observed: &PublicationsObservation,
    ) -> Result<bool> {
        self.revalidate(&observed.activity)?;
        for member in &observed.members {
            if member
                .pending
                .try_lock()
                .map_err(|_| UNAVAILABLE)?
                .activity_snapshot()
                != member.snapshot
            {
                return Err(UNAVAILABLE.into());
            }
        }
        self.revalidate(&observed.activity)?;
        Ok(observed.empty)
    }
}

/// Native guards retained through the fixed reviewer outbound action. Producers
/// use pending -> activity; this reverse observation only uses try_lock, so a
/// queued producer always causes refusal instead of a wait under the ledger.
#[must_use]
pub(super) struct ReviewerPriority<'a> {
    _pending: Vec<std::sync::MutexGuard<'a, ArchivePendingPublications>>,
}
pub(super) fn reviewer_priority<'a>(
    activity: &Arc<NativeActivity>,
    inner: &'a Inner,
    service: &Arc<CoordinatorService>,
    session: &Arc<CoreSession>,
    blobs: &Arc<BlobStore>,
    locks: &ApplicationLockLease,
) -> Result<ReviewerPriority<'a>> {
    if inner.capture.is_some() || inner.entries.len() > LIMIT || inner.resources.len() > LIMIT {
        return Err(UNAVAILABLE.into());
    }
    for (key, resource) in &inner.resources {
        if key.0 != Family::ArchivePublications
            && (resource.archive_publications.get().is_some()
                || resource
                    .archive_publications_ready
                    .load(std::sync::atomic::Ordering::Acquire))
        {
            return Err(UNAVAILABLE.into());
        }
    }
    // Reverse custody matters: a surviving resource is never omitted merely
    // because its public activity entry is missing.
    for key in inner
        .resources
        .keys()
        .filter(|(family, _)| *family == Family::ArchivePublications)
    {
        if !inner.entries.contains_key(key) {
            return Err(UNAVAILABLE.into());
        }
    }
    let mut held = Vec::new();
    for (key, entry) in inner
        .entries
        .iter()
        .filter(|((family, _), _)| *family == Family::ArchivePublications)
    {
        let resources = inner.resources.get(key).ok_or(UNAVAILABLE)?;
        if entry.family != key.0
            || entry.original != key.1
            || entry.state != State::Held
            || !entry.attempted
            || !resources
                .archive_publications_ready
                .load(std::sync::atomic::Ordering::Acquire)
            || !Arc::ptr_eq(resources.service(), service)
            || !Arc::ptr_eq(resources.session(), session)
            || !Arc::ptr_eq(resources.blobs(), blobs)
        {
            return Err(UNAVAILABLE.into());
        }
        runtime_inspection::same_leases(resources.application_lock(), locks)?;
        let pending = resources.archive_publications.get().ok_or(UNAVAILABLE)?;
        let guard = pending.try_lock().map_err(|_| UNAVAILABLE)?;
        runtime_inspection::same_leases(
            guard.reviewer_application_lock(),
            resources.application_lock(),
        )?;
        let link = Link {
            owner: Arc::downgrade(activity),
            resources: Arc::downgrade(resources),
            original: entry.original,
            generation: entry.generation,
        };
        if !guard.activity_matches(&link, service, session, blobs) || guard.reviewer_foreground()? {
            return Err(UNAVAILABLE.into());
        }
        held.push(guard);
    }
    Ok(ReviewerPriority { _pending: held })
}
#[cfg(test)]
pub(crate) fn test_reviewer_priority(
    activity: &Arc<NativeActivity>,
    service: &Arc<CoordinatorService>,
    session: &Arc<CoreSession>,
    blobs: &Arc<BlobStore>,
    locks: &ApplicationLockLease,
) -> Result<()> {
    let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
    let held = reviewer_priority(activity, &inner, service, session, blobs, locks)?;
    for resources in inner
        .resources
        .values()
        .filter(|resources| resources.archive_publications.get().is_some())
    {
        if resources
            .archive_publications
            .get()
            .unwrap()
            .try_lock()
            .is_ok()
        {
            return Err(UNAVAILABLE.into());
        }
    }
    drop(held);
    Ok(())
}
