//! Concrete original IDE process/threads. No status or UUID can construct one.
use super::*;
use crate::ide_workspace::{
    services::owner::{Owner, View},
    ServiceStart,
};
const SERVICES: usize = 12;

pub(crate) fn admit(
    activity: &Arc<NativeActivity>,
    runtime: &Arc<Mutex<crate::DesktopRuntime>>,
    request: ServiceStart,
) -> Result<Arc<Owner>> {
    let original = Uuid::new_v4();
    let mut ticket = activity.admit(Family::IdeService, original)?;
    let resources = ticket.bind_runtime(runtime, resources::Scope::ide_service(&request)?)?;
    retain(ticket, resources, request)
}
pub(crate) fn retain(
    mut ticket: Ticket,
    resources: Arc<resources::Resources>,
    request: ServiceStart,
) -> Result<Arc<Owner>> {
    if ticket.family != Family::IdeService || !resources.ide_request_matches(&request)? {
        return Err(UNAVAILABLE.into());
    }
    let original = ticket.original;
    let activity = Arc::clone(&ticket.owner);
    let owner = Owner::admitted(
        original,
        ticket.generation,
        Arc::downgrade(&activity),
        resources,
        request,
    )?;
    {
        let mut inner = activity.lock()?;
        if inner.capture.is_some()
            || inner.ide_services.len() >= SERVICES
            || inner
                .ide_services
                .values()
                .any(|prior| prior.same_scope(&owner))
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        inner.ide_services.insert(original, Arc::clone(&owner));
    }
    ticket.begin()?;
    ticket.returned = true;
    Ok(owner)
}
fn exact(owner: &Owner, inner: &Inner) -> Result<()> {
    if !inner
        .ide_services
        .get(&owner.id)
        .is_some_and(|o| std::ptr::eq(o.as_ref(), owner))
        || !inner
            .entries
            .get(&(Family::IdeService, owner.id))
            .is_some_and(|e| e.generation == owner.generation && e.attempted)
        || !inner
            .resources
            .get(&(Family::IdeService, owner.id))
            .is_some_and(|r| {
                owner
                    .resources
                    .as_ref()
                    .is_some_and(|held| Arc::ptr_eq(held, r))
            })
    {
        return Err(UNAVAILABLE.into());
    }
    Ok(())
}
pub(crate) fn effect<T>(
    owner: &Owner,
    positive: bool,
    effect: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let activity = owner.activity.upgrade().ok_or(UNAVAILABLE)?;
    let mut inner = activity.lock()?;
    exact(owner, &inner)?;
    if positive && inner.capture.is_some() {
        return Err(UNAVAILABLE.into());
    }
    next(&mut inner)?;
    effect()
}
pub(crate) struct IdeObservation {
    activity: Observation,
    members: Vec<(Arc<Owner>, View)>,
}
#[allow(dead_code)] // Partial family custody is not a positive all-writer barrier.
impl Collection {
    pub(crate) fn observe_ide_services(&self) -> Result<IdeObservation> {
        let owners = {
            let inner = self.owner.lock()?;
            if inner.capture != Some(self.id)
                || inner
                    .entries
                    .keys()
                    .filter(|(f, _)| *f == Family::IdeService)
                    .count()
                    != inner.ide_services.len()
            {
                return Err(UNAVAILABLE.into());
            }
            inner.ide_services.values().cloned().collect::<Vec<_>>()
        };
        for owner in &owners {
            owner.observe(true)?;
        }
        let activity = self.observe()?;
        let mut members = Vec::new();
        for owner in owners {
            {
                let inner = self.owner.lock()?;
                exact(&owner, &inner)?;
            }
            let view = owner.observe(false)?;
            members.push((owner, view));
        }
        self.revalidate(&activity)?;
        Ok(IdeObservation { activity, members })
    }
    pub(crate) fn revalidate_ide_services(&self, observed: &IdeObservation) -> Result<()> {
        self.revalidate(&observed.activity)?;
        for (owner, view) in &observed.members {
            {
                let inner = self.owner.lock()?;
                exact(owner, &inner)?;
            }
            if owner.observe(false)? != *view {
                return Err(UNAVAILABLE.into());
            }
        }
        self.revalidate(&observed.activity)
    }
}
#[allow(dead_code)]
impl IdeObservation {
    pub(crate) fn owners(&self) -> impl Iterator<Item = &View> {
        self.members.iter().map(|(_, v)| v)
    }
}
