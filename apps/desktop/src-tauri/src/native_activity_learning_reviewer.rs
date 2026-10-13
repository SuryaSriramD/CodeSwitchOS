//! Native custody for one genuine restricted reviewer. This is separate from
//! metadata-only queue controls. No IPC start or qualification issuer exists;
//! no protocol result, worker join or history receipt retires these resources.
use super::{resources::Resources, *};
use crate::DesktopRuntime;
use codeswitch_orchestrator::{
    learning_review::{LearningReviewerPreparation, NativeLearningReview, SubmissionPhase},
    qualification::QualifiedReviewerRegistration,
};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Weak,
    },
    task::{Context, Poll, Waker},
    thread::JoinHandle,
    time::{Duration, Instant},
};
const DEADLINE: Duration = Duration::from_secs(120);

#[derive(Clone, Debug)]
pub(crate) struct View {
    pub original: Uuid,
    pub project: Uuid,
    pub job: Uuid,
    pub attempt: Option<Uuid>,
    pub submission: Option<SubmissionPhase>,
    pub stopped: bool,
    pub returned: bool,
    pub worker_joined: bool,
    pub native_terminal_observed: bool,
    pub recovery_required: bool,
}
struct Native {
    preparation: Option<LearningReviewerPreparation>,
    registration: Option<QualifiedReviewerRegistration>,
    process: Option<NativeLearningReview>,
}
struct Slot {
    started: bool,
    original: Option<JoinHandle<()>>,
    observer: Option<tauri::async_runtime::JoinHandle<()>>,
    native_joined: bool,
    joining: bool,
    worker_joined: bool,
    returned: bool,
    normal_return: bool,
    failed: bool,
    attempt: Option<Uuid>,
    submission: Option<SubmissionPhase>,
    terminal: bool,
}
pub(crate) struct Task {
    activity: Weak<NativeActivity>,
    runtime: Weak<Mutex<DesktopRuntime>>,
    resources: Arc<Resources>,
    original: Uuid,
    project: Uuid,
    job: Uuid,
    generation: u64,
    stop: Arc<AtomicBool>,
    deadline: Instant,
    // Retain the actual preparation/registration/process even if the worker
    // returns or panics. UI status and negative Stop never acquire this mutex.
    native: Mutex<Native>,
    slot: Mutex<Slot>,
    #[cfg(test)]
    before_prepare: AtomicBool,
    #[cfg(test)]
    cleanup: Mutex<Option<tests::TlsCleanup>>,
}

/// Native-only admission. The ID is allocated here and the exact live owner is
/// retained before any worker can start. The global unresolved slot is never
/// inferred empty from job history or a protocol/result receipt.
pub(crate) fn prepare(
    activity: &Arc<NativeActivity>,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    project: Uuid,
    job: Uuid,
) -> Result<Arc<Task>> {
    if project.is_nil() || job.is_nil() {
        return Err(UNAVAILABLE.into());
    }
    let current = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
    let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
    if let Some(original) = inner.learning_reviewer_tasks.values().next() {
        if original.project != project
            || original.job != job
            || !original.runtime.ptr_eq(&Arc::downgrade(runtime))
        {
            return Err(UNAVAILABLE.into());
        }
        original.exact(&current, &inner, false)?;
        return Ok(Arc::clone(original));
    }
    let mut controls = activity
        .learning_reviewer_controls
        .try_lock()
        .map_err(|_| UNAVAILABLE)?;
    if inner.capture.is_some()
        || inner.entries.len() >= LIMIT
        || inner
            .entries
            .keys()
            .any(|(family, _)| *family == Family::LearningReviewer)
        || inner
            .resources
            .keys()
            .any(|(family, _)| *family == Family::LearningReviewer)
        || !controls.is_empty()
    {
        return Err(UNAVAILABLE.into());
    }
    let original = Uuid::new_v4();
    let resources = Resources::learning_reviewer(&current, original, project, job)?;
    let generation = next(&mut inner)?;
    let task = Arc::new(Task {
        activity: Arc::downgrade(activity),
        runtime: Arc::downgrade(runtime),
        resources: Arc::clone(&resources),
        original,
        project,
        job,
        generation,
        stop: Arc::new(AtomicBool::new(false)),
        deadline: Instant::now() + DEADLINE,
        native: Mutex::new(Native {
            preparation: None,
            registration: None,
            process: None,
        }),
        slot: Mutex::new(Slot {
            started: false,
            original: None,
            observer: None,
            native_joined: false,
            joining: false,
            worker_joined: false,
            returned: false,
            normal_return: false,
            failed: false,
            attempt: None,
            submission: None,
            terminal: false,
        }),
        #[cfg(test)]
        before_prepare: AtomicBool::new(false),
        #[cfg(test)]
        cleanup: Mutex::new(None),
    });
    inner.entries.insert(
        (Family::LearningReviewer, original),
        Entry {
            family: Family::LearningReviewer,
            original,
            generation,
            state: State::Held,
            attempted: false,
        },
    );
    inner
        .resources
        .insert((Family::LearningReviewer, original), resources);
    inner
        .learning_reviewer_tasks
        .insert(original, Arc::clone(&task));
    controls.insert(original, Arc::clone(&task.stop));
    Ok(task)
}

pub(crate) fn status(activity: &Arc<NativeActivity>, original: Uuid) -> Result<View> {
    let task = activity
        .inner
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .learning_reviewer_tasks
        .get(&original)
        .cloned()
        .ok_or(UNAVAILABLE)?;
    task.view()
}
pub(crate) fn stop(activity: &Arc<NativeActivity>, original: Uuid) -> Result<()> {
    let stop = activity
        .learning_reviewer_controls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&original)
        .cloned()
        .ok_or(UNAVAILABLE)?;
    stop.store(true, Ordering::Release);
    Ok(())
}
pub(crate) fn stop_all(activity: &Arc<NativeActivity>) {
    for stop in activity
        .learning_reviewer_controls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .values()
    {
        stop.store(true, Ordering::Release);
    }
}
impl Task {
    /// Only genuine restricted enrollment can be supplied here. The app has no
    /// issuer yet, so this method has no positive production or IPC caller.
    pub(crate) fn start(
        self: &Arc<Self>,
        registration: QualifiedReviewerRegistration,
    ) -> Result<()> {
        self.spawn(Some(registration))
    }
    fn spawn(self: &Arc<Self>, registration: Option<QualifiedReviewerRegistration>) -> Result<()> {
        let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let current = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
        let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.exact(&current, &inner, true)?;
        {
            let _priority = self.priority(&activity, &inner)?;
        }
        let mut native = self.native.try_lock().map_err(|_| UNAVAILABLE)?;
        let mut slot = self.slot.try_lock().map_err(|_| UNAVAILABLE)?;
        if slot.started || native.registration.is_some() || native.process.is_some() {
            return Err(UNAVAILABLE.into());
        }
        slot.started = true;
        native.registration = registration;
        inner
            .entries
            .get_mut(&(Family::LearningReviewer, self.original))
            .ok_or(UNAVAILABLE)?
            .attempted = true;
        next(&mut inner)?;
        let (release, wait) = mpsc::channel();
        let original = Arc::clone(self);
        let handle = std::thread::Builder::new()
            .name(format!("learning-reviewer-{}", self.original))
            .spawn(move || original.run(wait))
            .map_err(|_| UNAVAILABLE)?;
        slot.original = Some(handle);
        let (observe, observe_wait) = mpsc::sync_channel(1);
        let original = Arc::downgrade(self);
        slot.observer = Some(tauri::async_runtime::spawn_blocking(move || {
            if observe_wait.recv().is_ok() {
                if let Some(original) = original.upgrade() {
                    original.join_original();
                }
            }
        }));
        observe.try_send(()).map_err(|_| UNAVAILABLE)?;
        drop(slot);
        drop(native);
        drop(inner);
        drop(current);
        // Both handles and actual resources are already retained. A lost
        // release cannot cause another spawn or discard the original handle.
        release.send(()).map_err(|_| UNAVAILABLE.into())
    }
    fn exact(&self, current: &DesktopRuntime, inner: &Inner, positive: bool) -> Result<()> {
        let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
        let controls = activity
            .learning_reviewer_controls
            .try_lock()
            .map_err(|_| UNAVAILABLE)?;
        if !controls
            .get(&self.original)
            .is_some_and(|original| Arc::ptr_eq(original, &self.stop))
        {
            return Err(UNAVAILABLE.into());
        }
        if !inner
            .learning_reviewer_tasks
            .get(&self.original)
            .is_some_and(|t| std::ptr::eq(t.as_ref(), self))
            || !inner
                .entries
                .get(&(Family::LearningReviewer, self.original))
                .is_some_and(|e| e.generation == self.generation)
            || !inner
                .resources
                .get(&(Family::LearningReviewer, self.original))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
            || !self
                .resources
                .learning_reviewer_matches(self.original, self.project, self.job)
            || !Arc::ptr_eq(self.resources.service(), &current.service)
            || !Arc::ptr_eq(self.resources.session(), &current.execution_session)
            || !Arc::ptr_eq(self.resources.blobs(), &current.blobs)
        {
            return Err(UNAVAILABLE.into());
        }
        runtime_inspection::same_leases(
            self.resources.application_lock(),
            &current._application_lock,
        )?;
        if positive {
            self.live()?;
            if inner.capture.is_some() || foreground(inner) {
                return Err(UNAVAILABLE.into());
            }
        }
        Ok(())
    }
    fn priority<'a>(
        &self,
        activity: &Arc<NativeActivity>,
        inner: &'a Inner,
    ) -> Result<archive_publications::ReviewerPriority<'a>> {
        archive_publications::reviewer_priority(
            activity,
            inner,
            self.resources.service(),
            self.resources.session(),
            self.resources.blobs(),
            self.resources.application_lock(),
        )
    }
    fn live(&self) -> Result<()> {
        self.live_at(Instant::now())
    }
    fn live_at(&self, now: Instant) -> Result<()> {
        if self.stop.load(Ordering::Acquire) || now >= self.deadline {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn current(&self) -> Result<()> {
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let current = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
        let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.exact(&current, &inner, true)?;
        let _priority = self.priority(&activity, &inner)?;
        Ok(())
    }
    fn run(self: Arc<Self>, wait: mpsc::Receiver<()>) {
        // The process stays in the retained Task even if this fixed worker
        // panics. Do not place it in a stack local that unwinding could drop.
        let mut native = self.native.lock().unwrap_or_else(|p| p.into_inner());
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            wait.recv().map_err(|_| UNAVAILABLE)?;
            #[cfg(test)]
            if let Some(cleanup) = self.cleanup.lock().unwrap().take() {
                tests::install_cleanup(cleanup);
            }
            self.perform(&mut native)
        }));
        let failed = !matches!(&result, Ok(Ok(())));
        if failed {
            self.stop.store(true, Ordering::Release);
            if let Some(original) = native.process.as_mut() {
                original.cancel_original();
                // A bounded negative drain of this same retained process. A
                // missing terminal never becomes a completed process/resource.
                let until = (Instant::now() + Duration::from_secs(2)).min(self.deadline);
                while !original.native_terminal_observed() && Instant::now() < until {
                    let _ = original.poll_original();
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
        self.observe_process(&native);
        drop(native);
        {
            let mut slot = self.slot.lock().unwrap_or_else(|p| p.into_inner());
            slot.returned = true;
            slot.normal_return = result.is_ok();
            slot.failed |= failed;
        }
        // Actual original handle custody survives arbitrary payload destruction.
        drop(result);
    }
    fn perform(&self, native: &mut Native) -> Result<()> {
        self.current()?;
        #[cfg(test)]
        self.before_prepare.store(true, Ordering::Release);
        native.preparation = Some(
            LearningReviewerPreparation::begin(
                Arc::clone(self.resources.service()),
                Arc::clone(self.resources.session()),
                self.project,
                self.job,
                Arc::clone(&self.stop),
            )
            .map_err(|e| e.to_string())?,
        );
        self.current()?;
        // Absence of enrollment is a fixed zero-dispatch path; no fixture can
        // promote a stored measurement or a caller boolean into registration.
        if native.registration.is_none() {
            return Err("A genuine restricted reviewer qualification is unavailable.".into());
        }
        while !native.preparation.as_ref().ok_or(UNAVAILABLE)?.ready() {
            self.current()?;
            native
                .preparation
                .as_mut()
                .ok_or(UNAVAILABLE)?
                .advance()
                .map_err(|e| e.to_string())?;
        }
        {
            let gate = self
                .resources
                .service()
                .learning_reviewer_dispatch()
                .map_err(|e| e.to_string())?;
            let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
            let current = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
            let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
            {
                let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
                self.exact(&current, &inner, true)?;
                let _priority = self.priority(&activity, &inner)?;
            }
            // Reservation runs without the activity lock. Any newly queued
            // foreground owner subsequently prevents actual launch/input; this
            // original quota is never recycled or replaced after reservation.
            let registration = native.registration.take().ok_or(UNAVAILABLE)?;
            native.process = Some(
                gate.reserve(
                    native.preparation.as_mut().ok_or(UNAVAILABLE)?,
                    registration,
                )
                .map_err(|e| e.to_string())?,
            );
        }
        self.observe_process(native);
        {
            let original = native.process.as_mut().ok_or(UNAVAILABLE)?;
            if !original.matches_native_sources(
                self.resources.service(),
                self.resources.session(),
                self.project,
                self.job,
                &self.stop,
            ) {
                return Err(UNAVAILABLE.into());
            }
            let gate = self
                .resources
                .service()
                .learning_reviewer_dispatch()
                .map_err(|e| e.to_string())?;
            let launch = gate.prepare_launch(original).map_err(|e| e.to_string())?;
            let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
            let current = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
            let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
            let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
            self.exact(&current, &inner, true)?;
            let _priority = self.priority(&activity, &inner)?;
            launch.execute().map_err(|e| e.to_string())?;
        }
        loop {
            self.current()?;
            let original = native.process.as_mut().ok_or(UNAVAILABLE)?;
            let write = original.poll_original().map_err(|e| e.to_string())?;
            if original.native_terminal_observed() {
                self.observe_process(native);
                return Ok(());
            }
            if write {
                let gate = self
                    .resources
                    .service()
                    .learning_reviewer_dispatch()
                    .map_err(|e| e.to_string())?;
                let input = gate.prepare_write(original).map_err(|e| e.to_string())?;
                let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
                let current = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
                let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
                let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
                self.exact(&current, &inner, true)?;
                let _priority = self.priority(&activity, &inner)?;
                input.execute().map_err(|e| e.to_string())?;
            }
            self.observe_process(native);
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    fn observe_process(&self, native: &Native) {
        if let Some(original) = &native.process {
            let mut slot = self.slot.lock().unwrap_or_else(|p| p.into_inner());
            slot.attempt = Some(original.attempt_id());
            slot.submission = Some(original.phase());
            slot.terminal = original.native_terminal_observed();
        }
    }
    fn join_original(&self) {
        let handle = {
            let mut slot = self.slot.lock().unwrap_or_else(|p| p.into_inner());
            if slot.joining || slot.native_joined {
                return;
            }
            let Some(original) = slot.original.take() else {
                return;
            };
            slot.joining = true;
            original
        };
        let joined = handle.join();
        {
            let mut slot = self.slot.lock().unwrap_or_else(|p| p.into_inner());
            slot.native_joined = true;
            slot.joining = false;
            slot.failed |= joined.is_err();
            slot.normal_return &= joined.is_ok();
        }
        drop(joined);
    }
    fn view(&self) -> Result<View> {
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
            slot.worker_joined = result.is_ok() && slot.native_joined;
            slot.failed |= !slot.worker_joined;
        }
        let view = View {
            original: self.original,
            project: self.project,
            job: self.job,
            attempt: slot.attempt,
            submission: slot.submission,
            stopped: self.stop.load(Ordering::Acquire),
            returned: slot.returned,
            worker_joined: slot.worker_joined,
            native_terminal_observed: slot.terminal,
            // A protocol/result receipt has no native descendant/effect proof.
            // Even normal completion remains fenced, with its original retained.
            recovery_required: slot.returned || slot.failed,
        };
        drop(slot);
        drop(observed);
        Ok(view)
    }
}
fn foreground(inner: &Inner) -> bool {
    inner.entries.values().any(|entry| {
        matches!(
            entry.family,
            Family::Worker
                | Family::Supervisor
                | Family::Experiment
                | Family::GithubIssueTask
                | Family::LearningEvaluationPrepare
        )
    })
}

#[cfg(test)]
#[path = "native_activity_learning_reviewer_tests.rs"]
mod tests;
