//! Retained original metadata threads for explicit memory restrictions. This family
//! performs no provider, process, shell, repository or promotion operation.
use super::{resources::Resources, *};
use crate::DesktopRuntime;
use codeswitch_orchestrator::learning::memory::{
    LearningMemoryMetadataOperation, LearningMemoryMetadataResult,
};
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
    pub operation: LearningMemoryMetadataOperation,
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
    pub result: Option<LearningMemoryMetadataResult>,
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
    result: Option<Result<LearningMemoryMetadataResult>>,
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
    if let Some(original) = inner.learning_memory_tasks.get(&request.request_id) {
        if original.request != request || !original.runtime.ptr_eq(&Arc::downgrade(runtime)) {
            return Err(UNAVAILABLE.into());
        }
        return Ok(Arc::clone(original));
    }
    if inner.capture.is_some()
        || inner.entries.len() >= LIMIT
        || inner.learning_memory_tasks.len() >= ACTIVE
    {
        return Err(UNAVAILABLE.into());
    }
    let resources =
        Resources::learning_memory(&current, request.request_id, request.operation.project())?;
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
    });
    inner.entries.insert(
        (Family::LearningMemory, original),
        Entry {
            family: Family::LearningMemory,
            original,
            generation,
            state: State::Held,
            attempted: true,
        },
    );
    inner
        .resources
        .insert((Family::LearningMemory, original), resources);
    inner
        .learning_memory_tasks
        .insert(original, Arc::clone(&task));
    activity
        .learning_memory_controls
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
        .learning_memory_tasks
        .get(&original)
        .cloned()
        .ok_or_else(|| UNAVAILABLE.into())
}
pub(crate) fn status(activity: &Arc<NativeActivity>, original: Uuid) -> Result<View> {
    let task = task(activity, original)?;
    task.view()
}
pub(crate) fn list(activity: &Arc<NativeActivity>) -> Result<Vec<View>> {
    let tasks = activity
        .inner
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .learning_memory_tasks
        .values()
        .cloned()
        .collect::<Vec<_>>();
    tasks.iter().map(|task| task.view()).collect()
}
pub(crate) fn stop(activity: &Arc<NativeActivity>, original: Uuid) -> Result<()> {
    let control = activity
        .learning_memory_controls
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
        .learning_memory_controls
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
        match inner.learning_memory_tasks.get(&original) {
            Some(task) => Arc::clone(task),
            None => {
                let controls = activity
                    .learning_memory_controls
                    .try_lock()
                    .map_err(|_| UNAVAILABLE)?;
                if inner
                    .entries
                    .contains_key(&(Family::LearningMemory, original))
                    || inner
                        .resources
                        .contains_key(&(Family::LearningMemory, original))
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
        inner.resources.get(&(Family::LearningMemory, original)),
    ) {
        (Some(original), Some(held)) if Arc::ptr_eq(original, held) => (),
        (None, None) => (),
        _ => return Err(UNAVAILABLE.into()),
    }
    slot.consumed = true;
    next(&mut inner)?;
    inner.entries.remove(&(Family::LearningMemory, original));
    inner.resources.remove(&(Family::LearningMemory, original));
    inner.learning_memory_tasks.remove(&original);
    activity
        .learning_memory_controls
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
                "learning-memory-metadata-{}",
                self.request.request_id
            ))
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    wait.recv().map_err(|_| UNAVAILABLE)?;
                    #[cfg(test)]
                    if let Some(cleanup) = worker.cleanup.lock().map_err(|_| UNAVAILABLE)?.take() {
                        tests::install_cleanup(cleanup);
                    }
                    worker.perform()
                }));
                let mut slot = worker.slot.lock().unwrap_or_else(|p| p.into_inner());
                slot.normal_return = result.is_ok();
                if slot.result.is_none() {
                    slot.result = Some(match result {
                        Ok(Err(e)) => Err(e),
                        _ => Err(UNAVAILABLE.into()),
                    });
                }
                slot.returned = true;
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
        // Retain both real handles before releasing either thread. The join
        // observer alone waits through actual original TLS teardown.
        retained.observer = Some(observer);
        observe.try_send(()).map_err(|_| UNAVAILABLE)?;
        drop(retained);
        drop(inner);
        release.send(()).map_err(|_| UNAVAILABLE)?;
        Ok(())
    }
    fn exact(&self, inner: &Inner) -> Result<()> {
        if !inner
            .learning_memory_tasks
            .get(&self.request.request_id)
            .is_some_and(|task| std::ptr::eq(task.as_ref(), self))
            || !inner
                .entries
                .get(&(Family::LearningMemory, self.request.request_id))
                .is_some_and(|e| e.generation == self.generation && e.attempted)
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn sources(&self) -> Result<Arc<Resources>> {
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let current = runtime.lock().map_err(|_| UNAVAILABLE)?;
        let resources = self
            .resources
            .lock()
            .map_err(|_| UNAVAILABLE)?
            .as_ref()
            .cloned()
            .ok_or(UNAVAILABLE)?;
        self.current(&current, &resources)?;
        Ok(resources)
    }
    fn current(&self, current: &DesktopRuntime, resources: &Arc<Resources>) -> Result<()> {
        if !Arc::ptr_eq(resources.service(), &current.service)
            || !Arc::ptr_eq(resources.session(), &current.execution_session)
            || !Arc::ptr_eq(resources.blobs(), &current.blobs)
        {
            return Err(UNAVAILABLE.into());
        }
        runtime_inspection::same_leases(resources.application_lock(), &current._application_lock)
    }
    fn live(&self, end: std::time::Instant) -> Result<()> {
        if self.stopped.load(Ordering::Acquire) || std::time::Instant::now() >= end {
            return Err("Original memory metadata request stopped or reached its bounded inspection deadline.".into());
        }
        Ok(())
    }
    fn perform(&self) -> Result<()> {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(120);
        self.live(end)?;
        let resources = self.sources()?;
        let service = resources.service();
        let session = resources.session();
        let operation = &self.request.operation;
        // Each full-cut page has its own native Store guard. No runtime,
        // activity, reply or resource mutex spans scans or blob reconstruction.
        let recovered = match operation {
            LearningMemoryMetadataOperation::Change { request } => service
                .recover_learning_memory_change(session, request)
                .map_err(|e| e.to_string())?
                .map(|v| LearningMemoryMetadataResult::View(Box::new(v))),
            _ => None,
        };
        if let Some(result) = recovered {
            return self.publish_read(&resources, result, end);
        }
        if let LearningMemoryMetadataOperation::Original { original, .. } = operation {
            let view = service
                .read_original_learning_memory_control(
                    session,
                    operation.scope(),
                    operation.candidate().proposal_id,
                    *original,
                )
                .map_err(|e| e.to_string())?;
            return self.publish_read(
                &resources,
                LearningMemoryMetadataResult::View(Box::new(view)),
                end,
            );
        }
        let mut context = service
            .prepare_learning_context_inspection(session, operation.project())
            .map_err(|e| e.to_string())?;
        while !context.complete() {
            self.live(end)?;
            service
                .advance_learning_context_inspection(session, &mut context)
                .map_err(|e| e.to_string())?;
        }
        let mut inspection = service
            .prepare_learning_memory_inspection(session, operation.scope(), operation.candidate())
            .map_err(|e| e.to_string())?;
        while !inspection.progress().complete {
            self.live(end)?;
            service
                .advance_learning_memory_inspection(session, &mut inspection)
                .map_err(|e| e.to_string())?;
        }
        self.live(end)?;
        match operation {
            LearningMemoryMetadataOperation::Change { request } => {
                let mut prepared = service
                    .prepare_learning_memory_control(
                        session,
                        resources.blobs(),
                        request,
                        inspection,
                    )
                    .map_err(|e| e.to_string())?;
                while !prepared.ready().map_err(|e| e.to_string())? {
                    self.live(end)?;
                    service
                        .advance_learning_memory_control(session, &mut prepared)
                        .map_err(|e| e.to_string())?;
                }
                let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
                let current = runtime.lock().map_err(|_| UNAVAILABLE)?;
                self.current(&current, &resources)?;
                let mut slot = self.slot.lock().map_err(|_| UNAVAILABLE)?;
                if slot.result.is_some() || slot.returned {
                    return Err(UNAVAILABLE.into());
                }
                let mut submission = service
                    .prepare_learning_memory_submission(session, resources.blobs(), &mut prepared)
                    .map_err(|e| e.to_string())?;
                let activity = self.owner.upgrade().ok_or(UNAVAILABLE)?;
                let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
                self.positive(&inner, &resources, end)?;
                slot.result = Some(
                    submission
                        .execute()
                        .map(|v| LearningMemoryMetadataResult::View(Box::new(v)))
                        .map_err(|e| e.to_string()),
                );
                self.returning(&mut inner)?;
                Ok(())
            }
            LearningMemoryMetadataOperation::Inspect { .. } => {
                let view = service
                    .inspect_learning_memory_control(session, &inspection)
                    .map_err(|e| e.to_string())?;
                self.publish_read(
                    &resources,
                    LearningMemoryMetadataResult::View(Box::new(view)),
                    end,
                )
            }
            LearningMemoryMetadataOperation::History { before, limit, .. } => {
                let page = service
                    .learning_memory_control_history(session, &inspection, *before, *limit)
                    .map_err(|e| e.to_string())?;
                self.publish_read(
                    &resources,
                    LearningMemoryMetadataResult::History(Box::new(page)),
                    end,
                )
            }
            LearningMemoryMetadataOperation::Original { original, .. } => {
                let view = service
                    .read_original_learning_memory_control(
                        session,
                        operation.scope(),
                        operation.candidate().proposal_id,
                        *original,
                    )
                    .map_err(|e| e.to_string())?;
                self.publish_read(
                    &resources,
                    LearningMemoryMetadataResult::View(Box::new(view)),
                    end,
                )
            }
        }
    }
    fn positive(
        &self,
        inner: &Inner,
        resources: &Arc<Resources>,
        end: std::time::Instant,
    ) -> Result<()> {
        self.live(end)?;
        self.exact(inner)?;
        if inner.capture.is_some()
            || !inner
                .resources
                .get(&(Family::LearningMemory, self.request.request_id))
                .is_some_and(|held| Arc::ptr_eq(held, resources))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn returning(&self, inner: &mut Inner) -> Result<()> {
        inner
            .entries
            .get_mut(&(Family::LearningMemory, self.request.request_id))
            .ok_or(UNAVAILABLE)?
            .state = State::ReturnedRecoveryRequired;
        next(inner)?;
        Ok(())
    }
    fn publish_read(
        &self,
        resources: &Arc<Resources>,
        result: LearningMemoryMetadataResult,
        end: std::time::Instant,
    ) -> Result<()> {
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let current = runtime.lock().map_err(|_| UNAVAILABLE)?;
        self.current(&current, resources)?;
        let mut slot = self.slot.lock().map_err(|_| UNAVAILABLE)?;
        if slot.result.is_some() || slot.returned {
            return Err(UNAVAILABLE.into());
        }
        let mut publication = resources
            .service()
            .prepare_learning_memory_read_publication(
                resources.session(),
                &self.request.operation,
                result,
            )
            .map_err(|e| e.to_string())?;
        let activity = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.positive(&inner, resources, end)?;
        slot.result = Some(publication.publish().map_err(|e| e.to_string()));
        self.returning(&mut inner)
    }
    fn join_original(&self) {
        let handle = {
            let mut slot = self.slot.lock().unwrap_or_else(|p| p.into_inner());
            if slot.joining || slot.joined {
                return;
            }
            let Some(handle) = slot.handle.take() else {
                return;
            };
            slot.joining = true;
            handle
        };
        // is_finished may precede TLS destruction. No task/source/ledger lock
        // or synchronous status IPC waits for this actual join.
        let joined = handle.join();
        let mut slot = self.slot.lock().unwrap_or_else(|p| p.into_inner());
        slot.joining = false;
        if joined.is_ok() {
            slot.native_joined = true;
        } else {
            slot.normal_return = false;
            slot.result = Some(Err(UNAVAILABLE.into()));
        }
    }
    fn view(&self) -> Result<View> {
        let mut slot = self.slot.try_lock().map_err(|_| UNAVAILABLE)?;
        if slot
            .observer
            .as_ref()
            .is_some_and(|h| h.inner().is_finished())
        {
            let mut cx = Context::from_waker(Waker::noop());
            if let Poll::Ready(result) =
                Pin::new(slot.observer.as_mut().ok_or(UNAVAILABLE)?).poll(&mut cx)
            {
                slot.observer = None;
                slot.joined = result.is_ok() && slot.native_joined;
                if !slot.joined {
                    slot.normal_return = false;
                    slot.result = Some(Err(UNAVAILABLE.into()));
                }
            }
        }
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
#[path = "native_activity_learning_memory_tests.rs"]
mod tests;
