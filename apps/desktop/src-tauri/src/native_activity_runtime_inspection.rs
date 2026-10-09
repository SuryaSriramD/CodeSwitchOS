//! Actual runtime-inspection thread custody. A returned report is historical;
//! neither return nor thread join proves provider descendants or writers settled.
use super::{
    resources::{Resources, Scope},
    *,
};
use crate::{
    application_lock::ApplicationLockLease, runtime_inspection::RuntimeInspectionBroker,
    DesktopRuntime,
};
use codeswitch_orchestrator::runtime_evidence::{
    InspectCodexRuntimeRequest, RuntimeInspectionRecord,
};
use std::{
    future::Future,
    pin::Pin,
    sync::{mpsc, Weak},
    task::{Context, Poll, Waker},
    thread::JoinHandle,
};

const RETAINED_LIMIT: usize = 16;
type InspectionResult = Result<RuntimeInspectionRecord>;
struct TaskState {
    handle: Option<JoinHandle<()>>,
    attached: bool,
    released: bool,
    joined: Option<bool>,
    joining: bool,
    result: Option<InspectionResult>,
    waiter: Option<Waker>,
}
/// The ledger retains this actual original independently of an IPC future. Its
/// runtime/ledger backlinks are weak; resources and broker have no task backlink.
pub(super) struct Task {
    owner: Weak<NativeActivity>,
    runtime: Weak<Mutex<DesktopRuntime>>,
    original: Uuid,
    generation: u64,
    resources: Arc<Resources>,
    broker: Arc<RuntimeInspectionBroker>,
    state: Mutex<TaskState>,
}
struct Admission {
    task: Arc<Task>,
    run: Run,
}
struct Run {
    task: Weak<Task>,
    resources: Arc<Resources>,
    broker: Arc<RuntimeInspectionBroker>,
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
    pub command: Uuid,
    pub thread_attached: bool,
    pub start_released: bool,
    pub callback_returned: bool,
    pub original_thread_joined: Option<bool>,
    pub state: State,
}
struct Member {
    task: Arc<Task>,
    view: TaskView,
}
pub(crate) struct InspectionObservation {
    activity: Observation,
    members: Vec<Member>,
}

/// Fixed native caller only. Admission precedes extraction of the runtime's
/// owners. Existing/lost commands never get a replacement task or probe.
pub(crate) async fn inspect(
    activity: &Arc<NativeActivity>,
    broker: &Arc<RuntimeInspectionBroker>,
    request: &InspectCodexRuntimeRequest,
    runtime: impl FnOnce() -> Result<Arc<Mutex<DesktopRuntime>>>,
) -> InspectionResult {
    match prepare(activity, broker, request, runtime)? {
        Prepared::Existing(task) => task.recover(),
        Prepared::New(admission) => {
            let task = Arc::clone(&admission.task);
            // Saved intent/report means historical recovery only, even on a new
            // app instance. No current-map absence is interpreted as freshness.
            if task.saved()?.is_some() {
                let result = task.recover_saved();
                admission.run.complete(result.clone());
                return result;
            }
            let reply = admission.spawn(|run| {
                run.broker.inspect_guarded(
                    run.resources.service(),
                    run.resources.session(),
                    &run.request()?,
                    || run.validate_current(),
                )
            })?;
            let result = reply.await;
            task.validate_current()?;
            result
        }
    }
}
fn prepare(
    activity: &Arc<NativeActivity>,
    broker: &Arc<RuntimeInspectionBroker>,
    request: &InspectCodexRuntimeRequest,
    runtime: impl FnOnce() -> Result<Arc<Mutex<DesktopRuntime>>>,
) -> Result<Prepared> {
    if request.command_id.is_nil() {
        return Err(UNAVAILABLE.into());
    }
    let existing = activity
        .lock()?
        .runtime_inspections
        .get(&request.command_id)
        .cloned();
    if let Some(task) = existing {
        let runtime = runtime()?;
        if !task.runtime.ptr_eq(&Arc::downgrade(&runtime)) || !Arc::ptr_eq(broker, &task.broker) {
            return Err(UNAVAILABLE.into());
        }
        task.validate_current()?;
        return Ok(Prepared::Existing(task));
    }
    // A reserved-but-lost entry causes admit to refuse; it is never absence.
    let mut ticket = activity.admit(Family::RuntimeInspection, request.command_id)?;
    let runtime = runtime()?;
    let resources = ticket.bind_runtime(
        &runtime,
        Scope::RuntimeInspection {
            command: request.command_id,
        },
    )?;
    ticket.begin()?;
    ticket
        .inspection_task(&resources, &runtime, broker, request)
        .map(Prepared::New)
}
impl Ticket {
    fn inspection_task(
        mut self,
        resources: &Arc<Resources>,
        runtime: &Arc<Mutex<DesktopRuntime>>,
        broker: &Arc<RuntimeInspectionBroker>,
        request: &InspectCodexRuntimeRequest,
    ) -> Result<Admission> {
        if self.family != Family::RuntimeInspection
            || self.original != request.command_id
            || !resources.inspection_request_matches(request.command_id)
        {
            return Err(UNAVAILABLE.into());
        }
        let task = Arc::new(Task {
            owner: Arc::downgrade(&self.owner),
            runtime: Arc::downgrade(runtime),
            original: self.original,
            generation: self.generation,
            resources: Arc::clone(resources),
            broker: Arc::clone(broker),
            state: Mutex::new(TaskState {
                handle: None,
                attached: false,
                released: false,
                joined: None,
                joining: false,
                result: None,
                waiter: None,
            }),
        });
        {
            let mut inner = self.owner.lock()?;
            if inner.capture.is_some()
                || !self.exact(&mut inner)?.attempted
                || inner.runtime_inspections.len() >= RETAINED_LIMIT
                || inner.runtime_inspections.contains_key(&self.original)
                || !inner
                    .resources
                    .get(&(self.family, self.original))
                    .is_some_and(|r| Arc::ptr_eq(r, resources))
            {
                return Err(UNAVAILABLE.into());
            }
            next(&mut inner)?;
            inner
                .runtime_inspections
                .insert(self.original, Arc::clone(&task));
        }
        self.returned = true;
        Ok(Admission {
            run: Run {
                task: Arc::downgrade(&task),
                resources: Arc::clone(resources),
                broker: Arc::clone(broker),
                finished: false,
            },
            task,
        })
    }
}
impl Admission {
    fn spawn(self, work: impl FnOnce(&Run) -> InspectionResult + Send + 'static) -> Result<Reply> {
        self.spawn_with(work, |work| {
            std::thread::Builder::new()
                .name("codeswitch-runtime-inspection".into())
                .spawn(work)
        })
    }
    fn spawn_with(
        self,
        work: impl FnOnce(&Run) -> InspectionResult + Send + 'static,
        spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<JoinHandle<()>>,
    ) -> Result<Reply> {
        let Admission { task, run } = self;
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
            let result = match wait.recv() {
                Ok(()) => std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run.validate_started()?;
                    work(&run)
                }))
                .unwrap_or_else(|_| {
                    Err("The original inspection was interrupted. Check this exact request.".into())
                }),
                Err(_) => Err(UNAVAILABLE.into()),
            };
            run.complete(result);
        }))
        .map_err(|_| UNAVAILABLE)?;
        {
            let mut state = match task.state.lock() {
                Ok(state) => state,
                Err(poisoned) => {
                    let mut state = poisoned.into_inner();
                    // No public path can replace a handle: this consumed
                    // admission is the only scheduling entry point.
                    state.handle = Some(handle);
                    state.attached = true;
                    return Err(UNAVAILABLE.into());
                }
            };
            state.handle = Some(handle); // Before every post-spawn refusal.
            state.attached = true;
            let owner = task.owner.upgrade().ok_or(UNAVAILABLE)?;
            let mut inner = owner.lock()?;
            task.exact(&inner)?;
            next(&mut inner)?;
            if inner.capture.is_some() {
                return Err(UNAVAILABLE.into());
            }
            state.released = true;
            release.send(()).map_err(|_| UNAVAILABLE)?;
        }
        Ok(Reply { task })
    }
}
impl Run {
    fn request(&self) -> Result<InspectCodexRuntimeRequest> {
        Ok(InspectCodexRuntimeRequest {
            command_id: self.task.upgrade().ok_or(UNAVAILABLE)?.original,
        })
    }
    fn validate_current(&self) -> Result<()> {
        let task = self.task.upgrade().ok_or(UNAVAILABLE)?;
        if !Arc::ptr_eq(&self.resources, &task.resources)
            || !Arc::ptr_eq(&self.broker, &task.broker)
        {
            return Err(UNAVAILABLE.into());
        }
        task.validate_current()
    }
    fn validate_started(&self) -> Result<()> {
        let task = self.task.upgrade().ok_or(UNAVAILABLE)?;
        {
            let state = task.state.lock().map_err(|_| UNAVAILABLE)?;
            let owner = task.owner.upgrade().ok_or(UNAVAILABLE)?;
            let inner = owner.lock()?;
            task.exact(&inner)?;
            if !state.attached || !state.released || state.result.is_some() {
                return Err(UNAVAILABLE.into());
            }
        }
        self.validate_current()
    }
    fn complete(mut self, result: InspectionResult) {
        if let Some(task) = self.task.upgrade() {
            self.finished = task.finish(result, State::ReturnedRecoveryRequired).is_ok();
        }
    }
}
impl Drop for Run {
    fn drop(&mut self) {
        if !self.finished {
            if let Some(task) = self.task.upgrade() {
                let _ = task.finish(Err(UNAVAILABLE.into()), State::LostRecoveryRequired);
            }
        }
    }
}
impl Task {
    fn exact(&self, inner: &Inner) -> Result<()> {
        if !inner
            .entries
            .get(&(Family::RuntimeInspection, self.original))
            .is_some_and(|e| e.generation == self.generation && e.attempted)
            || !inner
                .resources
                .get(&(Family::RuntimeInspection, self.original))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
            || !inner
                .runtime_inspections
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
            {
                return Err(UNAVAILABLE.into());
            }
            same_leases(
                self.resources.application_lock(),
                &runtime._application_lock,
            )?;
        }
        // Existing authenticated read performs both current-Core checks. It
        // grants no inspection start and does not require an existing record.
        self.saved()?;
        Ok(())
    }
    fn saved(&self) -> Result<Option<RuntimeInspectionRecord>> {
        self.resources
            .service()
            .runtime_evidence()
            .get(
                self.resources.session(),
                &InspectCodexRuntimeRequest {
                    command_id: self.original,
                },
            )
            .map_err(|_| UNAVAILABLE.into())
    }
    fn finish(&self, result: InspectionResult, state_kind: State) -> Result<()> {
        let wake = {
            let mut state = self.state.lock().map_err(|_| UNAVAILABLE)?;
            let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
            let mut inner = owner.lock()?;
            self.exact(&inner)?;
            let entry = inner
                .entries
                .get(&(Family::RuntimeInspection, self.original))
                .ok_or(UNAVAILABLE)?;
            if state.result.is_some() || entry.state != State::Held {
                return Err(UNAVAILABLE.into());
            }
            next(&mut inner)?;
            state.result = Some(result);
            inner
                .entries
                .get_mut(&(Family::RuntimeInspection, self.original))
                .ok_or(UNAVAILABLE)?
                .state = state_kind;
            state.waiter.take()
        };
        if let Some(wake) = wake {
            wake.wake();
        }
        Ok(())
    }
    fn recover_saved(&self) -> InspectionResult {
        self.broker.recover_original(
            self.resources.service(),
            self.resources.session(),
            &InspectCodexRuntimeRequest {
                command_id: self.original,
            },
            || self.validate_current(),
        )
    }
    fn recover(&self) -> InspectionResult {
        self.validate_current()?;
        let mut state = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        {
            let inner = owner.lock()?;
            self.exact(&inner)?;
        }
        if state.result.is_none() {
            return Err(
                "The original runtime inspection is still in progress. Check this same request."
                    .into(),
            );
        }
        // Original-only receipt/result persistence is allowed after collection,
        // but invalidates its generation and any verified snapshot. It cannot
        // invoke prepare/probe or construct a replacement thread.
        {
            let mut inner = owner.lock()?;
            next(&mut inner)?;
        }
        let result = self.recover_saved();
        {
            let mut inner = owner.lock()?;
            next(&mut inner)?;
        }
        state.result = Some(result.clone());
        result
    }
    fn observe(&self, join: bool) -> Result<TaskView> {
        let mut state = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        self.exact(&inner)?;
        if state.joining {
            return Err(UNAVAILABLE.into());
        }
        if join && state.handle.as_ref().is_some_and(|h| h.is_finished()) {
            // A finished callback can still be running TLS teardown. Custody
            // moves into this original join, with both mutexes released. An
            // in-flight/lost join remains unavailable, never a completion proof.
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
            command: self.original,
            thread_attached: state.attached,
            start_released: state.released,
            callback_returned: state.result.is_some(),
            original_thread_joined: state.joined,
            state: inner
                .entries
                .get(&(Family::RuntimeInspection, self.original))
                .ok_or(UNAVAILABLE)?
                .state,
        })
    }
}
impl Future for Reply {
    type Output = InspectionResult;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut state = match self.task.state.lock() {
            Ok(s) => s,
            Err(_) => return Poll::Ready(Err(UNAVAILABLE.into())),
        };
        if let Some(result) = &state.result {
            return Poll::Ready(result.clone());
        }
        state.waiter = Some(cx.waker().clone()); // Sole original waiter; duplicates never subscribe.
        Poll::Pending
    }
}
impl Drop for Reply {
    fn drop(&mut self) {
        // Break a possible executor-waker cycle when the IPC future disappears.
        // The ledger, resources, original handle and eventual result remain.
        self.task
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .waiter = None;
    }
}
pub(super) fn same_leases(
    original: &ApplicationLockLease,
    current: &ApplicationLockLease,
) -> Result<()> {
    match (original, current) {
        (
            ApplicationLockLease::Retained {
                base: left,
                selected: ls,
            },
            ApplicationLockLease::Retained {
                base: right,
                selected: rs,
            },
        ) => {
            // Both opaque acquisitions remain held. Equal canonical roots plus
            // successful original identity/lock checks cannot be manufactured
            // by an independently acquired lease while this owner is retained.
            left.verify_root(right.root_path())
                .map_err(|_| UNAVAILABLE)?;
            right
                .verify_root(left.root_path())
                .map_err(|_| UNAVAILABLE)?;
            match (ls, rs) {
                (None, None) => Ok(()),
                (Some(left), Some(right)) => {
                    left.verify_root(right.root_path())
                        .map_err(|_| UNAVAILABLE)?;
                    right
                        .verify_root(left.root_path())
                        .map_err(|_| UNAVAILABLE)?;
                    Ok(())
                }
                _ => Err(UNAVAILABLE.into()),
            }
        }
        #[cfg(test)]
        _ => Err(UNAVAILABLE.into()),
    }
}
#[allow(dead_code)] // No complete all-writer collector/activation issuer exists.
impl Collection {
    pub(crate) fn observe_runtime_inspections(&self) -> Result<InspectionObservation> {
        let tasks = {
            let inner = self.owner.lock()?;
            if inner.capture != Some(self.id) {
                return Err(UNAVAILABLE.into());
            }
            let entries = inner
                .entries
                .values()
                .filter(|e| e.family == Family::RuntimeInspection)
                .collect::<Vec<_>>();
            if entries.len() != inner.runtime_inspections.len()
                || entries
                    .iter()
                    .any(|e| !inner.runtime_inspections.contains_key(&e.original))
            {
                return Err(UNAVAILABLE.into());
            }
            inner
                .runtime_inspections
                .values()
                .cloned()
                .collect::<Vec<_>>()
        };
        for task in &tasks {
            task.observe(true)?;
        }
        let activity = self.observe()?;
        let mut members = Vec::with_capacity(tasks.len());
        for task in tasks {
            let view = task.observe(false)?;
            members.push(Member { task, view });
        }
        self.revalidate(&activity)?;
        Ok(InspectionObservation { activity, members })
    }
    pub(crate) fn revalidate_runtime_inspections(
        &self,
        observed: &InspectionObservation,
    ) -> Result<()> {
        self.revalidate(&observed.activity)?;
        for member in &observed.members {
            if member.task.observe(false)? != member.view {
                return Err(UNAVAILABLE.into());
            }
        }
        self.revalidate(&observed.activity)
    }
}
#[cfg(test)]
#[path = "native_activity_runtime_inspection_tests.rs"]
mod tests;
