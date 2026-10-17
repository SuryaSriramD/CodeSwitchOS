//! Retained original metadata threads for opt-in review controls. This family
//! performs no provider, process, shell, repository or promotion operation.
use super::{resources::Resources, *};
use crate::DesktopRuntime;
use codeswitch_orchestrator::learning_review::{ReviewMetadataOperation, ReviewMetadataResult};
use serde::{Deserialize, Serialize};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Weak,
    },
    task::{Context, Poll, Waker},
    thread::JoinHandle,
};
const ACTIVE: usize = 8;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Request {
    pub request_id: Uuid,
    pub operation: ReviewMetadataOperation,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct View {
    pub request_id: Uuid,
    pub project: Uuid,
    pub stopped: bool,
    pub returned: bool,
    pub joined: bool,
    pub recovery_required: bool,
    pub result: Option<ReviewMetadataResult>,
    pub error: Option<String>,
    pub publication: Option<Uuid>,
}
struct Slot {
    started: bool,
    handle: Option<JoinHandle<()>>,
    observer: Option<tauri::async_runtime::JoinHandle<()>>,
    native_joined: bool,
    joining: bool,
    returned: bool,
    joined: bool,
    normal_return: bool,
    result: Option<Result<ReviewMetadataResult>>,
    consumed: bool,
    publication: Uuid,
    offered: bool,
}
pub(crate) struct Task {
    owner: Weak<NativeActivity>,
    runtime: Weak<Mutex<DesktopRuntime>>,
    request: Request,
    generation: u64,
    stopped: Arc<AtomicBool>,
    resources: Mutex<Option<Arc<Resources>>>,
    slot: Mutex<Slot>,
    #[cfg(test)]
    cleanup: Mutex<Option<tests::TlsCleanup>>,
    #[cfg(test)]
    panic_payload: Mutex<Option<tests::PanicPayload>>,
}
pub(crate) fn submit(
    activity: &Arc<NativeActivity>,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    request: Request,
) -> Result<View> {
    let task = admit(activity, runtime, request)?;
    task.spawn()?;
    task.view()
}
fn admit(
    activity: &Arc<NativeActivity>,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    request: Request,
) -> Result<Arc<Task>> {
    if request.request_id.is_nil()
        || request.operation.project().is_nil()
        || serde_json::to_vec(&request).map_err(|_| UNAVAILABLE)?.len() > 16 * 1024
    {
        return Err(UNAVAILABLE.into());
    }
    let current = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
    let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
    if let Some(original) = inner.learning_review_tasks.get(&request.request_id) {
        if original.request != request || !original.runtime.ptr_eq(&Arc::downgrade(runtime)) {
            return Err(UNAVAILABLE.into());
        }
        return Ok(Arc::clone(original));
    }
    if inner.capture.is_some()
        || inner.entries.len() >= LIMIT
        || inner.learning_review_tasks.len() >= ACTIVE
    {
        return Err(UNAVAILABLE.into());
    }
    let resources =
        Resources::learning_review(&current, request.request_id, request.operation.project())?;
    let generation = next(&mut inner)?;
    let original = request.request_id;
    let task = Arc::new(Task {
        owner: Arc::downgrade(activity),
        runtime: Arc::downgrade(runtime),
        request,
        generation,
        stopped: Arc::new(AtomicBool::new(false)),
        resources: Mutex::new(Some(Arc::clone(&resources))),
        slot: Mutex::new(Slot {
            started: false,
            handle: None,
            observer: None,
            native_joined: false,
            joining: false,
            returned: false,
            joined: false,
            normal_return: false,
            result: None,
            consumed: false,
            publication: Uuid::new_v4(),
            offered: false,
        }),
        #[cfg(test)]
        cleanup: Mutex::new(None),
        #[cfg(test)]
        panic_payload: Mutex::new(None),
    });
    inner.entries.insert(
        (Family::LearningReview, original),
        Entry {
            family: Family::LearningReview,
            original,
            generation,
            state: State::Held,
            attempted: true,
        },
    );
    inner
        .resources
        .insert((Family::LearningReview, original), resources);
    inner
        .learning_review_tasks
        .insert(original, Arc::clone(&task));
    activity
        .learning_review_controls
        .lock()
        .map_err(|_| UNAVAILABLE)?
        .insert(original, Arc::clone(&task.stopped));
    drop(inner);
    drop(current);
    Ok(task)
}

fn task(activity: &Arc<NativeActivity>, original: Uuid) -> Result<Arc<Task>> {
    activity
        .inner
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .learning_review_tasks
        .get(&original)
        .cloned()
        .ok_or_else(|| UNAVAILABLE.into())
}
pub(crate) fn status(activity: &Arc<NativeActivity>, original: Uuid) -> Result<View> {
    task(activity, original)?.view()
}
pub(crate) fn list(activity: &Arc<NativeActivity>) -> Result<Vec<View>> {
    let tasks = activity
        .inner
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .learning_review_tasks
        .values()
        .cloned()
        .collect::<Vec<_>>();
    tasks.iter().map(|task| task.view()).collect()
}
pub(crate) fn stop(activity: &Arc<NativeActivity>, original: Uuid) -> Result<()> {
    let control = activity
        .learning_review_controls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&original)
        .cloned()
        .ok_or(UNAVAILABLE)?;
    control.store(true, Ordering::Release);
    Ok(())
}
pub(crate) fn stop_all(activity: &Arc<NativeActivity>) {
    for control in activity
        .learning_review_controls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .values()
    {
        control.store(true, Ordering::Release);
    }
}
/// Only a consumed reply from the successfully joined fixed metadata thread may
/// release its native resources. Unknown/panicked owners remain visible.
pub(crate) fn acknowledge(
    activity: &Arc<NativeActivity>,
    original: Uuid,
    publication: Uuid,
) -> Result<()> {
    if original.is_nil() || publication.is_nil() {
        return Err(UNAVAILABLE.into());
    }
    let task = {
        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        match inner.learning_review_tasks.get(&original) {
            Some(task) => Arc::clone(task),
            None => {
                let controls = activity
                    .learning_review_controls
                    .try_lock()
                    .map_err(|_| UNAVAILABLE)?;
                if inner
                    .entries
                    .contains_key(&(Family::LearningReview, original))
                    || inner
                        .resources
                        .contains_key(&(Family::LearningReview, original))
                    || controls.contains_key(&original)
                {
                    return Err(UNAVAILABLE.into());
                }
                // Idempotent metadata-only acknowledgment: no extant owner is
                // released. This is not evidence of a prior database write.
                return Ok(());
            }
        }
    };
    task.observe_join()?;
    let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
    let mut slot = task.slot.try_lock().map_err(|_| UNAVAILABLE)?;
    task.exact(&inner)?;
    if !slot.joined
        || !slot.normal_return
        || slot.result.is_none()
        || slot.consumed
        || !slot.offered
        || slot.publication != publication
    {
        return Err(UNAVAILABLE.into());
    }
    let resources = task.resources.try_lock().map_err(|_| UNAVAILABLE)?;
    match (
        resources.as_ref(),
        inner.resources.get(&(Family::LearningReview, original)),
    ) {
        (Some(original), Some(held)) if Arc::ptr_eq(original, held) => (),
        (None, None) => (),
        _ => return Err(UNAVAILABLE.into()),
    }
    slot.consumed = true;
    next(&mut inner)?;
    inner.entries.remove(&(Family::LearningReview, original));
    inner.resources.remove(&(Family::LearningReview, original));
    inner.learning_review_tasks.remove(&original);
    activity
        .learning_review_controls
        .lock()
        .map_err(|_| UNAVAILABLE)?
        .remove(&original);
    Ok(())
}
impl Task {
    fn spawn(self: &Arc<Self>) -> Result<()> {
        let activity = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.exact(&inner)?;
        let mut retained = self.slot.try_lock().map_err(|_| UNAVAILABLE)?;
        if retained.started {
            return Ok(());
        }
        retained.started = true;
        let (release, wait) = mpsc::channel();
        let worker = Arc::clone(self);
        let handle = std::thread::Builder::new()
            .name(format!(
                "learning-review-metadata-{}",
                self.request.request_id
            ))
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    wait.recv().map_err(|_| UNAVAILABLE)?;
                    #[cfg(test)]
                    if let Some(cleanup) = worker.cleanup.lock().unwrap().take() {
                        tests::install_cleanup(cleanup);
                    }
                    #[cfg(test)]
                    {
                        let payload = worker.panic_payload.lock().unwrap().take();
                        if let Some(payload) = payload {
                            std::panic::panic_any(payload);
                        }
                    }
                    worker.perform()
                }));
                {
                    let mut slot = worker.slot.lock().unwrap_or_else(|p| p.into_inner());
                    slot.normal_return = result.is_ok();
                    if slot.result.is_none() {
                        slot.result = Some(match &result {
                            Ok(Err(e)) => Err(e.clone()),
                            _ => Err(UNAVAILABLE.into()),
                        });
                    }
                    slot.returned = true;
                }
                // A user panic payload may itself block or panic during Drop.
                // Keep every reply/runtime/activity lock free while it drops.
                drop(result);
            })
            .map_err(|_| UNAVAILABLE)?;
        // Retain the exact original handle before release. Sender drop wakes
        // the same receiver negatively, including a failed startup path.
        retained.handle = Some(handle);
        let (observe, observe_wait) = mpsc::sync_channel(1);
        let original = Arc::downgrade(self);
        let observer = tauri::async_runtime::spawn_blocking(move || {
            if observe_wait.recv().is_ok() {
                if let Some(original) = original.upgrade() {
                    original.join_original();
                }
            }
        });
        // Both original and observer are retained before either is released.
        // Only this observer waits through actual worker/TLS destruction.
        retained.observer = Some(observer);
        observe.try_send(()).map_err(|_| UNAVAILABLE)?;
        drop(retained);
        drop(inner);
        release.send(()).map_err(|_| UNAVAILABLE)?;
        Ok(())
    }
    fn exact(&self, inner: &Inner) -> Result<()> {
        if !inner
            .learning_review_tasks
            .get(&self.request.request_id)
            .is_some_and(|task| std::ptr::eq(task.as_ref(), self))
            || !inner
                .entries
                .get(&(Family::LearningReview, self.request.request_id))
                .is_some_and(|e| e.generation == self.generation && e.attempted)
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn perform(&self) -> Result<()> {
        if self.stopped.load(Ordering::Acquire) {
            return Err("Original review metadata request stopped before execution.".into());
        }
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let current = runtime.lock().map_err(|_| UNAVAILABLE)?;
        let resources = self
            .resources
            .try_lock()
            .map_err(|_| UNAVAILABLE)?
            .as_ref()
            .cloned()
            .ok_or(UNAVAILABLE)?;
        if !Arc::ptr_eq(resources.service(), &current.service)
            || !Arc::ptr_eq(resources.session(), &current.execution_session)
            || !Arc::ptr_eq(resources.blobs(), &current.blobs)
        {
            return Err(UNAVAILABLE.into());
        }
        runtime_inspection::same_leases(resources.application_lock(), &current._application_lock)?;
        let activity = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        // Reply readers never wait for Store or a running thread. Obtain this
        // short slot before Store so ordinary status polling cannot abort the
        // one-use metadata operation at its positive boundary.
        let mut slot = self.slot.lock().map_err(|_| UNAVAILABLE)?;
        if slot.result.is_some() || slot.returned {
            return Err(UNAVAILABLE.into());
        }
        // Runtime → actual Store gate → nonblocking activity is the only
        // positive order. No runtime or Store guard crosses an IPC await.
        let mut submission = resources
            .service()
            .prepare_learning_review_metadata(resources.session(), self.request.operation.clone())
            .map_err(|e| e.to_string())?;
        let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.exact(&inner)?;
        if self.stopped.load(Ordering::Acquire)
            || inner.capture.is_some()
            || !Arc::ptr_eq(resources.service(), &current.service)
            || !Arc::ptr_eq(resources.session(), &current.execution_session)
            || !Arc::ptr_eq(resources.blobs(), &current.blobs)
            || !inner
                .resources
                .get(&(Family::LearningReview, self.request.request_id))
                .is_some_and(|held| Arc::ptr_eq(held, &resources))
        {
            return Err(UNAVAILABLE.into());
        }
        runtime_inspection::same_leases(resources.application_lock(), &current._application_lock)?;
        slot.result = Some(submission.execute().map_err(|e| e.to_string()));
        inner
            .entries
            .get_mut(&(Family::LearningReview, self.request.request_id))
            .ok_or(UNAVAILABLE)?
            .state = State::ReturnedRecoveryRequired;
        next(&mut inner)?;
        Ok(())
    }
    fn join_original(&self) {
        let handle = {
            let mut slot = self.slot.lock().unwrap_or_else(|p| p.into_inner());
            if slot.joining || slot.native_joined {
                return;
            }
            let Some(handle) = slot.handle.take() else {
                return;
            };
            slot.joining = true;
            handle
        };
        // is_finished can precede TLS cleanup. No synchronous IPC or task,
        // runtime, Store, or activity lock spans the actual native join.
        let joined = handle.join();
        {
            let mut slot = self.slot.lock().unwrap_or_else(|p| p.into_inner());
            slot.joining = false;
            slot.native_joined = true;
            if joined.is_err() {
                slot.normal_return = false;
                slot.result = Some(Err(UNAVAILABLE.into()));
            }
        }
        // Retain the native join fact before destroying any panic payload.
        drop(joined);
    }
    fn observe_join(&self) -> Result<()> {
        let mut slot = self.slot.try_lock().map_err(|_| UNAVAILABLE)?;
        let observed = match slot.observer.as_mut() {
            Some(observer) => {
                let mut cx = Context::from_waker(Waker::noop());
                match Pin::new(observer).poll(&mut cx) {
                    Poll::Pending => None,
                    Poll::Ready(result) => Some(result),
                }
            }
            None => None,
        };
        if let Some(result) = &observed {
            slot.observer = None;
            slot.joined = result.is_ok() && slot.native_joined;
            if !slot.joined {
                slot.normal_return = false;
                slot.result = Some(Err(UNAVAILABLE.into()));
            }
        }
        drop(slot);
        drop(observed);
        Ok(())
    }
    fn view(&self) -> Result<View> {
        self.observe_join()?;
        let mut slot = self.slot.try_lock().map_err(|_| UNAVAILABLE)?;
        if slot.joined && slot.result.is_some() {
            slot.offered = true;
        }
        let value = slot.joined.then_some(slot.result.as_ref()).flatten();
        Ok(View {
            request_id: self.request.request_id,
            project: self.request.operation.project(),
            stopped: self.stopped.load(Ordering::Acquire),
            returned: slot.returned,
            joined: slot.joined,
            recovery_required: slot.returned && !slot.normal_return,
            result: value.and_then(|v| v.as_ref().ok()).cloned(),
            error: value.and_then(|v| v.as_ref().err()).cloned(),
            publication: slot.offered.then_some(slot.publication),
        })
    }
}

#[cfg(test)]
#[path = "native_activity_learning_review_tests.rs"]
mod tests;
