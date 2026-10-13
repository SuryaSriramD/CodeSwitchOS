//! One retained original for explicit evaluation preparation. Filesystem work is
//! owned here, separately from memory metadata. No inference or promotion occurs.
use super::{resources::Resources, *};
use crate::DesktopRuntime;
use codeswitch_orchestrator::{
    learning::{memory::LearningMemoryInspection, LearningScope},
    learning_evaluation::{
        LearningContextInspection, LearningEvaluationPreparationControl,
        LearningEvaluationPreparationOutcome, LearningEvaluationView, PrepareLearningEvaluation,
    },
};
use serde::Serialize;
use std::{
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc, Weak,
    },
    task::{Context, Poll, Waker},
    thread::JoinHandle,
    time::{Duration, Instant},
};
const ACTIVE: usize = 8;
const DEADLINE: Duration = Duration::from_secs(120);
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct View {
    pub request_id: Uuid,
    pub project: Uuid,
    pub request: PrepareLearningEvaluation,
    pub stopped: bool,
    pub returned: bool,
    pub joined: bool,
    pub recovery_required: bool,
    pub history_only: bool,
    pub result: Option<LearningEvaluationView>,
    pub error: Option<String>,
}
struct Sources {
    memory: Option<LearningMemoryInspection>,
    context: Option<LearningContextInspection>,
}
struct Slot {
    started: bool,
    handle: Option<JoinHandle<()>>,
    observer: Option<tauri::async_runtime::JoinHandle<()>>,
    observer_failure: Option<tauri::Error>,
    returned: bool,
    normal_return: bool,
    joined: bool,
    result: Option<Result<LearningEvaluationPreparationOutcome>>,
}
pub(crate) struct Task {
    activity: Weak<NativeActivity>,
    runtime: Weak<Mutex<DesktopRuntime>>,
    resources: Arc<Resources>,
    request: PrepareLearningEvaluation,
    root: PathBuf,
    generation: u64,
    stopped: Arc<AtomicBool>,
    deadline: Instant,
    sources: Mutex<Sources>,
    slot: Mutex<Slot>,
    native_join: AtomicU8,
    #[cfg(test)]
    before_original: AtomicBool,
    #[cfg(test)]
    source_contentions: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    cleanup: Mutex<Option<tests::Cleanup>>,
}
fn same_request(a: &PrepareLearningEvaluation, b: &PrepareLearningEvaluation) -> bool {
    a.id == b.id
        && a.candidate == b.candidate
        && a.objective == b.objective
        && a.provider == b.provider
}
pub(crate) fn submit(
    activity: &Arc<NativeActivity>,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    request: PrepareLearningEvaluation,
) -> Result<View> {
    let task = admit(activity, runtime, request)?;
    task.start()?;
    task.view()
}
fn admit(
    activity: &Arc<NativeActivity>,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    request: PrepareLearningEvaluation,
) -> Result<Arc<Task>> {
    if request.id.is_nil()
        || request.candidate.project_id.is_nil()
        || request.candidate.proposal_id.is_nil()
        || request.objective.trim().is_empty()
        || request.objective.len() > 16 * 1024
        || serde_json::to_vec(&request).map_err(|_| UNAVAILABLE)?.len() > 20 * 1024
    {
        return Err(UNAVAILABLE.into());
    }
    let current = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
    let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
    if let Some(original) = inner.learning_evaluation_preparations.get(&request.id) {
        if !same_request(&original.request, &request)
            || !original.runtime.ptr_eq(&Arc::downgrade(runtime))
        {
            return Err(UNAVAILABLE.into());
        }
        original.exact(&inner)?;
        return Ok(Arc::clone(original));
    }
    let mut controls = activity
        .learning_evaluation_prepare_controls
        .try_lock()
        .map_err(|_| UNAVAILABLE)?;
    if inner.capture.is_some()
        || inner.entries.len() >= LIMIT
        || inner.learning_evaluation_preparations.len() >= ACTIVE
        || controls.len() != inner.learning_evaluation_preparations.len()
        || inner
            .entries
            .keys()
            .filter(|(f, _)| *f == Family::LearningEvaluationPrepare)
            .count()
            != inner.learning_evaluation_preparations.len()
        || inner
            .resources
            .keys()
            .filter(|(f, _)| *f == Family::LearningEvaluationPrepare)
            .count()
            != inner.learning_evaluation_preparations.len()
    {
        return Err(UNAVAILABLE.into());
    }
    for (id, old) in &inner.learning_evaluation_preparations {
        let key = (Family::LearningEvaluationPrepare, *id);
        if !controls
            .get(id)
            .is_some_and(|v| Arc::ptr_eq(v, &old.stopped))
            || !inner.entries.get(&key).is_some_and(|e| {
                e.generation == old.generation && e.original == *id && e.family == key.0
            })
            || !inner
                .resources
                .get(&key)
                .is_some_and(|r| Arc::ptr_eq(r, &old.resources))
        {
            return Err(UNAVAILABLE.into());
        }
        if old.request.candidate.project_id == request.candidate.project_id {
            let state = old.slot.try_lock().map_err(|_| UNAVAILABLE)?;
            if !state.joined
                || !state.normal_return
                || !state.result.as_ref().is_some_and(|v| matches!(v, Ok(outcome) if outcome.view.phase == "prepared" || outcome.view.phase == "evaluated"))
            {
                return Err(UNAVAILABLE.into());
            }
        }
    }
    let id = request.id;
    let project = request.candidate.project_id;
    let resources = Resources::learning_evaluation_prepare(&current, project, id)?;
    let generation = next(&mut inner)?;
    let task = Arc::new(Task {
        activity: Arc::downgrade(activity),
        runtime: Arc::downgrade(runtime),
        resources: Arc::clone(&resources),
        request,
        root: current.workspace_root.clone(),
        generation,
        stopped: Arc::new(AtomicBool::new(false)),
        deadline: Instant::now() + DEADLINE,
        sources: Mutex::new(Sources {
            memory: None,
            context: None,
        }),
        slot: Mutex::new(Slot {
            started: false,
            handle: None,
            observer: None,
            observer_failure: None,
            returned: false,
            normal_return: false,
            joined: false,
            result: None,
        }),
        native_join: AtomicU8::new(0),
        #[cfg(test)]
        before_original: AtomicBool::new(false),
        #[cfg(test)]
        source_contentions: std::sync::atomic::AtomicUsize::new(0),
        #[cfg(test)]
        cleanup: Mutex::new(None),
    });
    inner.entries.insert(
        (Family::LearningEvaluationPrepare, id),
        Entry {
            family: Family::LearningEvaluationPrepare,
            original: id,
            generation,
            state: State::Held,
            attempted: false,
        },
    );
    inner
        .resources
        .insert((Family::LearningEvaluationPrepare, id), resources);
    inner
        .learning_evaluation_preparations
        .insert(id, Arc::clone(&task));
    controls.insert(id, Arc::clone(&task.stopped));
    Ok(task)
}
fn task(activity: &Arc<NativeActivity>, id: Uuid) -> Result<Arc<Task>> {
    activity
        .inner
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .learning_evaluation_preparations
        .get(&id)
        .cloned()
        .ok_or_else(|| UNAVAILABLE.into())
}
pub(crate) fn status(activity: &Arc<NativeActivity>, id: Uuid) -> Result<View> {
    task(activity, id)?.view()
}
pub(crate) fn tasks(activity: &Arc<NativeActivity>) -> Result<Vec<View>> {
    let tasks = activity
        .inner
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .learning_evaluation_preparations
        .values()
        .cloned()
        .collect::<Vec<_>>();
    tasks.iter().map(|t| t.view()).collect()
}
pub(crate) fn stop(activity: &Arc<NativeActivity>, id: Uuid) -> Result<()> {
    let signal = activity
        .learning_evaluation_prepare_controls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&id)
        .cloned()
        .ok_or(UNAVAILABLE)?;
    signal.store(true, Ordering::Release);
    Ok(())
}
pub(crate) fn stop_all(activity: &Arc<NativeActivity>) {
    for signal in activity
        .learning_evaluation_prepare_controls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .values()
    {
        signal.store(true, Ordering::Release);
    }
}
enum SourceCheckError {
    Contended,
    Invalid(String),
}
fn source_lock<T>(value: &Mutex<T>) -> std::result::Result<MutexGuard<'_, T>, SourceCheckError> {
    value.try_lock().map_err(|error| match error {
        std::sync::TryLockError::WouldBlock => SourceCheckError::Contended,
        std::sync::TryLockError::Poisoned(_) => SourceCheckError::Invalid(UNAVAILABLE.into()),
    })
}
impl Task {
    fn exact(&self, inner: &Inner) -> Result<()> {
        let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
        let controls = activity
            .learning_evaluation_prepare_controls
            .try_lock()
            .map_err(|_| UNAVAILABLE)?;
        self.exact_with_controls(inner, &controls)
    }
    fn exact_with_controls(
        &self,
        inner: &Inner,
        controls: &BTreeMap<Uuid, Arc<AtomicBool>>,
    ) -> Result<()> {
        let key = (Family::LearningEvaluationPrepare, self.request.id);
        if !inner
            .learning_evaluation_preparations
            .get(&self.request.id)
            .is_some_and(|v| std::ptr::eq(v.as_ref(), self))
            || !inner.entries.get(&key).is_some_and(|e| {
                e.original == self.request.id
                    && e.family == key.0
                    && e.generation == self.generation
            })
            || !inner
                .resources
                .get(&key)
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
            || !controls
                .get(&self.request.id)
                .is_some_and(|v| Arc::ptr_eq(v, &self.stopped))
            || !self.resources.learning_evaluation_prepare_matches(
                self.request.candidate.project_id,
                self.request.id,
            )
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn current<'a>(
        &self,
        runtime: &'a Mutex<DesktopRuntime>,
    ) -> Result<MutexGuard<'a, DesktopRuntime>> {
        self.try_current(runtime).map_err(|error| match error {
            SourceCheckError::Contended => UNAVAILABLE.into(),
            SourceCheckError::Invalid(error) => error,
        })
    }
    fn try_current<'a>(
        &self,
        runtime: &'a Mutex<DesktopRuntime>,
    ) -> std::result::Result<MutexGuard<'a, DesktopRuntime>, SourceCheckError> {
        let current = source_lock(runtime)?;
        if !Arc::ptr_eq(self.resources.service(), &current.service)
            || !Arc::ptr_eq(self.resources.session(), &current.execution_session)
            || !Arc::ptr_eq(self.resources.blobs(), &current.blobs)
            || self.root != current.workspace_root
        {
            return Err(SourceCheckError::Invalid(UNAVAILABLE.into()));
        }
        runtime_inspection::same_leases(
            self.resources.application_lock(),
            &current._application_lock,
        )
        .map_err(SourceCheckError::Invalid)?;
        let activity = self
            .activity
            .upgrade()
            .ok_or_else(|| SourceCheckError::Invalid(UNAVAILABLE.into()))?;
        let inner = source_lock(&activity.inner)?;
        let controls = source_lock(&activity.learning_evaluation_prepare_controls)?;
        self.exact_with_controls(&inner, &controls)
            .map_err(SourceCheckError::Invalid)?;
        if inner.capture.is_some() {
            return Err(SourceCheckError::Invalid(UNAVAILABLE.into()));
        }
        Ok(current)
    }
    // Only the retained worker waits for known mutex contention. Each failed
    // attempt drops every source guard; no effect or submission is retried.
    // IPC/start/status retain their nonblocking behavior.
    fn worker_current<'a>(
        &self,
        runtime: &'a Mutex<DesktopRuntime>,
        fresh: bool,
    ) -> Result<MutexGuard<'a, DesktopRuntime>> {
        loop {
            if fresh {
                self.live()?;
            }
            match self.try_current(runtime) {
                Ok(current) => return Ok(current),
                Err(SourceCheckError::Invalid(error)) => return Err(error),
                Err(SourceCheckError::Contended) => {
                    #[cfg(test)]
                    self.source_contentions.fetch_add(1, Ordering::Release);
                    if Instant::now() >= self.deadline {
                        return Err(UNAVAILABLE.into());
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }
    fn live(&self) -> Result<()> {
        if self.stopped.load(Ordering::Acquire) || Instant::now() >= self.deadline {
            return Err("Original evaluation preparation is stopped or expired; original work remains retained.".into());
        }
        Ok(())
    }
    fn check(&self) -> Result<()> {
        self.live()?;
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let _current = self.worker_current(&runtime, true)?;
        self.live()
    }
    fn start(self: &Arc<Self>) -> Result<()> {
        let mut slot = self.slot.try_lock().map_err(|_| UNAVAILABLE)?;
        if slot.started {
            return Ok(());
        }
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let _current = self.current(&runtime)?;
        let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.exact(&inner)?;
        slot.started = true;
        inner
            .entries
            .get_mut(&(Family::LearningEvaluationPrepare, self.request.id))
            .ok_or(UNAVAILABLE)?
            .attempted = true;
        next(&mut inner)?;
        let (release, wait) = mpsc::channel();
        let original = Arc::clone(self);
        slot.handle = Some(
            std::thread::Builder::new()
                .name(format!("learning-evaluation-{}", self.request.id))
                .spawn(move || original.run(wait))
                .map_err(|_| UNAVAILABLE)?,
        );
        let observer = Arc::downgrade(self);
        slot.observer = Some(tauri::async_runtime::spawn_blocking(move || {
            if let Some(original) = observer.upgrade() {
                original.join_original();
            }
        }));
        drop(inner);
        drop(slot);
        drop(_current);
        release.send(()).map_err(|_| UNAVAILABLE.into())
    }
    fn run(self: Arc<Self>, wait: mpsc::Receiver<()>) {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            wait.recv().map_err(|_| UNAVAILABLE)?;
            #[cfg(test)]
            if let Some(cleanup) = self.cleanup.lock().unwrap().take() {
                tests::install_cleanup(cleanup);
            }
            self.perform()
        }));
        let normal = result.is_ok();
        let outcome = match &result {
            Ok(v) => v.clone(),
            Err(_) => {
                Err("Original preparation worker failed; native effects require recovery.".into())
            }
        };
        {
            let mut slot = self.slot.lock().unwrap_or_else(|p| p.into_inner());
            slot.returned = true;
            slot.normal_return = normal;
            slot.result = Some(outcome);
        }
        // Panic payloads may run arbitrary cleanup; no task/source lock spans it.
        drop(result);
    }
    fn perform(&self) -> Result<LearningEvaluationPreparationOutcome> {
        // Original history precedes any fresh current inspection. It never
        // recreates a task, writer, copy, grant, or inference attempt.
        {
            let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
            let _current = self.worker_current(&runtime, false)?;
            #[cfg(test)]
            self.before_original.store(true, Ordering::Release);
            if let Some(original) = self
                .resources
                .service()
                .inspect_learning_evaluation_preparation_original(
                    self.resources.session(),
                    &self.request,
                )
                .map_err(|e| e.to_string())?
            {
                return self.validate_result(original).map(|view| {
                    LearningEvaluationPreparationOutcome {
                        view,
                        history_only: true,
                    }
                });
            }
        }
        self.check()?;
        let scope = LearningScope {
            expected_project_id: self.request.candidate.project_id,
            expected_project_revision: self
                .resources
                .service()
                .snapshot()
                .map_err(|e| e.to_string())?
                .revision,
        };
        let mut sources = self.sources.lock().map_err(|_| UNAVAILABLE)?;
        sources.memory = Some(
            self.resources
                .service()
                .prepare_learning_memory_inspection(
                    self.resources.session(),
                    &scope,
                    &self.request.candidate,
                )
                .map_err(|e| e.to_string())?,
        );
        while !sources
            .memory
            .as_ref()
            .ok_or(UNAVAILABLE)?
            .progress()
            .complete
        {
            self.check()?;
            self.resources
                .service()
                .advance_learning_memory_inspection(
                    self.resources.session(),
                    sources.memory.as_mut().ok_or(UNAVAILABLE)?,
                )
                .map_err(|e| e.to_string())?;
        }
        self.check()?;
        sources.context = Some(
            self.resources
                .service()
                .prepare_learning_context_inspection(
                    self.resources.session(),
                    self.request.candidate.project_id,
                )
                .map_err(|e| e.to_string())?,
        );
        while !sources.context.as_ref().ok_or(UNAVAILABLE)?.complete() {
            self.check()?;
            self.resources
                .service()
                .advance_learning_context_inspection(
                    self.resources.session(),
                    sources.context.as_mut().ok_or(UNAVAILABLE)?,
                )
                .map_err(|e| e.to_string())?;
        }
        self.check()?;
        self.resources
            .service()
            .inspect_learning_memory_control(
                self.resources.session(),
                sources.memory.as_ref().ok_or(UNAVAILABLE)?,
            )
            .map_err(|e| e.to_string())?;
        let control =
            LearningEvaluationPreparationControl::new(Arc::clone(&self.stopped), self.deadline)
                .map_err(|e| e.to_string())?;
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        // Source replacement cannot cross this fixed call. No activity/reply
        // lock spans Store or filesystem work; independent Stop stays atomic.
        let _current = self.worker_current(&runtime, true)?;
        self.live()?;
        let outcome = self
            .resources
            .service()
            .prepare_learning_evaluation_controlled(
                self.resources.session(),
                self.resources.blobs(),
                &self.request,
                &self.root.join("learning-evaluations/copies"),
                &control,
            )
            .map_err(|e| e.to_string());
        // Retain the actual original result even if publication is briefly
        // contended. view() authenticates exact task/resource/control custody
        // before exposing it after the actual worker and observer joins.
        outcome.and_then(|outcome| {
            self.validate_result(outcome.view)
                .map(|view| LearningEvaluationPreparationOutcome {
                    view,
                    history_only: outcome.history_only,
                })
        })
    }
    fn validate_result(&self, result: LearningEvaluationView) -> Result<LearningEvaluationView> {
        if result.id != self.request.id
            || result.project_id != self.request.candidate.project_id
            || result.candidate != self.request.candidate
            || result.objective != self.request.objective
            || result.provider != self.request.provider
            || serde_json::to_vec(&result).map_err(|_| UNAVAILABLE)?.len() > 1024 * 1024
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(result)
    }
    fn join_original(&self) {
        let handle = {
            self.slot
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .handle
                .take()
        };
        let Some(handle) = handle else { return };
        let outcome = handle.join();
        self.native_join
            .store(if outcome.is_ok() { 1 } else { 2 }, Ordering::Release);
        drop(outcome);
    }
    fn view(&self) -> Result<View> {
        let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.exact(&inner)?;
        let mut slot = self.slot.try_lock().map_err(|_| UNAVAILABLE)?;
        let observed = if let Some(observer) = slot.observer.as_mut() {
            let mut cx = Context::from_waker(Waker::noop());
            match Pin::new(observer).poll(&mut cx) {
                Poll::Ready(result) => Some(result),
                Poll::Pending => None,
            }
        } else {
            None
        };
        if let Some(observed) = observed {
            slot.observer = None;
            match observed {
                Ok(()) => {
                    let joined = self.native_join.load(Ordering::Acquire);
                    slot.joined = joined != 0;
                    if joined != 1 {
                        slot.normal_return = false;
                    }
                }
                Err(error) => {
                    slot.observer_failure = Some(error);
                    slot.normal_return = false;
                }
            }
        }
        if slot.joined && !slot.returned {
            slot.returned = true;
            slot.normal_return = false;
        }
        let (result, error) = if slot.joined {
            if !slot.normal_return {
                (
                    None,
                    Some(
                        "Original native preparation ended unexpectedly; recovery is required."
                            .into(),
                    ),
                )
            } else {
                match slot.result.as_ref() {
                    Some(Ok(value)) => (Some(value.view.clone()), None),
                    Some(Err(error)) => (None, Some(error.clone())),
                    None => (None, Some(UNAVAILABLE.into())),
                }
            }
        } else {
            (None, None)
        };
        Ok(View {
            request_id: self.request.id,
            project: self.request.candidate.project_id,
            request: self.request.clone(),
            stopped: self.stopped.load(Ordering::Acquire),
            returned: slot.returned,
            joined: slot.joined,
            history_only: slot.joined
                && slot.normal_return
                && slot
                    .result
                    .as_ref()
                    .is_some_and(|v| v.as_ref().is_ok_and(|outcome| outcome.history_only)),
            recovery_required: slot.returned
                && (error.is_some()
                    || !slot.joined
                    || result
                        .as_ref()
                        .is_some_and(|v| v.phase == "recoveryRequired")),
            result,
            error,
        })
    }
}
#[cfg(test)]
#[path = "native_activity_learning_evaluation_prepare_tests.rs"]
mod tests;
