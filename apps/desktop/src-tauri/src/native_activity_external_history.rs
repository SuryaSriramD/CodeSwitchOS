//! Original fixed process-free history readers. No SDK, vault or remote worker
//! is reachable from this family. Original action history never becomes a grant.
use super::{
    resources::{Resources, Scope},
    *,
};
use crate::DesktopRuntime;
use codeswitch_orchestrator::external_connections::history::{HistoryRequest, HistoryValue};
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
    ticket: Option<Ticket>,
    resources: Option<Arc<Resources>>,
    handle: Option<JoinHandle<()>>,
    started: bool,
    returned: bool,
    joined: bool,
    published: bool,
    result: Option<Result<HistoryValue>>,
}
pub(crate) struct Task {
    activity: Weak<NativeActivity>,
    runtime: Weak<Mutex<DesktopRuntime>>,
    original: Uuid,
    generation: u64,
    request: HistoryRequest,
    stopped: Arc<AtomicBool>,
    waiting: AtomicBool,
    slot: Mutex<Slot>,
    #[cfg(test)]
    before_publish: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}
pub(crate) fn prepare(
    activity: &Arc<NativeActivity>,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    request: HistoryRequest,
) -> Result<View> {
    request.validate().map_err(|_| UNAVAILABLE)?;
    let original = Uuid::new_v4();
    let stopped = Arc::new(AtomicBool::new(false));
    let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
    if inner.capture.is_some()
        || inner.entries.len() >= LIMIT
        || inner.external_history_tasks.len() >= 8
    {
        return Err(UNAVAILABLE.into());
    }
    let generation = next(&mut inner)?;
    inner.entries.insert(
        (Family::ExternalHistory, original),
        Entry {
            family: Family::ExternalHistory,
            original,
            generation,
            state: State::Held,
            attempted: false,
        },
    );
    let task = Arc::new(Task {
        activity: Arc::downgrade(activity),
        runtime: Arc::downgrade(runtime),
        original,
        generation,
        request,
        stopped: Arc::clone(&stopped),
        waiting: AtomicBool::new(false),
        #[cfg(test)]
        before_publish: Mutex::new(None),
        slot: Mutex::new(Slot {
            ticket: Some(Ticket {
                owner: Arc::clone(activity),
                family: Family::ExternalHistory,
                original,
                generation,
                returned: false,
            }),
            resources: None,
            handle: None,
            started: false,
            returned: false,
            joined: false,
            published: false,
            result: None,
        }),
    });
    activity
        .external_history_controls
        .lock()
        .map_err(|_| UNAVAILABLE)?
        .insert(original, stopped);
    inner
        .external_history_tasks
        .insert(original, Arc::clone(&task));
    drop(inner);
    task.view()
}
fn task(activity: &Arc<NativeActivity>, original: Uuid) -> Result<Arc<Task>> {
    activity
        .inner
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .external_history_tasks
        .get(&original)
        .cloned()
        .ok_or_else(|| UNAVAILABLE.into())
}
pub(crate) fn status(activity: &Arc<NativeActivity>, original: Uuid) -> Result<View> {
    let candidate = {
        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        if let Some(view) = inner
            .external_history_retired
            .iter()
            .find(|v| v.original == original)
        {
            return Ok(view.clone());
        }
        inner
            .external_history_tasks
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
pub(crate) fn stop(activity: &Arc<NativeActivity>, original: Uuid) -> Result<()> {
    let stopped = activity
        .external_history_controls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&original)
        .cloned()
        .ok_or(UNAVAILABLE)?;
    stopped.store(true, Ordering::Release);
    Ok(())
}
pub(crate) async fn read(activity: &Arc<NativeActivity>, original: Uuid) -> Result<HistoryValue> {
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
            project: self.request.project(),
            started: slot.started,
            stopped: self.stopped.load(Ordering::Acquire),
            returned: slot.returned,
            joined: slot.joined,
        })
    }
    fn exact(&self, inner: &Inner) -> Result<()> {
        if !inner
            .external_history_tasks
            .get(&self.original)
            .is_some_and(|t| std::ptr::eq(t.as_ref(), self))
            || !inner
                .entries
                .get(&(Family::ExternalHistory, self.original))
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
        let ticket = slot.ticket.take().ok_or(UNAVAILABLE)?;
        let (release, wait) = std::sync::mpsc::channel();
        let (done, completion) = oneshot::channel();
        let original = Arc::clone(self);
        let handle = std::thread::Builder::new()
            .name(format!("codeswitch-external-history-{}", self.original))
            .spawn(move || {
                let result = if wait.recv().is_ok() {
                    original.perform(ticket)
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
    fn perform(&self, mut ticket: Ticket) -> Result<()> {
        if self.stopped.load(Ordering::Acquire) {
            return Err(UNAVAILABLE.into());
        }
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let resources = ticket.bind_runtime(
            &runtime,
            Scope::ExternalHistory {
                original: self.original,
                project: self.request.project(),
            },
        )?;
        ticket.begin()?;
        self.slot.lock().map_err(|_| UNAVAILABLE)?.resources = Some(Arc::clone(&resources));
        // The ledger now retains this exact task and native resource owner.
        ticket.returned = true;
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
        resources
            .service()
            .publish_external_history(resources.session(), &self.request, |value| {
                let mut slot = self.slot.try_lock().map_err(|_| UNAVAILABLE)?;
                let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
                let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
                self.exact(&inner)?;
                if self.stopped.load(Ordering::Acquire)
                    || inner.capture.is_some()
                    || slot.returned
                    || !inner
                        .resources
                        .get(&(Family::ExternalHistory, self.original))
                        .is_some_and(|r| Arc::ptr_eq(r, &resources))
                {
                    return Err(UNAVAILABLE.into());
                }
                next(&mut inner)?;
                inner
                    .entries
                    .get_mut(&(Family::ExternalHistory, self.original))
                    .ok_or(UNAVAILABLE)?
                    .state = State::ReturnedRecoveryRequired;
                slot.published = true;
                slot.returned = true;
                slot.result = Some(Ok(value));
                Ok(())
            })
            .map_err(|_| UNAVAILABLE)?
    }
    fn close_stopped_preparation(&self) -> Result<bool> {
        if !self.stopped.load(Ordering::Acquire) {
            return Ok(false);
        }
        let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        let mut slot = self.slot.try_lock().map_err(|_| UNAVAILABLE)?;
        if slot.started {
            return Ok(false);
        }
        self.exact(&inner)?;
        if inner
            .entries
            .get(&(Family::ExternalHistory, self.original))
            .is_none_or(|e| e.attempted)
            || slot.resources.is_some()
            || slot.handle.is_some()
        {
            return Err(UNAVAILABLE.into());
        }
        let mut ticket = slot.ticket.take().ok_or(UNAVAILABLE)?;
        ticket.returned = true;
        next(&mut inner)?;
        inner
            .entries
            .remove(&(Family::ExternalHistory, self.original));
        let task = inner.external_history_tasks.remove(&self.original);
        inner.external_history_retired.push_back(View {
            original: self.original,
            project: self.request.project(),
            started: false,
            stopped: true,
            returned: false,
            joined: false,
        });
        if inner.external_history_retired.len() > 64 {
            inner.external_history_retired.pop_front();
        }
        drop(slot);
        drop(inner);
        activity
            .external_history_controls
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.original);
        drop(ticket);
        drop(task);
        Ok(true)
    }
    fn finish(&self) -> Result<HistoryValue> {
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
            project: self.request.project(),
            started: slot.started,
            stopped: self.stopped.load(Ordering::Acquire),
            returned: slot.returned,
            joined,
        };
        // This closed family can only perform synchronous authenticated SQL
        // reads. Its actual joined thread owns no process/SDK descendants. A
        // compact recent observation is retained; no execution grant is released.
        let resources = slot.resources.take();
        drop(slot);
        if joined {
            let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
            let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
            self.exact(&inner)?;
            next(&mut inner)?;
            inner
                .entries
                .remove(&(Family::ExternalHistory, self.original));
            let ledger = inner
                .resources
                .remove(&(Family::ExternalHistory, self.original));
            let task = inner.external_history_tasks.remove(&self.original);
            inner.external_history_retired.push_back(view);
            if inner.external_history_retired.len() > 64 {
                inner.external_history_retired.pop_front();
            }
            drop(inner);
            activity
                .external_history_controls
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&self.original);
            drop(task);
            drop(ledger);
        }
        drop(resources);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_activity::resources::tests::Fixture as Sources;
    use codeswitch_orchestrator::{Actor, Command, Operation};
    use std::time::{Duration, Instant};
    fn fixture() -> (
        Sources,
        Arc<Mutex<DesktopRuntime>>,
        Arc<NativeActivity>,
        Uuid,
    ) {
        let sources = Sources::new();
        let runtime = sources.runtime();
        let root = runtime.lock().unwrap().application_directory.clone();
        let value = sources
            .service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "External history".into(),
                    root_path: root.to_string_lossy().into_owned(),
                },
            })
            .unwrap();
        let project = value.project.unwrap().id.parse().unwrap();
        (sources, runtime, NativeActivity::new(), project)
    }
    fn request(project: Uuid) -> HistoryRequest {
        HistoryRequest::Page {
            project,
            after: None,
            upper_bound: None,
            limit: 8,
        }
    }
    fn executor() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }
    #[test]
    fn actual_readers_join_and_page_beyond_the_active_owner_bound() {
        let (_sources, runtime, activity, project) = fixture();
        let executor = executor();
        for _ in 0..20 {
            let view = prepare(&activity, &runtime, request(project)).unwrap();
            let value = executor.block_on(read(&activity, view.original)).unwrap();
            let HistoryValue::Page { page, .. } = value else {
                panic!("page expected")
            };
            assert!(page.actions.is_empty());
            assert!(status(&activity, view.original).unwrap().joined);
            assert!(executor.block_on(read(&activity, view.original)).is_err());
        }
        let inner = activity.inner.lock().unwrap();
        assert!(inner.external_history_tasks.is_empty());
        assert_eq!(inner.external_history_retired.len(), 20);
    }
    #[test]
    fn stop_remains_responsive_while_original_reader_waits_for_actual_store() {
        let (_sources, runtime, activity, project) = fixture();
        let path = runtime
            .lock()
            .unwrap()
            .application_directory
            .join("state.db");
        let store = codeswitch_storage::Store::open(path, &[71; 32]).unwrap();
        let gate = store.dispatch_guard().unwrap();
        let view = prepare(&activity, &runtime, request(project)).unwrap();
        let original = task(&activity, view.original).unwrap();
        let done = original.start().unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while original.slot.lock().unwrap().resources.is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(original.slot.lock().unwrap().resources.is_some());
        let stop_activity = Arc::clone(&activity);
        let (send, receive) = std::sync::mpsc::channel();
        let stop_thread = std::thread::spawn(move || {
            stop(&stop_activity, view.original).unwrap();
            send.send(()).unwrap();
        });
        receive.recv_timeout(Duration::from_secs(2)).unwrap();
        stop_thread.join().unwrap();
        assert!(!original.slot.lock().unwrap().returned);
        drop(gate);
        executor().block_on(done).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !original
            .slot
            .lock()
            .unwrap()
            .handle
            .as_ref()
            .unwrap()
            .is_finished()
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(original.finish().is_err());
        assert!(status(&activity, view.original).unwrap().joined);
    }
    #[test]
    fn lost_read_reply_keeps_the_original_handle_until_status_joins_it() {
        let (_sources, runtime, activity, project) = fixture();
        let view = prepare(&activity, &runtime, request(project)).unwrap();
        let original = task(&activity, view.original).unwrap();
        let done = original.start().unwrap();
        drop(done);
        original.waiting.store(false, Ordering::Release);
        let deadline = Instant::now() + Duration::from_secs(2);
        while !original
            .slot
            .lock()
            .unwrap()
            .handle
            .as_ref()
            .unwrap()
            .is_finished()
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(status(&activity, view.original).unwrap().joined);
        assert!(executor().block_on(read(&activity, view.original)).is_err());
        let fresh = prepare(&activity, &runtime, request(project)).unwrap();
        assert_ne!(fresh.original, view.original);
        assert!(executor().block_on(read(&activity, fresh.original)).is_ok());
    }
    #[test]
    fn current_core_replacement_before_publication_rejects_original_read() {
        let (_sources, runtime, activity, project) = fixture();
        let view = prepare(&activity, &runtime, request(project)).unwrap();
        let original = task(&activity, view.original).unwrap();
        let (reached, observed) = std::sync::mpsc::channel();
        let (release, wait) = std::sync::mpsc::channel();
        *original.before_publish.lock().unwrap() = Some(Box::new(move || {
            reached.send(()).unwrap();
            wait.recv().unwrap();
        }));
        let done = original.start().unwrap();
        observed.recv_timeout(Duration::from_secs(2)).unwrap();
        {
            let mut held = runtime.lock().unwrap();
            held.execution_session = Arc::new(held.service.begin_execution_lifecycle().unwrap());
        }
        release.send(()).unwrap();
        executor().block_on(done).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !original
            .slot
            .lock()
            .unwrap()
            .handle
            .as_ref()
            .unwrap()
            .is_finished()
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!original.slot.lock().unwrap().published);
        assert!(original.finish().is_err());
        assert!(status(&activity, view.original).unwrap().joined);
    }
    #[test]
    fn stopped_unstarted_read_retires_without_claiming_a_thread_join() {
        let (_sources, runtime, activity, project) = fixture();
        let view = prepare(&activity, &runtime, request(project)).unwrap();
        stop(&activity, view.original).unwrap();
        let stopped = status(&activity, view.original).unwrap();
        assert!(!stopped.started);
        assert!(!stopped.joined);
        assert!(stopped.stopped);
        assert!(activity
            .inner
            .lock()
            .unwrap()
            .external_history_tasks
            .is_empty());
    }
    #[test]
    fn closed_capture_rejects_a_new_reader_before_native_thread_creation() {
        let (_sources, runtime, activity, project) = fixture();
        let _collection = activity.collect().unwrap();
        assert!(prepare(&activity, &runtime, request(project)).is_err());
        assert!(activity
            .inner
            .lock()
            .unwrap()
            .external_history_tasks
            .is_empty());
    }
}
