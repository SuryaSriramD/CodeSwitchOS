//! Original baseline-capture worker custody. Return/join is only observation;
//! no history, idle flag or lost reply can create a fresh capture or settlement.
use super::{
    resources::{Resources, Scope},
    *,
};
use crate::{
    project_capture::{CaptureState, ProjectCaptureJob},
    DesktopRuntime,
};
use codeswitch_orchestrator::capture_desktop::{
    CaptureProjectBaselineRequest, ProjectBaselineView,
};
use std::{
    future::Future,
    pin::Pin,
    sync::{atomic::AtomicBool, mpsc, Weak},
    task::{Context, Poll, Waker},
    thread::JoinHandle,
};

const RETAINED_LIMIT: usize = 16;
const REQUEST_BYTES: usize = 64 * 1024;
type CaptureResult = Result<ProjectBaselineView>;
struct TaskState {
    handle: Option<JoinHandle<()>>,
    attached: bool,
    released: bool,
    ended: bool,
    joining: bool,
    joined: Option<bool>,
    result: Option<CaptureResult>,
    waiter: Option<Waker>,
    reply_retained: bool,
    attempts: u64,
}
/// Strong resource/capture-state owners, weak runtime/ledger backlinks. The
/// original worker is the sole receiver of explicit original commit retries.
pub(super) struct Task {
    owner: Weak<NativeActivity>,
    runtime: Weak<Mutex<DesktopRuntime>>,
    original: Uuid,
    generation: u64,
    resources: Arc<Resources>,
    request: CaptureProjectBaselineRequest,
    capture: Arc<Mutex<CaptureState>>,
    busy: Arc<AtomicBool>,
    retry: mpsc::SyncSender<()>,
    state: Mutex<TaskState>,
}
struct Admission {
    task: Arc<Task>,
    run: Run,
    retry: mpsc::Receiver<()>,
}
struct Run {
    task: Weak<Task>,
    resources: Arc<Resources>,
    finished: bool,
}
struct Reply {
    task: Arc<Task>,
}
enum Prepared {
    Existing(Arc<Task>),
    New(Admission),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TaskView {
    pub original: Uuid,
    pub thread_attached: bool,
    pub start_released: bool,
    pub callback_returned: bool,
    pub original_thread_joined: Option<bool>,
    pub attempts: u64,
    pub result_available: bool,
    pub state: State,
}
struct Member {
    task: Arc<Task>,
    view: TaskView,
}
pub(crate) struct CaptureObservation {
    activity: Observation,
    members: Vec<Member>,
}

pub(crate) async fn capture(
    activity: &Arc<NativeActivity>,
    request: CaptureProjectBaselineRequest,
    runtime: impl FnOnce() -> Result<Arc<Mutex<DesktopRuntime>>>,
) -> CaptureResult {
    let reply = match prepare(activity, request, runtime)? {
        Prepared::Existing(task) => match task.retry_or_result()? {
            Retry::Result(result) => return result,
            Retry::Waiting(reply) => reply,
        },
        Prepared::New(admission) => admission.spawn(ProjectCaptureJob::run)?,
    };
    let task = Arc::clone(&reply.task);
    let result = reply.await;
    task.validate_current()?;
    result
}
fn validate_request(request: &CaptureProjectBaselineRequest) -> Result<()> {
    // Bound retained intent before cloning or admission. The native core still
    // validates command/path semantics; this smaller live-owner budget refuses.
    struct Bound(usize);
    impl std::io::Write for Bound {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_add(bytes.len())
                .filter(|n| *n <= REQUEST_BYTES)
                .ok_or_else(|| std::io::Error::other("capture request bound"))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    if request.command_id.is_empty()
        || request.command_id.len() > 200
        || request.command_id.chars().any(char::is_control)
        || request.expected_project_id.is_nil()
    {
        return Err(UNAVAILABLE.into());
    }
    serde_json::to_writer(Bound(0), request).map_err(|_| UNAVAILABLE.into())
}
fn prepare(
    activity: &Arc<NativeActivity>,
    request: CaptureProjectBaselineRequest,
    runtime: impl FnOnce() -> Result<Arc<Mutex<DesktopRuntime>>>,
) -> Result<Prepared> {
    validate_request(&request)?;
    let mut ticket = {
        let mut inner = activity.lock()?;
        if let Some(original) = inner.capture_keys.get(&request.command_id) {
            let task = inner
                .project_captures
                .get(original)
                .cloned()
                .ok_or(UNAVAILABLE)?;
            if task.request != request {
                return Err(UNAVAILABLE.into());
            }
            drop(inner);
            let current = runtime()?;
            if !task.runtime.ptr_eq(&Arc::downgrade(&current)) {
                return Err(UNAVAILABLE.into());
            }
            task.validate_current()?;
            return Ok(Prepared::Existing(task));
        }
        if inner.capture.is_some()
            || inner.capture_active.is_some()
            || inner.entries.len() >= LIMIT
            || inner.capture_keys.len() >= RETAINED_LIMIT
        {
            return Err(UNAVAILABLE.into());
        }
        // Fix this native UUID before runtime extraction. Reserved-but-lost is
        // never absent: the key survives even if every later step fails.
        let original = Uuid::new_v4();
        let generation = next(&mut inner)?;
        inner.capture_active = Some(original);
        inner
            .capture_keys
            .insert(request.command_id.clone(), original);
        inner.entries.insert(
            (Family::ProjectCapture, original),
            Entry {
                family: Family::ProjectCapture,
                original,
                generation,
                state: State::Held,
                attempted: false,
            },
        );
        Ticket {
            owner: Arc::clone(activity),
            family: Family::ProjectCapture,
            original,
            generation,
            returned: false,
        }
    };
    let runtime = runtime()?;
    let resources = ticket.bind_runtime(
        &runtime,
        Scope::ProjectCapture {
            project: request.expected_project_id,
            original: ticket.original,
        },
    )?;
    ticket.begin()?;
    ticket
        .capture_task(resources, &runtime, request)
        .map(Prepared::New)
}
impl Ticket {
    fn capture_task(
        mut self,
        resources: Arc<Resources>,
        runtime: &Arc<Mutex<DesktopRuntime>>,
        request: CaptureProjectBaselineRequest,
    ) -> Result<Admission> {
        if self.family != Family::ProjectCapture
            || !resources.capture_matches(request.expected_project_id, self.original)
        {
            return Err(UNAVAILABLE.into());
        }
        let (capture, busy) = {
            let runtime = runtime.lock().map_err(|_| UNAVAILABLE)?;
            if !Arc::ptr_eq(resources.service(), &runtime.service)
                || !Arc::ptr_eq(resources.session(), &runtime.execution_session)
                || !Arc::ptr_eq(resources.blobs(), &runtime.blobs)
            {
                return Err(UNAVAILABLE.into());
            }
            (
                Arc::clone(&runtime.capture_state),
                Arc::clone(&runtime.capture_busy),
            )
        };
        let (sender, retry) = mpsc::sync_channel(1);
        let task = Arc::new(Task {
            owner: Arc::downgrade(&self.owner),
            runtime: Arc::downgrade(runtime),
            original: self.original,
            generation: self.generation,
            resources: Arc::clone(&resources),
            request,
            capture,
            busy,
            retry: sender,
            state: Mutex::new(TaskState {
                handle: None,
                attached: false,
                released: false,
                ended: false,
                joining: false,
                joined: None,
                result: None,
                waiter: None,
                reply_retained: false,
                attempts: 1,
            }),
        });
        {
            let mut inner = self.owner.lock()?;
            if inner.capture.is_some()
                || !self.exact(&mut inner)?.attempted
                || inner.capture_keys.get(&task.request.command_id) != Some(&self.original)
                || inner.project_captures.contains_key(&self.original)
                || !inner
                    .resources
                    .get(&(self.family, self.original))
                    .is_some_and(|r| Arc::ptr_eq(r, &resources))
            {
                return Err(UNAVAILABLE.into());
            }
            next(&mut inner)?;
            inner
                .project_captures
                .insert(self.original, Arc::clone(&task));
        }
        self.returned = true;
        Ok(Admission {
            task: Arc::clone(&task),
            run: Run {
                task: Arc::downgrade(&task),
                resources,
                finished: false,
            },
            retry,
        })
    }
}
impl Admission {
    fn spawn(
        self,
        work: impl Fn(ProjectCaptureJob) -> CaptureResult + Send + 'static,
    ) -> Result<Reply> {
        self.spawn_with(work, |work| {
            std::thread::Builder::new()
                .name("codeswitch-project-capture".into())
                .spawn(work)
        })
    }
    fn spawn_with(
        self,
        work: impl Fn(ProjectCaptureJob) -> CaptureResult + Send + 'static,
        spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<JoinHandle<()>>,
    ) -> Result<Reply> {
        let Admission { task, run, retry } = self;
        task.validate_current()?;
        {
            let owner = task.owner.upgrade().ok_or(UNAVAILABLE)?;
            let inner = owner.lock()?;
            task.exact(&inner)?;
            if inner.capture.is_some() {
                return Err(UNAVAILABLE.into());
            }
        }
        let (release, wait) = mpsc::sync_channel(1);
        let handle = spawn(Box::new(move || {
            if wait.recv().is_err() { return; }
            let mut initial = true;
            loop {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let task = run.validate_started()?;
                    let job = if initial {
                        ProjectCaptureJob::prepare_native(Arc::clone(&run.resources), Arc::clone(&task.capture), &task.busy, task.request.clone())?
                    } else {
                        ProjectCaptureJob::retry_native(Arc::clone(&run.resources), Arc::clone(&task.capture), &task.busy, task.request.clone())?
                    };
                    work(job)
                })).unwrap_or_else(|_| Err("The original snapshot was interrupted. Its pending publication remains retained.".into()));
                initial = false; // Even panic/all-absent cannot recapture.
                let done = result.is_ok();
                if run.publish(result).is_err() || done || retry.recv().is_err() { break; }
            }
            run.complete();
        })).map_err(|_| UNAVAILABLE)?;
        {
            let mut state = task.state.lock().unwrap_or_else(|p| p.into_inner());
            state.handle = Some(handle);
            state.attached = true; // Before any post-spawn refusal.
            let owner = task.owner.upgrade().ok_or(UNAVAILABLE)?;
            let mut inner = owner.lock()?;
            task.exact(&inner)?;
            next(&mut inner)?;
            if inner.capture.is_some() || task.state.is_poisoned() {
                return Err(UNAVAILABLE.into());
            }
            state.released = true;
            state.reply_retained = true;
            release.send(()).map_err(|_| UNAVAILABLE)?;
        }
        Ok(Reply { task })
    }
}
impl Run {
    fn validate_started(&self) -> Result<Arc<Task>> {
        let task = self.task.upgrade().ok_or(UNAVAILABLE)?;
        if !Arc::ptr_eq(&self.resources, &task.resources) {
            return Err(UNAVAILABLE.into());
        }
        {
            let state = task.state.lock().map_err(|_| UNAVAILABLE)?;
            let owner = task.owner.upgrade().ok_or(UNAVAILABLE)?;
            let inner = owner.lock()?;
            task.exact(&inner)?;
            if !state.attached || !state.released || state.ended || state.result.is_some() {
                return Err(UNAVAILABLE.into());
            }
        }
        task.validate_current()?;
        Ok(task)
    }
    fn publish(&self, result: CaptureResult) -> Result<()> {
        self.task.upgrade().ok_or(UNAVAILABLE)?.publish(result)
    }
    fn complete(mut self) {
        if let Some(task) = self.task.upgrade() {
            self.finished = task.end(State::ReturnedRecoveryRequired).is_ok();
        }
    }
}
impl Drop for Run {
    fn drop(&mut self) {
        if !self.finished {
            if let Some(task) = self.task.upgrade() {
                let _ = task.end(State::LostRecoveryRequired);
            }
        }
    }
}
enum Retry {
    Result(CaptureResult),
    Waiting(Reply),
}
impl Task {
    fn exact(&self, inner: &Inner) -> Result<()> {
        if inner.capture_keys.get(&self.request.command_id) != Some(&self.original)
            || !inner
                .entries
                .get(&(Family::ProjectCapture, self.original))
                .is_some_and(|e| e.generation == self.generation && e.attempted)
            || !inner
                .resources
                .get(&(Family::ProjectCapture, self.original))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
            || !inner
                .project_captures
                .get(&self.original)
                .is_some_and(|t| std::ptr::eq(t.as_ref(), self))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn validate_current(&self) -> Result<()> {
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        {
            let runtime = runtime.lock().map_err(|_| UNAVAILABLE)?;
            if !Arc::ptr_eq(self.resources.service(), &runtime.service)
                || !Arc::ptr_eq(self.resources.session(), &runtime.execution_session)
                || !Arc::ptr_eq(self.resources.blobs(), &runtime.blobs)
                || !Arc::ptr_eq(&self.capture, &runtime.capture_state)
                || !Arc::ptr_eq(&self.busy, &runtime.capture_busy)
            {
                return Err(UNAVAILABLE.into());
            }
            super::runtime_inspection::same_leases(
                self.resources.application_lock(),
                &runtime._application_lock,
            )?;
        }
        // Authenticated same-Core read; no preparation, source traversal or put.
        self.resources
            .service()
            .pending_project_baselines(self.resources.session())
            .map_err(|_| UNAVAILABLE)?;
        Ok(())
    }
    fn publish(&self, result: CaptureResult) -> Result<()> {
        let wake = {
            let mut state = self.state.lock().map_err(|_| UNAVAILABLE)?;
            let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
            let mut inner = owner.lock()?;
            self.exact(&inner)?;
            if state.ended || state.result.is_some() {
                return Err(UNAVAILABLE.into());
            }
            next(&mut inner)?;
            state.result = Some(result);
            state.waiter.take()
        };
        if let Some(wake) = wake {
            wake.wake();
        }
        Ok(())
    }
    fn end(&self, kind: State) -> Result<()> {
        let wake = {
            let mut state = self.state.lock().map_err(|_| UNAVAILABLE)?;
            let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
            let mut inner = owner.lock()?;
            self.exact(&inner)?;
            if state.ended {
                return Err(UNAVAILABLE.into());
            }
            next(&mut inner)?;
            state.ended = true;
            // Only a known successful capture permits another user capture.
            // The old native activity still remains recovery-required, so this
            // is neither physical settlement nor all-writer absence.
            if state.result.as_ref().is_some_and(|result| result.is_ok())
                && inner.capture_active == Some(self.original)
            {
                inner.capture_active = None;
            }
            if state.result.is_none() {
                state.result = Some(Err(UNAVAILABLE.into()));
            }
            inner
                .entries
                .get_mut(&(Family::ProjectCapture, self.original))
                .ok_or(UNAVAILABLE)?
                .state = kind;
            state.waiter.take()
        };
        if let Some(wake) = wake {
            wake.wake();
        }
        Ok(())
    }
    fn retry_or_result(self: &Arc<Self>) -> Result<Retry> {
        self.validate_current()?;
        let mut state = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        self.exact(&inner)?;
        let result = state
            .result
            .as_ref()
            .ok_or("The original snapshot is still running. Check the same request.")?;
        if result.is_ok() || state.ended || state.reply_retained {
            return Ok(Retry::Result(result.clone()));
        }
        // An explicit exact-original retry can only wake the retained worker's
        // commit/ACK branch. It cannot prepare again even if history disappears.
        let attempts = state.attempts.checked_add(1).ok_or(UNAVAILABLE)?;
        next(&mut inner)?;
        state.result = None;
        state.attempts = attempts;
        state.reply_retained = true;
        self.retry.try_send(()).map_err(|_| UNAVAILABLE)?;
        Ok(Retry::Waiting(Reply {
            task: Arc::clone(self),
        }))
    }
    fn observe(&self, join: bool) -> Result<TaskView> {
        let mut state = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        self.exact(&inner)?;
        if state.joining {
            return Err(UNAVAILABLE.into());
        }
        if state.attached && state.handle.is_none() && state.joined.is_none() {
            return Err(UNAVAILABLE.into());
        }
        if join && state.handle.as_ref().is_some_and(|h| h.is_finished()) {
            let handle = state.handle.take().ok_or(UNAVAILABLE)?;
            state.joining = true;
            next(&mut inner)?;
            drop(inner);
            drop(state);
            #[cfg(test)]
            tests::notify_join_unlocked();
            let joined = handle.join().is_ok();
            state = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
            inner = owner.lock()?;
            self.exact(&inner)?;
            if !state.joining || state.handle.is_some() || state.joined.is_some() {
                return Err(UNAVAILABLE.into());
            }
            next(&mut inner)?;
            state.joining = false;
            state.joined = Some(joined);
        }
        Ok(TaskView {
            original: self.original,
            thread_attached: state.attached,
            start_released: state.released,
            callback_returned: state.ended,
            original_thread_joined: state.joined,
            attempts: state.attempts,
            result_available: state.result.is_some(),
            state: inner
                .entries
                .get(&(Family::ProjectCapture, self.original))
                .ok_or(UNAVAILABLE)?
                .state,
        })
    }
}
impl Future for Reply {
    type Output = CaptureResult;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        // Executor clone/drop hooks may reenter observation. Neither may run
        // while holding the original task mutex, including replacement polls.
        let next = cx.waker().clone();
        let (result, previous) = {
            let mut state = match self.task.state.lock() {
                Ok(s) => s,
                Err(_) => return Poll::Ready(Err(UNAVAILABLE.into())),
            };
            if let Some(result) = &state.result {
                (Poll::Ready(result.clone()), None)
            } else {
                (Poll::Pending, state.waiter.replace(next))
            }
        };
        drop(previous);
        result
    }
}
impl Drop for Reply {
    fn drop(&mut self) {
        let wake = {
            let mut state = self.task.state.lock().unwrap_or_else(|p| p.into_inner());
            state.reply_retained = false;
            state.waiter.take()
        };
        // Executor wake ownership may run arbitrary destructors. Release it
        // outside the task lock while preserving the original worker/attempt.
        drop(wake);
    }
}

#[allow(dead_code)] // No complete all-writer barrier/activation issuer exists.
impl Collection {
    pub(crate) fn observe_project_captures(&self) -> Result<CaptureObservation> {
        let tasks = {
            let inner = self.owner.lock()?;
            if inner.capture != Some(self.id) {
                return Err(UNAVAILABLE.into());
            }
            let entries = inner
                .entries
                .values()
                .filter(|e| e.family == Family::ProjectCapture)
                .collect::<Vec<_>>();
            if entries.len() != inner.project_captures.len()
                || entries.len() != inner.capture_keys.len()
                || entries
                    .iter()
                    .any(|e| !inner.project_captures.contains_key(&e.original))
            {
                return Err(UNAVAILABLE.into());
            }
            inner.project_captures.values().cloned().collect::<Vec<_>>()
        };
        for task in &tasks {
            task.validate_current()?;
            task.observe(true)?;
        }
        let activity = self.observe()?;
        let mut members = Vec::with_capacity(tasks.len());
        for task in tasks {
            let view = task.observe(false)?;
            members.push(Member { task, view });
        }
        self.revalidate(&activity)?;
        Ok(CaptureObservation { activity, members })
    }
    pub(crate) fn revalidate_project_captures(&self, observed: &CaptureObservation) -> Result<()> {
        self.revalidate(&observed.activity)?;
        for member in &observed.members {
            member.task.validate_current()?;
            if member.task.observe(false)? != member.view {
                return Err(UNAVAILABLE.into());
            }
        }
        self.revalidate(&observed.activity)
    }
}
#[cfg(test)]
#[path = "native_activity_project_capture_tests.rs"]
mod tests;
