//! Retained read-only inspection of current provider metadata. This owner never
//! activates a store, probes a CLI, writes a registry, or supplies a grant.
use super::{consent_join, resources::Resources, *};
use crate::DesktopRuntime;
use serde::Serialize;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Weak,
};
use std::time::{Duration, Instant};
const ACTIVE: usize = 4;
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct View {
    pub request_id: Uuid,
    pub returned: bool,
    pub joined: bool,
    pub stopped: bool,
    pub revision: Option<u64>,
    pub error: Option<String>,
    pub publication: Option<Uuid>,
}
struct Reply {
    join: consent_join::Slot<u64>,
    publication: Uuid,
    offered: bool,
}
pub(crate) struct Task {
    owner: Weak<NativeActivity>,
    runtime: Weak<Mutex<DesktopRuntime>>,
    original: Uuid,
    generation: u64,
    resources: Arc<Resources>,
    stopped: Arc<AtomicBool>,
    returned: AtomicBool,
    reply: Mutex<Reply>,
    #[cfg(test)]
    cleanup: Mutex<Option<tests::TlsCleanup>>,
}
pub(crate) fn submit(
    activity: &Arc<NativeActivity>,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    original: Uuid,
) -> Result<View> {
    let task = admit(activity, runtime, original)?;
    task.spawn()?;
    task.view()
}
fn admit(
    activity: &Arc<NativeActivity>,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    original: Uuid,
) -> Result<Arc<Task>> {
    if original.is_nil() {
        return Err(UNAVAILABLE.into());
    }
    let current = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
    let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
    let mut controls = activity
        .provider_connection_controls
        .lock()
        .map_err(|_| UNAVAILABLE)?;
    if let Some(task) = inner.provider_connection_tasks.get(&original) {
        if !task.runtime.ptr_eq(&Arc::downgrade(runtime)) {
            return Err(UNAVAILABLE.into());
        }
        task.current(&current)?;
        task.exact(&inner)?;
        if !controls
            .get(&original)
            .is_some_and(|held| Arc::ptr_eq(held, &task.stopped))
        {
            return Err(UNAVAILABLE.into());
        }
        return Ok(Arc::clone(task));
    }
    if inner
        .entries
        .contains_key(&(Family::ProviderConnections, original))
        || inner
            .resources
            .contains_key(&(Family::ProviderConnections, original))
        || controls.contains_key(&original)
    {
        return Err(UNAVAILABLE.into());
    }
    if inner.capture.is_some()
        || inner.entries.len() >= LIMIT
        || inner.provider_connection_tasks.len() >= ACTIVE
    {
        return Err(UNAVAILABLE.into());
    }
    let resources = Resources::provider_connections(&current, original)?;
    let generation = next(&mut inner)?;
    let task = Arc::new(Task {
        owner: Arc::downgrade(activity),
        runtime: Arc::downgrade(runtime),
        original,
        generation,
        resources: Arc::clone(&resources),
        stopped: Arc::new(AtomicBool::new(false)),
        returned: AtomicBool::new(false),
        reply: Mutex::new(Reply {
            join: consent_join::Slot::default(),
            publication: Uuid::new_v4(),
            offered: false,
        }),
        #[cfg(test)]
        cleanup: Mutex::new(None),
    });
    // Every map was checked before publication; partial originals cannot be replaced.
    controls.insert(original, Arc::clone(&task.stopped));
    inner.entries.insert(
        (Family::ProviderConnections, original),
        Entry {
            family: Family::ProviderConnections,
            original,
            generation,
            state: State::Held,
            attempted: true,
        },
    );
    inner
        .resources
        .insert((Family::ProviderConnections, original), resources);
    inner
        .provider_connection_tasks
        .insert(original, Arc::clone(&task));
    Ok(task)
}
fn task(activity: &Arc<NativeActivity>, original: Uuid) -> Result<Arc<Task>> {
    activity
        .inner
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .provider_connection_tasks
        .get(&original)
        .cloned()
        .ok_or_else(|| UNAVAILABLE.into())
}
pub(crate) fn status(activity: &Arc<NativeActivity>, original: Uuid) -> Result<View> {
    task(activity, original)?.view()
}
pub(crate) fn list(activity: &Arc<NativeActivity>) -> Result<Vec<View>> {
    let tasks: Vec<_> = activity
        .inner
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .provider_connection_tasks
        .values()
        .cloned()
        .collect();
    tasks.iter().map(|task| task.view()).collect()
}
pub(crate) fn stop(activity: &Arc<NativeActivity>, original: Uuid) -> Result<()> {
    let stopped = activity
        .provider_connection_controls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&original)
        .cloned()
        .ok_or(UNAVAILABLE)?;
    stopped.store(true, Ordering::Release);
    Ok(())
}
pub(crate) fn stop_all(activity: &Arc<NativeActivity>) {
    for stopped in activity
        .provider_connection_controls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .values()
    {
        stopped.store(true, Ordering::Release);
    }
}
pub(crate) fn acknowledge(
    activity: &Arc<NativeActivity>,
    original: Uuid,
    publication: Uuid,
) -> Result<()> {
    if original.is_nil() || publication.is_nil() {
        return Err(UNAVAILABLE.into());
    }
    let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
    let mut controls = activity
        .provider_connection_controls
        .try_lock()
        .map_err(|_| UNAVAILABLE)?;
    let Some(task) = inner.provider_connection_tasks.get(&original).cloned() else {
        if inner
            .entries
            .contains_key(&(Family::ProviderConnections, original))
            || inner
                .resources
                .contains_key(&(Family::ProviderConnections, original))
            || controls.contains_key(&original)
        {
            return Err(UNAVAILABLE.into());
        }
        return Ok(());
    };
    task.exact(&inner)?;
    let reply = task.reply.try_lock().map_err(|_| UNAVAILABLE)?;
    if !reply.join.joined
        || reply.join.pending.is_none()
        || !reply.offered
        || reply.publication != publication
    {
        return Err(UNAVAILABLE.into());
    }
    next(&mut inner)?;
    inner
        .entries
        .remove(&(Family::ProviderConnections, original));
    inner
        .resources
        .remove(&(Family::ProviderConnections, original));
    inner.provider_connection_tasks.remove(&original);
    controls.remove(&original);
    Ok(())
}
impl Task {
    fn exact(&self, inner: &Inner) -> Result<()> {
        if !inner
            .provider_connection_tasks
            .get(&self.original)
            .is_some_and(|owner| std::ptr::eq(owner.as_ref(), self))
            || !inner
                .entries
                .get(&(Family::ProviderConnections, self.original))
                .is_some_and(|entry| entry.generation == self.generation && entry.attempted)
            || !inner
                .resources
                .get(&(Family::ProviderConnections, self.original))
                .is_some_and(|held| Arc::ptr_eq(held, &self.resources))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn current(&self, current: &DesktopRuntime) -> Result<()> {
        if !Arc::ptr_eq(self.resources.service(), &current.service)
            || !Arc::ptr_eq(self.resources.session(), &current.execution_session)
            || !Arc::ptr_eq(self.resources.blobs(), &current.blobs)
        {
            return Err(UNAVAILABLE.into());
        }
        runtime_inspection::same_leases(
            self.resources.application_lock(),
            &current._application_lock,
        )
    }
    fn live(&self, deadline: Instant) -> Result<()> {
        if self.stopped.load(Ordering::Acquire) || Instant::now() >= deadline {
            return Err(
                "Original provider metadata inspection stopped or reached its bounded deadline."
                    .into(),
            );
        }
        Ok(())
    }
    fn spawn(self: &Arc<Self>) -> Result<()> {
        let activity = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.exact(&inner)?;
        let mut reply = self.reply.try_lock().map_err(|_| UNAVAILABLE)?;
        if reply.join.attempted {
            return Ok(());
        }
        reply.join.attempted = true;
        reply.join.original = Some(self.original);
        let (release, wait) = mpsc::sync_channel(1);
        let owner = Arc::clone(self);
        reply.join.handle = Some(
            std::thread::Builder::new()
                .name(format!("provider-current-{}", self.original))
                .spawn(move || {
                    wait.recv().map_err(|_| UNAVAILABLE)?;
                    #[cfg(test)]
                    if let Some(cleanup) = owner.cleanup.lock().map_err(|_| UNAVAILABLE)?.take() {
                        tests::install_cleanup(cleanup);
                    }
                    let result = owner.perform();
                    owner.returned.store(true, Ordering::Release);
                    result
                })
                .map_err(|_| UNAVAILABLE)?,
        );
        // Original handle custody exists before any work is released. Status
        // delegates real join/TLS waiting to the existing asynchronous observer.
        release.try_send(()).map_err(|_| UNAVAILABLE)?;
        Ok(())
    }
    fn perform(&self) -> Result<u64> {
        let deadline = Instant::now() + Duration::from_secs(120);
        self.live(deadline)?;
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        {
            let current = runtime.lock().map_err(|_| UNAVAILABLE)?;
            self.current(&current)?;
        }
        let service = self.resources.service();
        let session = self.resources.session();
        let mut original = service
            .prepare_provider_connection_inspection(session)
            .map_err(|e| e.to_string())?
            .ok_or(
                "Current provider registry is unavailable; preserved history remains read-only.",
            )?;
        while !original.progress().complete {
            self.live(deadline)?;
            service
                .advance_provider_connection_inspection(session, &mut original)
                .map_err(|e| e.to_string())?;
        }
        self.live(deadline)?;
        let current = runtime.lock().map_err(|_| UNAVAILABLE)?;
        self.current(&current)?;
        // This exact owner read checks original Core, selected head, activation
        // and native pre/post Store stamps. It does not adopt a later head.
        let result = service
            .inspect_original_provider_connections(session, &original)
            .map_err(|e| e.to_string())?;
        let activity = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.exact(&inner)?;
        if inner.capture.is_some() {
            return Err(UNAVAILABLE.into());
        }
        self.live(deadline)?;
        Ok(result.revision)
    }
    fn view(&self) -> Result<View> {
        let mut reply = self.reply.try_lock().map_err(|_| UNAVAILABLE)?;
        consent_join::observe(&mut reply.join)?;
        if reply.join.joined && reply.join.pending.is_some() {
            reply.offered = true;
        }
        let result = reply
            .join
            .joined
            .then_some(reply.join.pending.as_ref())
            .flatten();
        Ok(View {
            request_id: self.original,
            returned: self.returned.load(Ordering::Acquire),
            joined: reply.join.joined,
            stopped: self.stopped.load(Ordering::Acquire),
            revision: result.and_then(|r| r.as_ref().ok()).copied(),
            error: result.and_then(|r| r.as_ref().err()).cloned(),
            publication: reply.offered.then_some(reply.publication),
        })
    }
}
#[cfg(test)]
#[path = "native_activity_provider_connections_tests.rs"]
mod tests;
