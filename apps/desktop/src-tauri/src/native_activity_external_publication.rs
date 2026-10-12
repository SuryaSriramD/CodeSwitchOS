//! Retained original local publication captures. This family can only read
//! native Git state and save an inert review record; no remote tool is reachable.
use super::{resources::Resources, *};
use crate::DesktopRuntime;
use codeswitch_orchestrator::external_connections::publication::{
    NativePublicationAllocation, PublicationPreview, PublicationSelection,
};
use serde::Serialize;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Weak,
    },
    thread::JoinHandle,
};
use tokio::sync::oneshot;
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct View {
    original: Uuid,
    project: Uuid,
    started: bool,
    stopped: bool,
    returned: bool,
    joined: bool,
}
struct Slot {
    handle: Option<JoinHandle<()>>,
    started: bool,
    returned: bool,
    joined: bool,
    published: bool,
    result: Option<Result<PublicationPreview>>,
}
pub(crate) struct Task {
    activity: Weak<NativeActivity>,
    runtime: Weak<Mutex<DesktopRuntime>>,
    original: Uuid,
    generation: u64,
    project: Uuid,
    allocation: Mutex<NativePublicationAllocation>,
    resources: Arc<Resources>,
    stopped: Arc<AtomicBool>,
    waiting: AtomicBool,
    slot: Mutex<Slot>,
    #[cfg(test)]
    before_publish: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}
pub(crate) fn prepare(
    activity: &Arc<NativeActivity>,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    request: PublicationSelection,
) -> Result<View> {
    let allocation = NativePublicationAllocation::new(request).map_err(|_| UNAVAILABLE)?;
    let original = allocation.original();
    let project = allocation.project();
    let stopped = allocation.stop_flag();
    let current = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
    let resources = Resources::external_publication(&current, original, project)?;
    let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
    if inner.capture.is_some()
        || inner.entries.len() >= LIMIT
        || inner.external_publication_tasks.len() >= 8
    {
        return Err(UNAVAILABLE.into());
    }
    let generation = next(&mut inner)?;
    inner.entries.insert(
        (Family::ExternalPublication, original),
        Entry {
            family: Family::ExternalPublication,
            original,
            generation,
            state: State::Held,
            attempted: true,
        },
    );
    let task = Arc::new(Task {
        activity: Arc::downgrade(activity),
        runtime: Arc::downgrade(runtime),
        original,
        generation,
        project,
        allocation: Mutex::new(allocation),
        resources: Arc::clone(&resources),
        stopped: Arc::clone(&stopped),
        waiting: AtomicBool::new(false),
        #[cfg(test)]
        before_publish: Mutex::new(None),
        slot: Mutex::new(Slot {
            handle: None,
            started: false,
            returned: false,
            joined: false,
            published: false,
            result: None,
        }),
    });
    activity
        .external_publication_controls
        .lock()
        .map_err(|_| UNAVAILABLE)?
        .insert(original, stopped);
    inner
        .resources
        .insert((Family::ExternalPublication, original), resources);
    inner
        .external_publication_tasks
        .insert(original, Arc::clone(&task));
    drop(inner);
    drop(current);
    task.view()
}
fn task(activity: &Arc<NativeActivity>, original: Uuid) -> Result<Arc<Task>> {
    activity
        .inner
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .external_publication_tasks
        .get(&original)
        .cloned()
        .ok_or_else(|| UNAVAILABLE.into())
}
pub(crate) fn status(activity: &Arc<NativeActivity>, original: Uuid) -> Result<View> {
    let candidate = {
        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        if let Some(view) = inner
            .external_publication_retired
            .iter()
            .find(|v| v.original == original)
        {
            return Ok(view.clone());
        }
        inner
            .external_publication_tasks
            .get(&original)
            .cloned()
            .ok_or(UNAVAILABLE)?
    };
    if candidate.close_stopped_preparation()? {
        return candidate.view();
    }
    let finished = {
        let slot = candidate.slot.try_lock().map_err(|_| UNAVAILABLE)?;
        slot.joined || slot.handle.as_ref().is_some_and(JoinHandle::is_finished)
    };
    // A dropped IPC await never loses the original handle. A subsequent status
    // joins/discards its stale read; it cannot return cached private content.
    if finished && !candidate.waiting.load(Ordering::Acquire) {
        let _ = candidate.finish();
    }
    candidate.view()
}
pub(crate) fn list(activity: &Arc<NativeActivity>) -> Result<Vec<View>> {
    let tasks = activity
        .inner
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .external_publication_tasks
        .values()
        .cloned()
        .collect::<Vec<_>>();
    tasks
        .iter()
        .map(|task| status(activity, task.original))
        .collect()
}
pub(crate) fn stop(activity: &Arc<NativeActivity>, original: Uuid) -> Result<()> {
    let stopped = activity
        .external_publication_controls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&original)
        .cloned()
        .ok_or(UNAVAILABLE)?;
    stopped.store(true, Ordering::Release);
    Ok(())
}
pub(crate) async fn capture(
    activity: &Arc<NativeActivity>,
    original: Uuid,
) -> Result<PublicationPreview> {
    let task = task(activity, original)?;
    let done = task.start()?;
    struct Awaiting<'a>(&'a AtomicBool);
    impl Drop for Awaiting<'_> {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Release);
        }
    }
    let _awaiting = Awaiting(&task.waiting);
    let _ = done.await;
    // Publication has finished before this notification. Yield only for the
    // same original thread's final return; never block an async executor join.
    loop {
        let finished = {
            let slot = task.slot.lock().map_err(|_| UNAVAILABLE)?;
            slot.handle.as_ref().is_some_and(JoinHandle::is_finished)
        };
        if finished {
            break;
        }
        tokio::task::yield_now().await;
    }
    task.finish()
}
impl Task {
    fn view(&self) -> Result<View> {
        let slot = self.slot.try_lock().map_err(|_| UNAVAILABLE)?;
        Ok(View {
            original: self.original,
            project: self.project,
            started: slot.started,
            stopped: self.stopped.load(Ordering::Acquire),
            returned: slot.returned,
            joined: slot.joined,
        })
    }
    fn exact(&self, inner: &Inner) -> Result<()> {
        if !inner
            .external_publication_tasks
            .get(&self.original)
            .is_some_and(|t| std::ptr::eq(t.as_ref(), self))
            || !inner
                .entries
                .get(&(Family::ExternalPublication, self.original))
                .is_some_and(|e| e.generation == self.generation)
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn start(self: &Arc<Self>) -> Result<oneshot::Receiver<()>> {
        let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.exact(&inner)?;
        let mut slot = self.slot.try_lock().map_err(|_| UNAVAILABLE)?;
        if inner.capture.is_some() || slot.started || self.stopped.load(Ordering::Acquire) {
            return Err(UNAVAILABLE.into());
        }
        slot.started = true;
        let (release, wait) = std::sync::mpsc::channel();
        let (done, completion) = oneshot::channel();
        let original = Arc::clone(self);
        let handle = std::thread::Builder::new()
            .name(format!("codeswitch-external-publication-{}", self.original))
            .spawn(move || {
                let result = if wait.recv().is_ok() {
                    original.perform()
                } else {
                    Err(UNAVAILABLE.into())
                };
                if let Err(error) = result {
                    let mut slot = original.slot.lock().unwrap_or_else(|p| p.into_inner());
                    slot.returned = true;
                    slot.result = Some(Err(error));
                }
                // All runtime/Store/activity/slot guards are gone before waking.
                let _ = done.send(());
            })
            .map_err(|_| UNAVAILABLE)?;
        slot.handle = Some(handle);
        self.waiting.store(true, Ordering::Release);
        release.send(()).map_err(|_| UNAVAILABLE)?;
        Ok(completion)
    }
    fn perform(&self) -> Result<()> {
        if self.stopped.load(Ordering::Acquire) {
            return Err(UNAVAILABLE.into());
        }
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let resources = &self.resources;
        #[cfg(test)]
        if let Some(before) = self.before_publish.lock().unwrap().take() {
            before();
        }
        let held = runtime.lock().map_err(|_| UNAVAILABLE)?;
        if !Arc::ptr_eq(resources.service(), &held.service)
            || !Arc::ptr_eq(resources.session(), &held.execution_session)
            || !Arc::ptr_eq(resources.blobs(), &held.blobs)
        {
            return Err(UNAVAILABLE.into());
        }
        runtime_inspection::same_leases(resources.application_lock(), &held._application_lock)?;
        // Ordinary status polling must not discard the original result. Both
        // original slots precede Store; activity acquisition under Store is nonblocking.
        let mut allocation = self.allocation.lock().map_err(|_| UNAVAILABLE)?;
        let mut slot = self.slot.lock().map_err(|_| UNAVAILABLE)?;
        let mut submission = allocation
            .prepare(resources.service(), resources.session())
            .map_err(|_| UNAVAILABLE)?;
        let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.exact(&inner)?;
        if self.stopped.load(Ordering::Acquire)
            || inner.capture.is_some()
            || slot.returned
            || !inner
                .resources
                .get(&(Family::ExternalPublication, self.original))
                .is_some_and(|r| Arc::ptr_eq(r, resources))
        {
            return Err(UNAVAILABLE.into());
        }
        let preview = submission.commit().map_err(|_| UNAVAILABLE)?;
        // The same actual Store guard is still held by submission during the
        // one result publication, and the original native handle is retained.
        next(&mut inner)?;
        inner
            .entries
            .get_mut(&(Family::ExternalPublication, self.original))
            .ok_or(UNAVAILABLE)?
            .state = State::ReturnedRecoveryRequired;
        slot.published = true;
        slot.returned = true;
        slot.result = Some(Ok(preview));
        Ok(())
    }

    fn close_stopped_preparation(&self) -> Result<bool> {
        if !self.stopped.load(Ordering::Acquire) {
            return Ok(false);
        }
        let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        let slot = self.slot.try_lock().map_err(|_| UNAVAILABLE)?;
        if slot.started {
            return Ok(false);
        }
        self.exact(&inner)?;
        if inner
            .entries
            .get(&(Family::ExternalPublication, self.original))
            .is_none_or(|e| !e.attempted)
            || !inner
                .resources
                .get(&(Family::ExternalPublication, self.original))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
            || slot.handle.is_some()
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        inner
            .entries
            .remove(&(Family::ExternalPublication, self.original));
        let resources = inner
            .resources
            .remove(&(Family::ExternalPublication, self.original));
        let task = inner.external_publication_tasks.remove(&self.original);
        inner.external_publication_retired.push_back(View {
            original: self.original,
            project: self.project,
            started: false,
            stopped: true,
            returned: false,
            joined: false,
        });
        if inner.external_publication_retired.len() > 64 {
            inner.external_publication_retired.pop_front();
        }
        drop(slot);
        drop(inner);
        activity
            .external_publication_controls
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.original);
        drop(resources);
        drop(task);
        Ok(true)
    }
    fn finish(&self) -> Result<PublicationPreview> {
        let handle = {
            let mut slot = self.slot.lock().map_err(|_| UNAVAILABLE)?;
            if let Some(handle) = &slot.handle {
                if !handle.is_finished() {
                    return Err(UNAVAILABLE.into());
                }
            } else if !slot.joined {
                return Err(UNAVAILABLE.into());
            }
            slot.handle.take()
        };
        let joined = handle.map(|handle| handle.join().is_ok());
        let mut slot = self.slot.lock().map_err(|_| UNAVAILABLE)?;
        if let Some(joined) = joined {
            slot.joined = joined;
        }
        let joined = slot.joined;
        let result = if joined && slot.published && !self.stopped.load(Ordering::Acquire) {
            slot.result
                .take()
                .unwrap_or_else(|| Err(UNAVAILABLE.into()))
        } else {
            Err(UNAVAILABLE.into())
        };
        let view = View {
            original: self.original,
            project: self.project,
            started: slot.started,
            stopped: self.stopped.load(Ordering::Acquire),
            returned: slot.returned,
            joined,
        };
        // This closed family can only read local native Git and save an inert
        // authenticated local review record. Its actual joined thread owns no process/SDK descendants. A
        // compact recent observation is retained; no execution grant is released.
        drop(slot);
        if joined {
            let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
            let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
            self.exact(&inner)?;
            if !inner
                .resources
                .get(&(Family::ExternalPublication, self.original))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
            {
                return Err(UNAVAILABLE.into());
            }
            next(&mut inner)?;
            inner
                .entries
                .remove(&(Family::ExternalPublication, self.original));
            let ledger = inner
                .resources
                .remove(&(Family::ExternalPublication, self.original));
            let task = inner.external_publication_tasks.remove(&self.original);
            inner.external_publication_retired.push_back(view);
            if inner.external_publication_retired.len() > 64 {
                inner.external_publication_retired.pop_front();
            }
            drop(inner);
            activity
                .external_publication_controls
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&self.original);
            drop(task);
            drop(ledger);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_activity::resources::tests::Fixture as Sources;
    fn request(project: Uuid) -> PublicationSelection {
        PublicationSelection {
            project,
            project_revision: 1,
            issue_action: Uuid::new_v4(),
            working_copy_id: "original".into(),
            base_commit: "a".repeat(40),
            base_branch: "main".into(),
            title: "Fixture".into(),
            body: String::new(),
        }
    }
    fn executor() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }
    #[test]
    fn lost_prepare_is_listed_and_negative_stop_closes_only_unstarted_original() {
        let sources = Sources::new();
        let runtime = sources.runtime();
        let activity = NativeActivity::new();
        let view = prepare(&activity, &runtime, request(Uuid::new_v4())).unwrap();
        assert_eq!(list(&activity).unwrap()[0].original, view.original);
        stop(&activity, view.original).unwrap();
        let stopped = status(&activity, view.original).unwrap();
        assert!(stopped.stopped);
        assert!(!stopped.started);
        assert!(!stopped.joined);
        assert!(executor()
            .block_on(capture(&activity, view.original))
            .is_err());
        assert!(activity
            .inner
            .lock()
            .unwrap()
            .external_publication_tasks
            .is_empty());
    }
    #[test]
    fn runtime_replacement_before_start_cannot_rebind_original_and_actual_handle_is_joined() {
        let sources = Sources::new();
        let runtime = sources.runtime();
        let activity = NativeActivity::new();
        let view = prepare(&activity, &runtime, request(Uuid::new_v4())).unwrap();
        let replacement = Sources::new();
        let other = replacement.runtime();
        std::mem::swap(&mut *runtime.lock().unwrap(), &mut *other.lock().unwrap());
        assert!(executor()
            .block_on(capture(&activity, view.original))
            .is_err());
        let observed = status(&activity, view.original).unwrap();
        assert!(observed.started && observed.returned && observed.joined);
        assert!(executor()
            .block_on(capture(&activity, view.original))
            .is_err());
    }
    #[test]
    fn dropped_reply_retains_same_worker_until_bounded_status_joins_without_recapture() {
        let sources = Sources::new();
        let runtime = sources.runtime();
        let activity = NativeActivity::new();
        let view = prepare(&activity, &runtime, request(Uuid::new_v4())).unwrap();
        let original = task(&activity, view.original).unwrap();
        let done = original.start().unwrap();
        drop(done);
        original.waiting.store(false, Ordering::Release);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            if status(&activity, view.original).is_ok_and(|v| v.joined) {
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert!(executor()
            .block_on(capture(&activity, view.original))
            .is_err());
        assert!(activity
            .inner
            .lock()
            .unwrap()
            .external_publication_tasks
            .is_empty());
    }
    #[test]
    fn joined_original_never_retires_replaced_resource_custody() {
        let sources = Sources::new();
        let runtime = sources.runtime();
        let activity = NativeActivity::new();
        let view = prepare(&activity, &runtime, request(Uuid::new_v4())).unwrap();
        let original = task(&activity, view.original).unwrap();
        let done = original.start().unwrap();
        executor().block_on(done).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !original
            .slot
            .lock()
            .unwrap()
            .handle
            .as_ref()
            .unwrap()
            .is_finished()
        {
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        let replacement = Sources::new();
        let other = replacement.runtime();
        let retained =
            Resources::external_publication(&other.lock().unwrap(), view.original, view.project)
                .unwrap();
        activity.inner.lock().unwrap().resources.insert(
            (Family::ExternalPublication, view.original),
            Arc::clone(&retained),
        );
        assert!(original.finish().is_err());
        let inner = activity.inner.lock().unwrap();
        assert!(inner
            .resources
            .get(&(Family::ExternalPublication, view.original))
            .is_some_and(|r| Arc::ptr_eq(r, &retained)));
        assert!(inner
            .external_publication_tasks
            .contains_key(&view.original));
        assert!(inner
            .entries
            .contains_key(&(Family::ExternalPublication, view.original)));
    }
}
