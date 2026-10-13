//! One original mutation thread owns preparation, native Work, and completion.
//! Joining its stack proves only thread return, never Git descendant settlement.
use super::{resources::Resources, *};
use crate::source_control::owners;
use codeswitch_orchestrator::source_control::{
    ScmOperation, ScmOperationLookup, ScmOperationRequest, SourceControlCompletion,
    SourceControlWork,
};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicU8, Ordering},
        mpsc, Weak,
    },
    task::{Context, Poll, Waker},
    thread::JoinHandle,
};

#[path = "native_activity_scm_inspection.rs"]
pub(crate) mod inspection;

const RETAINED: usize = 64;
const RECOVERY: &str =
    "The original Git task is unresolved. Inspect this exact request; do not submit it again.";
struct Native {
    preparation_attempted: bool,
    work: Option<SourceControlWork>,
    completion: Option<Arc<SourceControlCompletion>>,
    token: owners::LiveOwner,
    persistence: Option<Result<ScmOperation>>,
}
struct StateSlot {
    handle: Option<JoinHandle<()>>,
    attached: bool,
    released: bool,
    returned: bool,
    joining: bool,
    joined: Option<bool>,
    reply: Option<Result<ScmOperation>>,
    waiter: Option<Waker>,
}
pub(crate) struct Task {
    owner: Weak<NativeActivity>,
    original: Uuid,
    generation: u64,
    resources: Arc<Resources>,
    request: ScmOperationRequest,
    native: Mutex<Native>,
    inspections: Mutex<Vec<Arc<inspection::Read>>>,
    state: Mutex<StateSlot>,
    // Actual OS join survives metadata contention and panic-payload cleanup.
    native_join: AtomicU8,
    #[cfg(test)]
    after_prepare: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}
struct Reply(Arc<Task>);
struct Running {
    task: Weak<Task>,
    returned: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TaskView {
    pub request: Uuid,
    pub thread_attached: bool,
    pub start_released: bool,
    pub returned: bool,
    pub joined: Option<bool>,
    pub state: State,
    pub inspections: Vec<inspection::ReadView>,
}
struct Member {
    task: Arc<Task>,
    view: TaskView,
}
pub(crate) struct ScmObservation {
    activity: Observation,
    members: Vec<Member>,
}

pub(crate) async fn start(
    original: workbench::Original,
    request: ScmOperationRequest,
) -> Result<ScmOperation> {
    let registry = owners::registry();
    let token = match owners::admit(&registry, request.request_id) {
        owners::Admission::New(token) => token,
        owners::Admission::Existing => return Err(RECOVERY.into()),
        owners::Admission::Full => {
            return Err("Original Git custody capacity is full; recovery is required".into())
        }
    };
    let task = original.retain_scm_task(&request, token)?;
    task.native
        .lock()
        .map_err(|_| UNAVAILABLE)?
        .token
        .attach_activity(original)?;
    task.spawn()?.await
}
pub(crate) fn original(owner: &Arc<NativeActivity>, id: Uuid) -> Result<Option<Arc<Task>>> {
    Ok(owner.lock()?.scm_tasks.get(&id).cloned())
}
impl Task {
    pub(super) fn retain(
        ticket: &Ticket,
        resources: &Arc<Resources>,
        request: &ScmOperationRequest,
        token: owners::LiveOwner,
    ) -> Result<Arc<Self>> {
        if ticket.family != Family::Scm || ticket.original != request.request_id {
            return Err(UNAVAILABLE.into());
        }
        let task = Arc::new(Self {
            owner: Arc::downgrade(&ticket.owner),
            original: ticket.original,
            generation: ticket.generation,
            resources: Arc::clone(resources),
            request: request.clone(),
            #[cfg(test)]
            after_prepare: Mutex::new(None),
            inspections: Mutex::new(Vec::new()),
            native: Mutex::new(Native {
                preparation_attempted: false,
                token,
                work: None,
                completion: None,
                persistence: None,
            }),
            native_join: AtomicU8::new(0),
            state: Mutex::new(StateSlot {
                handle: None,
                attached: false,
                released: false,
                returned: false,
                joining: false,
                joined: None,
                reply: None,
                waiter: None,
            }),
        });
        let mut inner = ticket.owner.lock()?;
        if inner.capture.is_some()
            || !ticket.exact(&mut inner)?.attempted
            || inner.scm_tasks.len() >= RETAINED
            || inner.scm_tasks.contains_key(&ticket.original)
            || !inner
                .resources
                .get(&(Family::Scm, ticket.original))
                .is_some_and(|r| Arc::ptr_eq(r, resources))
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        inner.scm_tasks.insert(ticket.original, Arc::clone(&task));
        Ok(task)
    }
    fn exact(&self, inner: &Inner) -> Result<()> {
        if !inner
            .entries
            .get(&(Family::Scm, self.original))
            .is_some_and(|e| e.generation == self.generation && e.attempted)
            || !inner
                .resources
                .get(&(Family::Scm, self.original))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
            || !inner
                .scm_tasks
                .get(&self.original)
                .is_some_and(|t| std::ptr::eq(t.as_ref(), self))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    pub(super) fn validate_returned_original(
        &self,
        original: &workbench::Original,
        inner: &Inner,
    ) -> Result<()> {
        self.exact(inner)?;
        if original.id() != self.original
            || !Arc::ptr_eq(original.resources(), &self.resources)
            || !original.matches_request(
                Family::Scm,
                self.request.scope.expected_project_id,
                &self.request,
            )?
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn spawn(self: &Arc<Self>) -> Result<Reply> {
        self.spawn_with(|run| {
            std::thread::Builder::new()
                .name("codeswitch-source-control".into())
                .spawn(run)
        })
    }
    fn spawn_with(
        self: &Arc<Self>,
        spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<JoinHandle<()>>,
    ) -> Result<Reply> {
        // Acquire both original slots before starting a thread or creating Work.
        let mut state = self.state.lock().map_err(|_| UNAVAILABLE)?;
        if state.attached || state.released || state.returned {
            return Err(RECOVERY.into());
        }
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        self.exact(&inner)?;
        if inner.capture.is_some() {
            return Err(UNAVAILABLE.into());
        }
        // Failed OS scheduling is spent too; no same-ID second scheduler attempt.
        state.attached = true;
        next(&mut inner)?;
        let (release, wait) = mpsc::sync_channel(1);
        let weak = Arc::downgrade(self);
        let handle = spawn(Box::new(move || {
            let mut running = Running {
                task: weak,
                returned: false,
            };
            let result = match wait.recv() {
                Ok(()) => std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    running.task.upgrade().ok_or(UNAVAILABLE)?.run()
                }))
                .unwrap_or_else(|_| Err(RECOVERY.into())),
                Err(_) => Err(RECOVERY.into()),
            };
            if let Some(task) = running.task.upgrade() {
                running.returned = task.finish(result, State::ReturnedRecoveryRequired).is_ok();
            }
        }))
        .map_err(|_| RECOVERY)?;
        state.handle = Some(handle); // Before every fallible post-spawn operation.
        state.released = true;
        release.send(()).map_err(|_| RECOVERY)?; // Still under the collection gate.
        drop(inner);
        drop(state);
        Ok(Reply(Arc::clone(self)))
    }
    fn run(&self) -> Result<()> {
        {
            let state = self.state.lock().map_err(|_| UNAVAILABLE)?;
            let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
            let inner = owner.lock()?;
            self.exact(&inner)?;
            if !state.attached || !state.released || state.handle.is_none() || state.returned {
                return Err(RECOVERY.into());
            }
        }
        let mut native = self.native.lock().map_err(|_| UNAVAILABLE)?;
        if native.preparation_attempted {
            return Err(RECOVERY.into());
        }
        native.preparation_attempted = true;
        // Slot lock precedes native prepare. No fallible handoff lies between
        // returned Work and its installation in this ledger-owned allocation.
        let prepared = self
            .resources
            .service()
            .prepare_source_control_operation(self.resources.session(), &self.request)
            .map_err(|e| e.to_string())?;
        native.work = prepared.work;
        self.publish_reply(Ok(prepared.operation))?;
        #[cfg(test)]
        if let Some(hook) = self.after_prepare.lock().map_err(|_| UNAVAILABLE)?.take() {
            hook();
        }
        if let Some(work) = native.work.as_mut() {
            let completion = self
                .resources
                .service()
                .observe_source_control_completion_retained(self.resources.session(), work)
                .map_err(|e| e.to_string())?;
            native.completion = Some(Arc::new(completion)); // Before Store persistence/reply.
            let result = native.token.complete_shared(
                Arc::clone(native.completion.as_ref().ok_or(UNAVAILABLE)?),
                |completion| {
                    self.resources
                        .service()
                        .persist_source_control_completion(self.resources.session(), completion)
                        .map_err(|e| e.to_string())
                },
            );
            native.persistence = Some(result.clone());
            result?;
        }
        Ok(())
    }
    fn publish_reply(&self, result: Result<ScmOperation>) -> Result<()> {
        let wake = {
            let mut state = self.state.lock().map_err(|_| UNAVAILABLE)?;
            let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
            let mut inner = owner.lock()?;
            self.exact(&inner)?;
            if state.reply.is_some() {
                return Err(RECOVERY.into());
            }
            next(&mut inner)?;
            state.reply = Some(result);
            state.waiter.take()
        };
        if let Some(wake) = wake {
            wake.wake();
        }
        Ok(())
    }
    fn finish(&self, result: Result<()>, phase: State) -> Result<()> {
        let wake = {
            let mut state = self.state.lock().map_err(|_| UNAVAILABLE)?;
            let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
            let mut inner = owner.lock()?;
            self.exact(&inner)?;
            if state.returned {
                return Err(RECOVERY.into());
            }
            next(&mut inner)?;
            state.returned = true;
            if state.reply.is_none() {
                state.reply = Some(Err(result.err().unwrap_or_else(|| RECOVERY.into())));
            }
            inner
                .entries
                .get_mut(&(Family::Scm, self.original))
                .ok_or(UNAVAILABLE)?
                .state = phase;
            state.waiter.take()
        };
        if let Some(wake) = wake {
            wake.wake();
        }
        Ok(())
    }
    /// Exact historical inspection/retry of the retained completion only. A busy
    /// live stack is never interpreted as missing custody or permission to retry.
    pub(crate) fn inspect(&self, request: &ScmOperationLookup) -> Result<Option<ScmOperation>> {
        if request.request_id != self.original
            || request.scope.expected_project_id != self.request.scope.expected_project_id
            || request.scope.repository_id != self.request.scope.repository_id
        {
            return Err(UNAVAILABLE.into());
        }
        let mut native = self.native.try_lock().map_err(|_| RECOVERY)?;
        // A lost scheduler/prepare/observation is retained recovery, never an
        // absent operation that a caller could mistake for fresh submission.
        if !native.preparation_attempted
            || (native.work.is_some() && native.completion.is_none())
            || self
                .state
                .lock()
                .map_err(|_| UNAVAILABLE)?
                .reply
                .as_ref()
                .is_none_or(|reply| reply.is_err())
        {
            return Err(RECOVERY.into());
        }
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        {
            let mut inner = owner.lock()?;
            self.exact(&inner)?;
            next(&mut inner)?;
        }
        if let Some(completion) = native.completion.as_ref() {
            let result = native.token.retry_shared(completion, |completion| {
                self.resources
                    .service()
                    .reconcile_source_control_completion(
                        self.resources.session(),
                        request,
                        completion,
                    )
                    .map_err(|e| e.to_string())
            });
            native.persistence = Some(result.clone());
            result?;
        }
        let result = self
            .resources
            .service()
            .source_control_operation(self.resources.session(), request)
            .map_err(|e| e.to_string());
        {
            let mut inner = owner.lock()?;
            self.exact(&inner)?;
            next(&mut inner)?;
        }
        result
    }
    fn finish_native_join(&self, state: &mut StateSlot, inner: &mut Inner) -> Result<()> {
        let joined = match self.native_join.load(Ordering::Acquire) {
            0 if state.joined.is_none() => return Ok(()),
            1 => true,
            2 => false,
            _ => return Err(UNAVAILABLE.into()),
        };
        if !state.attached || state.handle.is_some() {
            return Err(UNAVAILABLE.into());
        }
        if !state.joining && state.joined == Some(joined) {
            return Ok(());
        }
        if !state.joining || state.joined.is_some() {
            return Err(UNAVAILABLE.into());
        }
        self.exact(inner)?;
        next(inner)?;
        state.joining = false;
        state.joined = Some(joined);
        Ok(())
    }
    fn observe(&self, join: bool) -> Result<TaskView> {
        let inspections = inspection::observe(self, join)?;
        let mut state = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        self.exact(&inner)?;
        self.finish_native_join(&mut state, &mut inner)?;
        if state.joining {
            return Err(UNAVAILABLE.into());
        }
        if join && state.handle.as_ref().is_some_and(|h| h.is_finished()) {
            next(&mut inner)?;
            let handle = state.handle.take().ok_or(UNAVAILABLE)?;
            state.joining = true;
            drop(inner);
            drop(state);
            let outcome = handle.join();
            self.native_join
                .compare_exchange(
                    0,
                    if outcome.is_ok() { 1 } else { 2 },
                    Ordering::Release,
                    Ordering::Relaxed,
                )
                .map_err(|_| UNAVAILABLE)?;
            // A panic payload can itself block or panic on destruction. The
            // original OS join is already retained before that arbitrary code.
            drop(outcome);
            #[cfg(test)]
            tests::after_native_join();
            state = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
            inner = owner.lock()?;
            self.exact(&inner)?;
            self.finish_native_join(&mut state, &mut inner)?;
        }
        Ok(TaskView {
            inspections,
            request: self.original,
            thread_attached: state.handle.is_some() || state.joined.is_some(),
            start_released: state.released,
            returned: state.returned,
            joined: state.joined,
            state: inner
                .entries
                .get(&(Family::Scm, self.original))
                .ok_or(UNAVAILABLE)?
                .state,
        })
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        if !self.returned {
            if let Some(task) = self.task.upgrade() {
                let _ = task.finish(Err(RECOVERY.into()), State::LostRecoveryRequired);
            }
        }
    }
}
impl Future for Reply {
    type Output = Result<ScmOperation>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        // Waker clone/drop is arbitrary executor code: keep it outside custody locks.
        let next = cx.waker().clone();
        let (result, prior) = {
            let mut state = match self.0.state.lock() {
                Ok(state) => state,
                Err(_) => return Poll::Ready(Err(RECOVERY.into())),
            };
            if let Some(result) = &state.reply {
                (Poll::Ready(result.clone()), None)
            } else {
                (Poll::Pending, state.waiter.replace(next))
            }
        };
        drop(prior);
        result
    }
}
impl Drop for Reply {
    fn drop(&mut self) {
        let prior = {
            self.0
                .state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .waiter
                .take()
        };
        drop(prior);
    }
}
#[allow(dead_code)] // Partial custody only, never a complete all-writer barrier.
impl Collection {
    pub(crate) fn observe_scm_tasks(&self) -> Result<ScmObservation> {
        let tasks = {
            let inner = self.owner.lock()?;
            if inner.capture != Some(self.id) {
                return Err(UNAVAILABLE.into());
            }
            let entries = inner
                .entries
                .values()
                .filter(|e| e.family == Family::Scm)
                .collect::<Vec<_>>();
            if entries.len() != inner.scm_tasks.len()
                || entries
                    .iter()
                    .any(|e| !inner.scm_tasks.contains_key(&e.original))
            {
                return Err(UNAVAILABLE.into());
            }
            inner.scm_tasks.values().cloned().collect::<Vec<_>>()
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
        Ok(ScmObservation { activity, members })
    }
    pub(crate) fn revalidate_scm_tasks(&self, view: &ScmObservation) -> Result<()> {
        self.revalidate(&view.activity)?;
        for member in &view.members {
            if member.task.observe(false)? != member.view {
                return Err(UNAVAILABLE.into());
            }
        }
        self.revalidate(&view.activity)
    }
}
#[cfg(test)]
#[path = "native_activity_scm_task_tests.rs"]
mod tests;
