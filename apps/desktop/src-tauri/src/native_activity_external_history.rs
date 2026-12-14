//! Original fixed process-free history readers. No SDK, vault or remote worker
//! is reachable from this family. Original action history never becomes a grant.
use super::{resources::Resources, *};
use crate::DesktopRuntime;
use codeswitch_orchestrator::external_connections::history::{HistoryRequest, HistoryValue};
use serde::Serialize;
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Weak,
    },
    task::{Context, Poll, Waker},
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
    observer: Option<tauri::async_runtime::JoinHandle<()>>,
    observer_done: bool,
    native_joined: bool,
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
    resources: Arc<Resources>,
    stopped: Arc<AtomicBool>,
    waiting: AtomicBool,
    slot: Mutex<Slot>,
    #[cfg(test)]
    before_publish: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    store_started: AtomicBool,
}
pub(crate) fn prepare(
    activity: &Arc<NativeActivity>,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    request: HistoryRequest,
) -> Result<View> {
    request.validate().map_err(|_| UNAVAILABLE)?;
    let original = Uuid::new_v4();
    let stopped = Arc::new(AtomicBool::new(false));
    let current = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
    let resources = Resources::external_history(&current, original, request.project())?;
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
            attempted: true,
        },
    );
    let task = Arc::new(Task {
        activity: Arc::downgrade(activity),
        runtime: Arc::downgrade(runtime),
        original,
        generation,
        request,
        resources: Arc::clone(&resources),
        stopped: Arc::clone(&stopped),
        waiting: AtomicBool::new(false),
        #[cfg(test)]
        before_publish: Mutex::new(None),
        #[cfg(test)]
        store_started: AtomicBool::new(false),
        slot: Mutex::new(Slot {
            handle: None,
            observer: None,
            observer_done: false,
            native_joined: false,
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
        .resources
        .insert((Family::ExternalHistory, original), resources);
    inner
        .external_history_tasks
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
    candidate.observe_join()?;
    let finished = candidate.slot.try_lock().map_err(|_| UNAVAILABLE)?.joined;
    // A dropped IPC await never loses the original handle. A subsequent status
    // retires/discards its completed stale read; it cannot return cached content.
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
        .external_history_tasks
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
    // This notification follows the original OS join. Observe actual retained
    // async-task completion without ever blocking status or an executor thread.
    loop {
        task.observe_join()?;
        if task.slot.try_lock().map_err(|_| UNAVAILABLE)?.observer_done {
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
        let (release, wait) = std::sync::mpsc::channel();
        let (done, completion) = oneshot::channel();
        let original = Arc::clone(self);
        let handle = std::thread::Builder::new()
            .name(format!("codeswitch-external-history-{}", self.original))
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
            })
            .map_err(|_| UNAVAILABLE)?;
        slot.handle = Some(handle);
        let (observe, observe_wait) = std::sync::mpsc::sync_channel(1);
        let original = Arc::downgrade(self);
        let observer = tauri::async_runtime::spawn_blocking(move || {
            if observe_wait.recv().is_ok() {
                if let Some(original) = original.upgrade() {
                    original.join_original();
                }
            }
            // Original handles and all source/slot/ledger locks are gone before
            // the observer notifies its one original awaiting read.
            let _ = done.send(());
        });
        slot.observer = Some(observer);
        observe.try_send(()).map_err(|_| UNAVAILABLE)?;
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
        // A normal status observation may hold this slot briefly. Wait before
        // taking Store; polling cannot discard this original reader's result.
        let mut slot = self.slot.lock().map_err(|_| UNAVAILABLE)?;
        #[cfg(test)]
        self.store_started.store(true, Ordering::Release);
        resources
            .service()
            .publish_external_history_with_blobs(
                resources.session(),
                &self.request,
                resources.blobs(),
                &codeswitch_workspace::VolumeCancellation::from_shared_flag(Arc::clone(
                    &self.stopped,
                )),
                |value| {
                    let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
                    let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
                    self.exact(&inner)?;
                    if self.stopped.load(Ordering::Acquire)
                        || inner.capture.is_some()
                        || slot.returned
                        || !inner
                            .resources
                            .get(&(Family::ExternalHistory, self.original))
                            .is_some_and(|r| Arc::ptr_eq(r, resources))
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
                },
            )
            .map_err(|_| UNAVAILABLE)?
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
            .get(&(Family::ExternalHistory, self.original))
            .is_none_or(|e| !e.attempted)
            || !inner
                .resources
                .get(&(Family::ExternalHistory, self.original))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
            || slot.handle.is_some()
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        inner
            .entries
            .remove(&(Family::ExternalHistory, self.original));
        let resources = inner
            .resources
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
        drop(resources);
        drop(task);
        Ok(true)
    }
    fn join_original(&self) {
        let handle = self
            .slot
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .handle
            .take();
        let joined = handle.is_some_and(|handle| handle.join().is_ok());
        let mut slot = self.slot.lock().unwrap_or_else(|p| p.into_inner());
        slot.native_joined = joined;
        if !joined {
            slot.result = Some(Err(UNAVAILABLE.into()));
        }
    }
    fn observe_join(&self) -> Result<()> {
        let mut slot = self.slot.try_lock().map_err(|_| UNAVAILABLE)?;
        if slot
            .observer
            .as_ref()
            .is_some_and(|handle| handle.inner().is_finished())
        {
            let mut cx = Context::from_waker(Waker::noop());
            if let Some(observer) = slot.observer.as_mut() {
                if let Poll::Ready(result) = Pin::new(observer).poll(&mut cx) {
                    slot.observer = None;
                    slot.observer_done = true;
                    slot.joined = result.is_ok() && slot.native_joined;
                    if !slot.joined {
                        slot.result = Some(Err(UNAVAILABLE.into()));
                    }
                }
            }
        }
        Ok(())
    }
    fn finish(&self) -> Result<HistoryValue> {
        self.observe_join()?;
        let mut slot = self.slot.try_lock().map_err(|_| UNAVAILABLE)?;
        if !slot.joined || !slot.observer_done || slot.observer.is_some() {
            return Err(UNAVAILABLE.into());
        }
        let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.exact(&inner)?;
        if !inner
            .resources
            .get(&(Family::ExternalHistory, self.original))
            .is_some_and(|held| Arc::ptr_eq(held, &self.resources))
        {
            return Err(UNAVAILABLE.into());
        }
        // Keep the original response until every retirement check succeeds.
        // Transient ledger contention cannot consume a reply or its custody.
        next(&mut inner)?;
        let result = if slot.published && !self.stopped.load(Ordering::Acquire) {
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
            joined: true,
        };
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
        drop(slot);
        activity
            .external_history_controls
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.original);
        drop(task);
        drop(ledger);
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
    fn original_join_ready(original: &Task) -> bool {
        let slot = match original.slot.try_lock() {
            Ok(slot) => slot,
            Err(std::sync::TryLockError::WouldBlock) => return false,
            Err(std::sync::TryLockError::Poisoned(_)) => {
                panic!("original history slot is poisoned")
            }
        };
        if let Some(observer) = &slot.observer {
            observer.inner().is_finished()
        } else {
            assert!(slot.native_joined && slot.observer_done && slot.joined);
            assert!(slot.handle.is_none());
            true
        }
    }
    fn wait_joined(original: &Task) {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            assert!(
                Instant::now() < deadline,
                "original history join did not finish"
            );
            if original_join_ready(original) {
                original.observe_join().unwrap();
                let slot = original.slot.try_lock().unwrap();
                assert!(slot.native_joined && slot.observer_done && slot.joined);
                assert!(slot.handle.is_none() && slot.observer.is_none());
                assert!(
                    Instant::now() < deadline,
                    "original history join did not finish"
                );
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    #[test]
    fn join_fixture_waits_for_slot_contention_and_requires_actual_original_completion() {
        let (_sources, runtime, activity, project) = fixture();
        let view = prepare(&activity, &runtime, request(project)).unwrap();
        let original = task(&activity, view.original).unwrap();
        let done = original.start().unwrap();
        {
            let slot = original.slot.lock().unwrap();
            assert!(slot.observer.is_some());
            assert!(!original_join_ready(&original));
            assert_eq!(original.observe_join().unwrap_err(), UNAVAILABLE);
        }
        drop(done);
        original.waiting.store(false, Ordering::Release);
        wait_joined(&original);
        assert!(original.finish().is_ok());
        assert!(status(&activity, view.original).unwrap().joined);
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
        while !original.store_started.load(Ordering::Acquire) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(original.store_started.load(Ordering::Acquire));
        let stop_activity = Arc::clone(&activity);
        let (send, receive) = std::sync::mpsc::channel();
        let stop_thread = std::thread::spawn(move || {
            stop(&stop_activity, view.original).unwrap();
            send.send(()).unwrap();
        });
        receive.recv_timeout(Duration::from_secs(2)).unwrap();
        stop_thread.join().unwrap();
        assert!(original.slot.try_lock().is_err());
        drop(gate);
        executor().block_on(done).unwrap();
        wait_joined(&original);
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
        wait_joined(&original);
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
        wait_joined(&original);
        assert!(!original.slot.lock().unwrap().published);
        assert!(original.finish().is_err());
        assert!(status(&activity, view.original).unwrap().joined);
    }
    #[test]
    fn replacing_the_core_after_prepare_cannot_rebind_the_original_reader() {
        let (_sources, runtime, activity, project) = fixture();
        let view = prepare(&activity, &runtime, request(project)).unwrap();
        let original = task(&activity, view.original).unwrap();
        {
            let mut held = runtime.lock().unwrap();
            held.execution_session = Arc::new(held.service.begin_execution_lifecycle().unwrap());
            assert!(!Arc::ptr_eq(
                original.resources.session(),
                &held.execution_session
            ));
        }
        assert!(executor().block_on(read(&activity, view.original)).is_err());
        assert!(!original.slot.lock().unwrap().published);
        assert!(!original.store_started.load(Ordering::Acquire));
        assert!(status(&activity, view.original).unwrap().joined);
        // Only an explicit new read may bind the new Core.
        let fresh = prepare(&activity, &runtime, request(project)).unwrap();
        assert_ne!(fresh.original, view.original);
        assert!(executor().block_on(read(&activity, fresh.original)).is_ok());
    }
    #[test]
    fn status_slot_contention_does_not_discard_the_original_publication() {
        let (_sources, runtime, activity, project) = fixture();
        let view = prepare(&activity, &runtime, request(project)).unwrap();
        let original = task(&activity, view.original).unwrap();
        let (reached, observed) = std::sync::mpsc::channel();
        let (release, wait) = std::sync::mpsc::channel();
        *original.before_publish.lock().unwrap() = Some(Box::new(move || {
            reached.send(()).unwrap();
            wait.recv().unwrap();
        }));
        let mut done = original.start().unwrap();
        observed.recv_timeout(Duration::from_secs(2)).unwrap();
        let polling = original.slot.lock().unwrap();
        release.send(()).unwrap();
        // Observe the real worker taking runtime before blocking on the same
        // slot used by status. No Store guard is taken while that slot is busy.
        let deadline = Instant::now() + Duration::from_secs(2);
        while runtime.try_lock().is_ok() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(runtime.try_lock().is_err());
        assert!(!original.store_started.load(Ordering::Acquire));
        assert!(matches!(
            done.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        drop(polling);
        executor().block_on(done).unwrap();
        wait_joined(&original);
        assert!(matches!(
            original.finish().unwrap(),
            HistoryValue::Page { .. }
        ));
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
    fn lost_prepare_reply_is_discoverable_and_stops_the_same_unstarted_reader() {
        let (_sources, runtime, activity, project) = fixture();
        let view = prepare(&activity, &runtime, request(project)).unwrap();
        let discovered = list(&activity).unwrap();
        assert_eq!(discovered.len(), 1);
        assert_eq!(discovered[0].original, view.original);
        assert!(!discovered[0].started);
        stop(&activity, discovered[0].original).unwrap();
        let stopped = list(&activity).unwrap();
        assert_eq!(stopped.len(), 1);
        assert!(stopped[0].stopped);
        assert!(!stopped[0].started);
        assert!(!stopped[0].joined);
        assert!(list(&activity).unwrap().is_empty());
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
    struct Teardown(Option<Box<dyn FnOnce()>>);
    impl Drop for Teardown {
        fn drop(&mut self) {
            if let Some(run) = self.0.take() {
                run();
            }
        }
    }
    thread_local! { static TEARDOWN: std::cell::RefCell<Option<Teardown>> = const { std::cell::RefCell::new(None) }; }
    #[test]
    fn actual_tls_teardown_keeps_status_and_stop_responsive_until_observer_completion() {
        let (_sources, runtime, activity, project) = fixture();
        let view = prepare(&activity, &runtime, request(project)).unwrap();
        let original = task(&activity, view.original).unwrap();
        let (teardown, entered) = std::sync::mpsc::sync_channel(1);
        let (release, wait) = std::sync::mpsc::sync_channel(1);
        *original.before_publish.lock().unwrap() = Some(Box::new(move || {
            TEARDOWN.with(|slot| {
                *slot.borrow_mut() = Some(Teardown(Some(Box::new(move || {
                    teardown.send(()).unwrap();
                    wait.recv_timeout(Duration::from_secs(5)).unwrap();
                }))))
            });
        }));
        let done = original.start().unwrap();
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        let controller = Arc::clone(&activity);
        let id = original.original;
        let (sent, received) = std::sync::mpsc::sync_channel(1);
        let inspect = std::thread::spawn(move || {
            let seen = status(&controller, id);
            let stopped = stop(&controller, id);
            sent.send((seen, stopped)).unwrap();
        });
        let responsive = received.recv_timeout(Duration::from_secs(2));
        assert!(original.slot.try_lock().is_ok());
        assert!(runtime.try_lock().is_ok());
        assert!(activity.inner.try_lock().is_ok());
        release.send(()).unwrap();
        inspect.join().unwrap();
        let (seen, stopped) = responsive.expect("status or Stop blocked on original TLS teardown");
        assert!(!seen.unwrap().joined);
        stopped.unwrap();
        executor().block_on(done).unwrap();
        wait_joined(&original);
        assert!(original.finish().is_err());
        assert!(status(&activity, id).unwrap().joined);
    }
    #[test]
    fn completed_original_reply_survives_retirement_ledger_contention() {
        let (_sources, runtime, activity, project) = fixture();
        let view = prepare(&activity, &runtime, request(project)).unwrap();
        let original = task(&activity, view.original).unwrap();
        executor().block_on(original.start().unwrap()).unwrap();
        wait_joined(&original);
        let inner = activity.inner.lock().unwrap();
        assert!(original.finish().is_err());
        assert!(original.slot.lock().unwrap().result.is_some());
        assert!(inner.external_history_tasks.contains_key(&view.original));
        drop(inner);
        assert!(matches!(
            original.finish().unwrap(),
            HistoryValue::Page { .. }
        ));
        assert!(status(&activity, view.original).unwrap().joined);
    }
}
