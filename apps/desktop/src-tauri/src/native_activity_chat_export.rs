//! Original chat/checkpoint export worker custody. Readable history and returned
//! callbacks never create a new worker, chooser, output or settlement proof.
use super::{
    resources::{Resources, Scope},
    *,
};
use crate::{
    chat_export::{
        activity::{Original, OriginalView, Request},
        ChatExportBroker,
    },
    DesktopRuntime,
};
use codeswitch_orchestrator::chat_export::{ArchiveExportCancelRequest, ArchiveExportOperation};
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

const ORIGINALS: usize = 32;
const REQUEST_LIMIT: usize = 64 * 1024;
type ReplyResult = Result<ArchiveExportOperation>;
pub(super) struct Control {
    project: Uuid,
    stop: Arc<AtomicBool>,
}
struct StateData {
    handle: Option<JoinHandle<()>>,
    attached: bool,
    released: bool,
    ended: bool,
    joining: bool,
    joined: Option<bool>,
    reply: Option<ReplyResult>,
    waiter: Option<Waker>,
}
pub(crate) struct Task {
    owner: Weak<NativeActivity>,
    runtime: Weak<Mutex<DesktopRuntime>>,
    original: Uuid,
    generation: u64,
    project: Uuid,
    request: Vec<u8>,
    resources: Arc<Resources>,
    original_owner: Arc<Original>,
    stop: Arc<AtomicBool>,
    state: Mutex<StateData>,
}
struct Admission {
    task: Arc<Task>,
    run: Run,
}
struct Run {
    task: Weak<Task>,
    original: Arc<Original>,
    finished: bool,
}
struct Reply {
    task: Arc<Task>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TaskView {
    pub original: Uuid,
    pub state: State,
    pub thread_attached: bool,
    pub start_released: bool,
    pub callback_returned: bool,
    pub joined: Option<bool>,
    pub stop_requested: bool,
    pub slot: OriginalView,
}
struct Member {
    task: Arc<Task>,
    view: TaskView,
}
pub(crate) struct ExportObservation {
    activity: Observation,
    members: Vec<Member>,
}

pub(crate) async fn begin(
    activity: &Arc<NativeActivity>,
    broker: ChatExportBroker,
    request: Request,
    runtime: impl FnOnce() -> Result<Arc<Mutex<DesktopRuntime>>>,
    app: Option<tauri::AppHandle>,
) -> ReplyResult {
    match prepare(activity, broker, request, runtime)? {
        Prepared::Existing(task) => task.inspect_original(),
        Prepared::New(admission) => admission.spawn(app)?.await,
    }
}
pub(crate) fn cancel_original(
    activity: &Arc<NativeActivity>,
    request: &ArchiveExportCancelRequest,
) -> Result<Option<Arc<Task>>> {
    let (task, stop) = {
        // Poison cannot revoke access to an already-retained negative control.
        let inner = activity.inner.lock().unwrap_or_else(|p| p.into_inner());
        let Some(control) = inner.export_controls.get(&request.operation_id) else {
            return if inner
                .entries
                .contains_key(&(Family::ChatExport, request.operation_id))
            {
                Err(UNAVAILABLE.into())
            } else {
                Ok(None)
            };
        };
        if control.project != request.project_id {
            return Err(UNAVAILABLE.into());
        }
        (
            inner.export_tasks.get(&request.operation_id).cloned(),
            Arc::clone(&control.stop),
        )
    };
    // Negative signal precedes all runtime/slot/Store reads and never needs a
    // current startup runtime. Durable cancellation remains the native journal.
    stop.store(true, Ordering::Release);
    if let Ok(mut inner) = activity.inner.try_lock() {
        let _ = next(&mut inner);
    }
    match task {
        Some(task) => Ok(Some(task)),
        None => Err(
            "Stop was requested for the original export; its native outcome is not yet available."
                .into(),
        ),
    }
}
impl Task {
    pub(crate) fn cancel(&self, request: &ArchiveExportCancelRequest) -> ReplyResult {
        self.original_owner.cancel(request)
    }
}
enum Prepared {
    Existing(Arc<Task>),
    New(Admission),
}
fn request_bytes(request: &Request) -> Result<Vec<u8>> {
    struct Bounded(Vec<u8>);
    impl std::io::Write for Bounded {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            if self
                .0
                .len()
                .checked_add(b.len())
                .is_none_or(|n| n > REQUEST_LIMIT)
            {
                return Err(std::io::Error::other(
                    "original export request exceeds bound",
                ));
            }
            self.0.extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    if request.id().is_nil() || request.project().is_nil() {
        return Err(UNAVAILABLE.into());
    }
    let mut out = Bounded(Vec::new());
    serde_json::to_writer(&mut out, request).map_err(|_| UNAVAILABLE)?;
    Ok(out.0)
}
fn prepare(
    activity: &Arc<NativeActivity>,
    broker: ChatExportBroker,
    request: Request,
    runtime: impl FnOnce() -> Result<Arc<Mutex<DesktopRuntime>>>,
) -> Result<Prepared> {
    let bytes = request_bytes(&request)?;
    let (mut ticket, stop) = {
        let mut inner = activity.lock()?;
        if let Some(entry) = inner.entries.get(&(Family::ChatExport, request.id())) {
            let task = inner
                .export_tasks
                .get(&entry.original)
                .cloned()
                .ok_or(UNAVAILABLE)?;
            if task.request != bytes {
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
            || inner.entries.len() >= LIMIT
            || inner
                .entries
                .keys()
                .filter(|(f, _)| *f == Family::ChatExport)
                .count()
                >= ORIGINALS
        {
            return Err(UNAVAILABLE.into());
        }
        let generation = next(&mut inner)?;
        inner.entries.insert(
            (Family::ChatExport, request.id()),
            Entry {
                family: Family::ChatExport,
                original: request.id(),
                generation,
                state: State::Held,
                attempted: false,
            },
        );
        let stop = Arc::new(AtomicBool::new(false));
        inner.export_controls.insert(
            request.id(),
            Control {
                project: request.project(),
                stop: Arc::clone(&stop),
            },
        );
        (
            Ticket {
                owner: Arc::clone(activity),
                family: Family::ChatExport,
                original: request.id(),
                generation,
                returned: false,
            },
            stop,
        )
    };
    let runtime = runtime()?;
    let resources = ticket.bind_runtime(
        &runtime,
        Scope::ChatExport {
            project: request.project(),
            original: request.id(),
        },
    )?;
    ticket.begin()?;
    if stop.load(Ordering::Acquire) {
        return Err("The original export was stopped before preparation.".into());
    }
    let original_owner = Original::new(&resources, broker, request.clone())?;
    let task = Arc::new(Task {
        owner: Arc::downgrade(activity),
        runtime: Arc::downgrade(&runtime),
        original: ticket.original,
        generation: ticket.generation,
        project: request.project(),
        request: bytes,
        resources,
        original_owner: Arc::clone(&original_owner),
        stop,
        state: Mutex::new(StateData {
            handle: None,
            attached: false,
            released: false,
            ended: false,
            joining: false,
            joined: None,
            reply: None,
            waiter: None,
        }),
    });
    {
        let mut inner = activity.lock()?;
        if inner.capture.is_some()
            || !ticket.exact(&mut inner)?.attempted
            || inner.export_tasks.contains_key(&ticket.original)
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        inner
            .export_tasks
            .insert(ticket.original, Arc::clone(&task));
    }
    ticket.returned = true;
    Ok(Prepared::New(Admission {
        run: Run {
            task: Arc::downgrade(&task),
            original: original_owner,
            finished: false,
        },
        task,
    }))
}
impl Admission {
    fn spawn(self, app: Option<tauri::AppHandle>) -> Result<Reply> {
        self.spawn_with(app, |work| {
            std::thread::Builder::new()
                .name("codeswitch-chat-export".into())
                .spawn(work)
        })
    }
    fn spawn_with(
        self,
        app: Option<tauri::AppHandle>,
        spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<JoinHandle<()>>,
    ) -> Result<Reply> {
        let Self { task, run } = self;
        task.validate_current()?;
        let (release, wait) = mpsc::sync_channel(1);
        let handle = spawn(Box::new(move || {
            if wait.recv().is_err() {
                return;
            }
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run.original.execute(&run.task, app)
            }))
            .unwrap_or_else(|_| {
                Err("The original export was interrupted; its resources remain retained.".into())
            });
            run.complete(result);
        }))
        .map_err(|_| UNAVAILABLE)?;
        {
            let mut state = task.state.lock().unwrap_or_else(|p| p.into_inner());
            state.handle = Some(handle);
            state.attached = true;
            let owner = task.owner.upgrade().ok_or(UNAVAILABLE)?;
            let mut inner = owner.lock()?;
            task.exact(&inner)?;
            next(&mut inner)?;
            if inner.capture.is_some()
                || task.state.is_poisoned()
                || task.stop.load(Ordering::Acquire)
            {
                return Err(UNAVAILABLE.into());
            }
            state.released = true;
            release.send(()).map_err(|_| UNAVAILABLE)?;
        }
        Ok(Reply { task })
    }
}
impl Run {
    fn complete(mut self, result: Result<()>) {
        if let Some(task) = self.task.upgrade() {
            self.finished = task.end(State::ReturnedRecoveryRequired, result).is_ok();
        }
    }
}
impl Drop for Run {
    fn drop(&mut self) {
        if !self.finished {
            if let Some(task) = self.task.upgrade() {
                let _ = task.end(State::LostRecoveryRequired, Err(UNAVAILABLE.into()));
            }
        }
    }
}
impl Task {
    fn exact(&self, inner: &Inner) -> Result<()> {
        if !inner
            .export_controls
            .get(&self.original)
            .is_some_and(|control| {
                control.project == self.project && Arc::ptr_eq(&control.stop, &self.stop)
            })
            || !inner
                .entries
                .get(&(Family::ChatExport, self.original))
                .is_some_and(|e| e.generation == self.generation && e.attempted)
            || !inner
                .resources
                .get(&(Family::ChatExport, self.original))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
            || !inner
                .export_tasks
                .get(&self.original)
                .is_some_and(|t| std::ptr::eq(t.as_ref(), self))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn validate_current(&self) -> Result<()> {
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let runtime = runtime.lock().map_err(|_| UNAVAILABLE)?;
        if !Arc::ptr_eq(self.resources.service(), &runtime.service)
            || !Arc::ptr_eq(self.resources.session(), &runtime.execution_session)
            || !Arc::ptr_eq(self.resources.blobs(), &runtime.blobs)
        {
            return Err(UNAVAILABLE.into());
        }
        super::runtime_inspection::same_leases(
            self.resources.application_lock(),
            &runtime._application_lock,
        )?;
        Ok(())
    }
    pub(crate) fn before_effect(&self) -> Result<()> {
        if self.stop.load(Ordering::Acquire) {
            return Err("The original export was stopped; output remains retained.".into());
        }
        self.validate_current()?;
        let state = self.state.lock().map_err(|_| UNAVAILABLE)?;
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        self.exact(&inner)?;
        if !state.attached
            || !state.released
            || state.ended
            || inner
                .entries
                .get(&(Family::ChatExport, self.original))
                .ok_or(UNAVAILABLE)?
                .state
                != State::Held
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        Ok(())
    }
    pub(crate) fn publish(&self, result: ReplyResult) -> Result<()> {
        let wake = {
            let mut state = self.state.lock().map_err(|_| UNAVAILABLE)?;
            let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
            let mut inner = owner.lock()?;
            self.exact(&inner)?;
            if state.reply.is_some() || state.ended {
                return Err(UNAVAILABLE.into());
            }
            next(&mut inner)?;
            state.reply = Some(result);
            state.waiter.take()
        };
        if let Some(w) = wake {
            w.wake();
        }
        Ok(())
    }
    fn end(&self, kind: State, result: Result<()>) -> Result<()> {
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
            if state.reply.is_none() {
                state.reply = Some(Err(result.err().unwrap_or_else(|| UNAVAILABLE.into())));
            }
            inner
                .entries
                .get_mut(&(Family::ChatExport, self.original))
                .ok_or(UNAVAILABLE)?
                .state = kind;
            state.waiter.take()
        };
        if let Some(w) = wake {
            w.wake();
        }
        Ok(())
    }
    fn inspect_original(&self) -> ReplyResult {
        self.validate_current()?;
        self.original_owner.inspect()?.ok_or_else(|| {
            "The original export outcome is unknown. No worker or chooser was replayed.".into()
        })
    }
    fn observe(&self, join: bool) -> Result<TaskView> {
        // Never hold the ledger while waiting on slot/task or joining a thread.
        let mut state = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        self.exact(&inner)?;
        if state.joining || (state.attached && state.handle.is_none() && state.joined.is_none()) {
            return Err(UNAVAILABLE.into());
        }
        if join && state.handle.as_ref().is_some_and(|h| h.is_finished()) {
            let handle = state.handle.take().ok_or(UNAVAILABLE)?;
            next(&mut inner)?;
            state.joining = true;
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
        let view = TaskView {
            original: self.original,
            state: inner
                .entries
                .get(&(Family::ChatExport, self.original))
                .ok_or(UNAVAILABLE)?
                .state,
            thread_attached: state.attached,
            start_released: state.released,
            callback_returned: state.ended,
            joined: state.joined,
            stop_requested: self.stop.load(Ordering::Acquire),
            slot: self.original_owner.view()?,
        };
        Ok(view)
    }
}
impl Future for Reply {
    type Output = ReplyResult;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut state = match self.task.state.lock() {
            Ok(s) => s,
            Err(_) => return Poll::Ready(Err(UNAVAILABLE.into())),
        };
        if let Some(reply) = &state.reply {
            return Poll::Ready(reply.clone());
        }
        let previous = state.waiter.replace(cx.waker().clone());
        drop(state);
        drop(previous);
        Poll::Pending
    }
}
impl Drop for Reply {
    fn drop(&mut self) {
        let wake = self
            .task
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .waiter
            .take();
        drop(wake);
    }
}
#[allow(dead_code)] // Incomplete all-writer census, never an activation issuer.
impl Collection {
    pub(crate) fn observe_chat_exports(&self) -> Result<ExportObservation> {
        let tasks = {
            let inner = self.owner.lock()?;
            let entries = inner
                .entries
                .values()
                .filter(|e| e.family == Family::ChatExport)
                .collect::<Vec<_>>();
            if inner.capture != Some(self.id)
                || entries.len() != inner.export_tasks.len()
                || entries.len() != inner.export_controls.len()
                || entries
                    .iter()
                    .any(|e| !inner.export_tasks.contains_key(&e.original))
            {
                return Err(UNAVAILABLE.into());
            }
            inner.export_tasks.values().cloned().collect::<Vec<_>>()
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
        Ok(ExportObservation { activity, members })
    }
    pub(crate) fn revalidate_chat_exports(&self, observed: &ExportObservation) -> Result<()> {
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
#[path = "native_activity_chat_export_tests.rs"]
mod tests;
