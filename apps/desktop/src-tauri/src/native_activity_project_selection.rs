//! One actual worker owns bounded navigation source pages and the fixed native
//! selection commit. Its receipt grants no execution or provider authority.
use super::{consent_join, resources::Resources, *};
use crate::DesktopRuntime;
use codeswitch_orchestrator::service::projects::{
    NativeProjectSelection, OpenProjectRequest, ProjectOpenReceipt,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Weak,
    },
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};
const ACTIVE: usize = 64;
const DEADLINE: Duration = Duration::from_secs(120);
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Identity {
    pub command_id: Uuid,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Acknowledge {
    pub command_id: Uuid,
    pub publication: Uuid,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct View {
    pub request: OpenProjectRequest,
    pub request_digest: String,
    pub returned: bool,
    pub joined: bool,
    pub stopped: bool,
    pub recovery_required: bool,
    pub result: Option<ProjectOpenReceipt>,
    pub error: Option<String>,
    pub publication: Option<Uuid>,
}
struct Reply {
    join: consent_join::Slot<ProjectOpenReceipt>,
    publication: Uuid,
    offered: bool,
}
pub(crate) struct Task {
    activity: Weak<NativeActivity>,
    runtime: Weak<Mutex<DesktopRuntime>>,
    resources: Arc<Resources>,
    root: std::path::PathBuf,
    request: OpenProjectRequest,
    original: Uuid,
    digest: String,
    generation: u64,
    deadline: Instant,
    stopped: Arc<AtomicBool>,
    returned: AtomicBool,
    publishing: AtomicBool,
    source: Mutex<Option<NativeProjectSelection>>,
    reply: Mutex<Reply>,
    #[cfg(test)]
    before_commit: Mutex<Option<tests::Pause>>,
    #[cfg(test)]
    cleanup: Mutex<Option<tests::Cleanup>>,
}
fn request_digest(request: &OpenProjectRequest) -> Result<(Uuid, String)> {
    let original = Uuid::parse_str(&request.command_id).map_err(|_| UNAVAILABLE)?;
    let bytes = serde_json::to_vec(request).map_err(|_| UNAVAILABLE)?;
    if original.is_nil() || original.to_string() != request.command_id || bytes.len() > 16 * 1024 {
        return Err(UNAVAILABLE.into());
    }
    Ok((original, format!("{:x}", Sha256::digest(bytes))))
}
fn admit(
    activity: &Arc<NativeActivity>,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    request: OpenProjectRequest,
) -> Result<Arc<Task>> {
    let (original, digest) = request_digest(&request)?;
    let current = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
    let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
    let mut controls = activity
        .project_selection_controls
        .try_lock()
        .map_err(|_| UNAVAILABLE)?;
    if let Some(task) = inner.project_selections.get(&original) {
        if task.digest != digest || !task.runtime.ptr_eq(&Arc::downgrade(runtime)) {
            return Err(UNAVAILABLE.into());
        }
        task.exact(&inner, &controls)?;
        task.current(&current)?;
        return Ok(Arc::clone(task));
    }
    let key = (Family::ProjectSelection, original);
    if inner.project_selections_retired.contains_key(&original)
        || inner.entries.contains_key(&key)
        || inner.resources.contains_key(&key)
        || controls.contains_key(&original)
        || inner.capture.is_some()
        || inner.entries.len() >= LIMIT
        || inner.project_selections.len() >= ACTIVE
        || controls.len() != inner.project_selections.len()
        || inner
            .entries
            .keys()
            .filter(|(family, _)| *family == key.0)
            .count()
            != controls.len()
        || inner
            .resources
            .keys()
            .filter(|(family, _)| *family == key.0)
            .count()
            != controls.len()
    {
        return Err(UNAVAILABLE.into());
    }
    for task in inner.project_selections.values() {
        task.exact(&inner, &controls)?;
    }
    let resources = Resources::project_selection(&current, original, digest.clone())?;
    let generation = next(&mut inner)?;
    let task = Arc::new(Task {
        activity: Arc::downgrade(activity),
        runtime: Arc::downgrade(runtime),
        resources: Arc::clone(&resources),
        root: current.workspace_root.clone(),
        request,
        original,
        digest,
        generation,
        deadline: Instant::now() + DEADLINE,
        stopped: Arc::new(AtomicBool::new(false)),
        returned: AtomicBool::new(false),
        publishing: AtomicBool::new(false),
        source: Mutex::new(None),
        reply: Mutex::new(Reply {
            join: Default::default(),
            publication: Uuid::new_v4(),
            offered: false,
        }),
        #[cfg(test)]
        before_commit: Mutex::new(None),
        #[cfg(test)]
        cleanup: Mutex::new(None),
    });
    controls.insert(original, Arc::clone(&task.stopped));
    inner.entries.insert(
        key,
        Entry {
            family: key.0,
            original,
            generation,
            state: State::Held,
            attempted: true,
        },
    );
    inner.resources.insert(key, resources);
    inner.project_selections.insert(original, Arc::clone(&task));
    Ok(task)
}
pub(crate) fn submit(
    activity: &Arc<NativeActivity>,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    request: OpenProjectRequest,
) -> Result<View> {
    let task = admit(activity, runtime, request)?;
    task.spawn()?;
    task.view()
}
/// Legacy return shape, through the same retained worker and actual join.
pub(crate) async fn open(
    activity: &Arc<NativeActivity>,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    request: OpenProjectRequest,
) -> Result<ProjectOpenReceipt> {
    let task = admit(activity, runtime, request)?;
    task.spawn()?;
    std::future::poll_fn(|context| match task.view_with_context(context) {
        Err(error) => Poll::Ready(Err(error)),
        Ok(view) if view.joined => Poll::Ready(
            view.result
                .ok_or_else(|| view.error.unwrap_or_else(|| UNAVAILABLE.into())),
        ),
        Ok(_) => Poll::Pending,
    })
    .await
}
fn task(activity: &Arc<NativeActivity>, original: Uuid) -> Result<Arc<Task>> {
    activity
        .inner
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .project_selections
        .get(&original)
        .cloned()
        .ok_or_else(|| UNAVAILABLE.into())
}
pub(crate) fn status(activity: &Arc<NativeActivity>, request: Identity) -> Result<View> {
    task(activity, request.command_id)?.view()
}
pub(crate) fn list(activity: &Arc<NativeActivity>) -> Result<Vec<View>> {
    let tasks = {
        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        let controls = activity
            .project_selection_controls
            .try_lock()
            .map_err(|_| UNAVAILABLE)?;
        let count = inner.project_selections.len();
        if count > ACTIVE
            || controls.len() != count
            || inner
                .entries
                .keys()
                .filter(|(family, _)| *family == Family::ProjectSelection)
                .count()
                != count
            || inner
                .resources
                .keys()
                .filter(|(family, _)| *family == Family::ProjectSelection)
                .count()
                != count
        {
            return Err(UNAVAILABLE.into());
        }
        for task in inner.project_selections.values() {
            task.exact(&inner, &controls)?;
        }
        inner
            .project_selections
            .values()
            .cloned()
            .collect::<Vec<_>>()
    };
    tasks.iter().map(|task| task.view()).collect()
}
pub(crate) fn stop(activity: &Arc<NativeActivity>, request: Identity) -> Result<View> {
    let signal = activity
        .project_selection_controls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&request.command_id)
        .cloned()
        .ok_or(UNAVAILABLE)?;
    signal.store(true, Ordering::Release);
    status(activity, request)
}
pub(crate) fn stop_all(activity: &Arc<NativeActivity>) {
    for signal in activity
        .project_selection_controls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .values()
    {
        signal.store(true, Ordering::Release);
    }
}
pub(crate) fn acknowledge(activity: &Arc<NativeActivity>, request: Acknowledge) -> Result<()> {
    if request.command_id.is_nil() || request.publication.is_nil() {
        return Err(UNAVAILABLE.into());
    }
    let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
    let mut controls = activity
        .project_selection_controls
        .try_lock()
        .map_err(|_| UNAVAILABLE)?;
    let key = (Family::ProjectSelection, request.command_id);
    let Some(task) = inner.project_selections.get(&request.command_id).cloned() else {
        if inner
            .project_selections_retired
            .get(&request.command_id)
            .is_some_and(|(_, p)| *p == request.publication)
            && !inner.entries.contains_key(&key)
            && !inner.resources.contains_key(&key)
            && !controls.contains_key(&key.1)
        {
            return Ok(());
        }
        return Err(UNAVAILABLE.into());
    };
    task.exact(&inner, &controls)?;
    let reply = task.reply.try_lock().map_err(|_| UNAVAILABLE)?;
    if !task.returned.load(Ordering::Acquire)
        || !reply.join.joined
        || reply.join.observer_failed
        || !reply.offered
        || reply.publication != request.publication
        || !reply
            .join
            .pending
            .as_ref()
            .is_some_and(|outcome| outcome.is_ok() || !task.publishing.load(Ordering::Acquire))
    {
        return Err(UNAVAILABLE.into());
    }
    next(&mut inner)?;
    inner
        .project_selections_retired
        .insert(key.1, (task.digest.clone(), request.publication));
    inner.project_selections.remove(&key.1);
    inner.entries.remove(&key);
    inner.resources.remove(&key);
    controls.remove(&key.1);
    Ok(())
}
enum BoundaryError {
    Contended,
    Invalid(String),
}
fn boundary_lock<T>(mutex: &Mutex<T>) -> std::result::Result<MutexGuard<'_, T>, BoundaryError> {
    mutex.try_lock().map_err(|error| match error {
        std::sync::TryLockError::WouldBlock => BoundaryError::Contended,
        std::sync::TryLockError::Poisoned(_) => BoundaryError::Invalid(UNAVAILABLE.into()),
    })
}
impl Task {
    fn exact(&self, inner: &Inner, controls: &BTreeMap<Uuid, Arc<AtomicBool>>) -> Result<()> {
        let key = (Family::ProjectSelection, self.original);
        if !inner
            .project_selections
            .get(&key.1)
            .is_some_and(|held| std::ptr::eq(held.as_ref(), self))
            || !inner.entries.get(&key).is_some_and(|entry| {
                entry.family == key.0
                    && entry.original == key.1
                    && entry.generation == self.generation
                    && entry.attempted
            })
            || !inner
                .resources
                .get(&key)
                .is_some_and(|held| Arc::ptr_eq(held, &self.resources))
            || !controls
                .get(&key.1)
                .is_some_and(|held| Arc::ptr_eq(held, &self.stopped))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn current(&self, current: &DesktopRuntime) -> Result<()> {
        if !Arc::ptr_eq(&current.service, self.resources.service())
            || !Arc::ptr_eq(&current.execution_session, self.resources.session())
            || !Arc::ptr_eq(&current.blobs, self.resources.blobs())
            || current.workspace_root != self.root
        {
            return Err(UNAVAILABLE.into());
        }
        runtime_inspection::same_leases(
            self.resources.application_lock(),
            &current._application_lock,
        )
    }
    fn live(&self) -> Result<()> {
        if self.stopped.load(Ordering::Acquire) || Instant::now() >= self.deadline {
            Err("Original project selection is stopped or expired.".into())
        } else {
            Ok(())
        }
    }
    fn try_check_current(&self) -> std::result::Result<(), BoundaryError> {
        self.live().map_err(BoundaryError::Invalid)?;
        let runtime = self
            .runtime
            .upgrade()
            .ok_or_else(|| BoundaryError::Invalid(UNAVAILABLE.into()))?;
        let current = boundary_lock(&runtime)?;
        self.current(&current).map_err(BoundaryError::Invalid)?;
        let activity = self
            .activity
            .upgrade()
            .ok_or_else(|| BoundaryError::Invalid(UNAVAILABLE.into()))?;
        let inner = boundary_lock(&activity.inner)?;
        let controls = boundary_lock(&activity.project_selection_controls)?;
        self.exact(&inner, &controls)
            .map_err(BoundaryError::Invalid)?;
        if inner.capture.is_some() {
            return Err(BoundaryError::Invalid(UNAVAILABLE.into()));
        }
        self.live().map_err(BoundaryError::Invalid)
    }
    fn worker_check(&self) -> Result<()> {
        loop {
            match self.try_check_current() {
                Ok(()) => return Ok(()),
                Err(BoundaryError::Invalid(e)) => return Err(e),
                Err(BoundaryError::Contended) => {
                    self.live()?;
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }
    fn spawn(self: &Arc<Self>) -> Result<()> {
        let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        let controls = activity
            .project_selection_controls
            .try_lock()
            .map_err(|_| UNAVAILABLE)?;
        self.exact(&inner, &controls)?;
        let mut reply = self.reply.try_lock().map_err(|_| UNAVAILABLE)?;
        if reply.join.attempted {
            return Ok(());
        }
        reply.join.original = Some(self.original);
        reply.join.attempted = true;
        let (release, wait) = mpsc::sync_channel(1);
        let task = Arc::clone(self);
        reply.join.handle = Some(
            std::thread::Builder::new()
                .name(format!("project-selection-{}", self.original))
                .spawn(move || {
                    wait.recv().map_err(|_| UNAVAILABLE)?;
                    #[cfg(test)]
                    if let Some(cleanup) = task.cleanup.lock().map_err(|_| UNAVAILABLE)?.take() {
                        tests::install_cleanup(cleanup);
                    }
                    let result = task.perform();
                    task.returned.store(true, Ordering::Release);
                    result
                })
                .map_err(|_| UNAVAILABLE)?,
        );
        consent_join::retain_observer(&mut reply.join)?;
        release.try_send(()).map_err(|_| UNAVAILABLE)?;
        Ok(())
    }
    fn perform(&self) -> Result<ProjectOpenReceipt> {
        self.worker_check()?;
        let service = self.resources.service();
        let session = self.resources.session();
        let owner = service
            .prepare_project_selection(
                session,
                &self.request,
                Arc::clone(&self.stopped),
                self.deadline,
            )
            .map_err(|e| e.to_string())?;
        let mut source = self.source.lock().map_err(|_| UNAVAILABLE)?;
        if source.is_some() {
            return Err(UNAVAILABLE.into());
        }
        *source = Some(owner);
        let owner = source.as_mut().ok_or(UNAVAILABLE)?;
        while !owner.complete() {
            self.worker_check()?;
            service
                .advance_project_selection(session, owner)
                .map_err(|e| e.to_string())?;
        }
        #[cfg(test)]
        if let Some(pause) = self.before_commit.lock().map_err(|_| UNAVAILABLE)?.take() {
            pause.wait()?;
        }
        self.worker_check()?;
        self.publishing.store(true, Ordering::Release);
        service
            .commit_project_selection(session, owner)
            .map_err(|e| e.to_string())
    }
    fn view(&self) -> Result<View> {
        self.view_with_context(&mut Context::from_waker(Waker::noop()))
    }
    fn view_with_context(&self, context: &mut Context<'_>) -> Result<View> {
        let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        let controls = activity
            .project_selection_controls
            .try_lock()
            .map_err(|_| UNAVAILABLE)?;
        self.exact(&inner, &controls)?;
        let mut reply = self.reply.try_lock().map_err(|_| UNAVAILABLE)?;
        consent_join::observe_with_context(&mut reply.join, context)?;
        let normal = self.returned.load(Ordering::Acquire) && !reply.join.observer_failed;
        let outcome = if reply.join.joined && normal {
            reply.join.pending.as_ref()
        } else {
            None
        };
        let uncertain = reply.join.joined
            && (!normal
                || (self.publishing.load(Ordering::Acquire)
                    && outcome.is_some_and(|r| r.is_err())));
        if outcome.is_some() && !uncertain {
            reply.offered = true;
        }
        let outcome = if reply.join.joined && normal {
            reply.join.pending.as_ref()
        } else {
            None
        };
        Ok(View {
            request: self.request.clone(),
            request_digest: self.digest.clone(),
            returned: self.returned.load(Ordering::Acquire) || reply.join.joined,
            joined: reply.join.joined,
            stopped: self.stopped.load(Ordering::Acquire),
            recovery_required: uncertain
                || reply.join.observer_failed
                || (reply.join.attempted
                    && reply.join.handle.is_none()
                    && reply.join.join.is_none()),
            result: outcome.and_then(|r| r.as_ref().ok()).cloned(),
            error: outcome
                .and_then(|r| r.as_ref().err())
                .cloned()
                .or_else(|| (reply.join.joined && !normal).then(|| UNAVAILABLE.into())),
            publication: reply.offered.then_some(reply.publication),
        })
    }
}
#[cfg(test)]
#[path = "native_activity_project_selection_tests.rs"]
mod tests;
