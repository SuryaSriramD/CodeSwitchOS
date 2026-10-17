//! One actual preparation worker owns the cold lifecycle inspection before any
//! project/conversation lookup. Its result grants no provider or writer authority.
use super::{consent_join, resources::Resources, *};
use crate::{
    direct_chat::{
        preparation::{PrepareRequest, PreparedMessage, SubmitRequest},
        DirectChatBroker,
    },
    DesktopRuntime,
};
use codeswitch_orchestrator::project_lifecycle::ProjectLifecycleInspection;
use codeswitch_storage::NativeProjectLifecycleState;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Weak,
    },
    time::{Duration, Instant},
};
const ACTIVE: usize = 64;
const DEADLINE: Duration = Duration::from_secs(120);
const MAX_REQUEST: usize = 256 * 1024;
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Request {
    pub session_id: Uuid,
    pub request_id: Uuid,
    pub request: PrepareRequest,
}
impl Request {
    fn digest(&self) -> Result<String> {
        self.request.validate_shape()?;
        if self.session_id.is_nil() || self.request_id.is_nil() {
            return Err(UNAVAILABLE.into());
        }
        // Fixed tuple version 1. Optional values are explicit null, defaults
        // are typed, nested objects recursively sort keys; arrays retain order.
        let bytes = serde_json::to_vec(&canonical(serde_json::json!([
            1,
            self.session_id,
            self.request_id,
            self.request.project_id,
            self.request.conversation_id,
            self.request.prompt,
            self.request.provider,
            self.request.parallel_enabled,
            self.request.working_copy_id,
            self.request.selected_skill,
            self.request.recall,
            self.request.settings
        ])))
        .map_err(|_| UNAVAILABLE)?;
        if bytes.len() > MAX_REQUEST {
            return Err(UNAVAILABLE.into());
        }
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }
}
fn canonical(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(values) => {
            let sorted: BTreeMap<_, _> = values.into_iter().collect();
            serde_json::Value::Object(
                sorted
                    .into_iter()
                    .map(|(key, value)| (key, canonical(value)))
                    .collect(),
            )
        }
        serde_json::Value::Array(values) => {
            serde_json::Value::Array(values.into_iter().map(canonical).collect())
        }
        value => value,
    }
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct View {
    pub session_id: Uuid,
    pub request_id: Uuid,
    pub request: PrepareRequest,
    pub request_digest: String,
    pub returned: bool,
    pub joined: bool,
    pub stopped: bool,
    pub recovery_required: bool,
    pub result: Option<PreparedMessage>,
    pub error: Option<String>,
    pub publication: Option<Uuid>,
    pub consumed: bool,
}
struct Reply {
    join: consent_join::Slot<PreparedMessage>,
    publication: Uuid,
    offered: bool,
}
pub(crate) struct Task {
    activity: Weak<NativeActivity>,
    runtime: Weak<Mutex<DesktopRuntime>>,
    broker: Arc<DirectChatBroker>,
    resources: Arc<Resources>,
    root: std::path::PathBuf,
    request: Request,
    digest: String,
    message: PreparedMessage,
    generation: u64,
    deadline: Instant,
    stopped: Arc<AtomicBool>,
    returned: AtomicBool,
    consumed: AtomicBool,
    lifecycle: Mutex<Option<ProjectLifecycleInspection>>,
    reply: Mutex<Reply>,
    #[cfg(test)]
    before_read: Mutex<Option<tests::Pause>>,
    #[cfg(test)]
    cleanup: Mutex<Option<tests::Cleanup>>,
    #[cfg(test)]
    read_boundaries: std::sync::atomic::AtomicUsize,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Session {
    pub session_id: Uuid,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Identity {
    pub session_id: Uuid,
    pub request_id: Uuid,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Acknowledge {
    pub session_id: Uuid,
    pub request_id: Uuid,
    pub publication: Uuid,
}
pub(crate) fn session(activity: &Arc<NativeActivity>) -> Session {
    Session {
        session_id: activity.direct_chat_preparation_session,
    }
}
fn session_matches(activity: &Arc<NativeActivity>, supplied: Uuid) -> Result<()> {
    if supplied != activity.direct_chat_preparation_session {
        return Err(UNAVAILABLE.into());
    }
    Ok(())
}
pub(crate) fn submit(
    activity: &Arc<NativeActivity>,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    broker: &Arc<DirectChatBroker>,
    request: Request,
) -> Result<View> {
    let task = admit(activity, runtime, broker, request)?;
    task.spawn()?;
    task.view()
}
fn admit(
    activity: &Arc<NativeActivity>,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    broker: &Arc<DirectChatBroker>,
    request: Request,
) -> Result<Arc<Task>> {
    let digest = request.digest()?;
    if !broker.preparation_activity_matches(activity) {
        return Err(UNAVAILABLE.into());
    }
    if request.session_id != activity.direct_chat_preparation_session {
        return Err("This preparation belongs to an earlier app session. Inspect the original message; automatic preparation retry is unavailable.".into());
    }
    let current = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
    let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
    let mut controls = activity
        .direct_chat_preparation_controls
        .try_lock()
        .map_err(|_| UNAVAILABLE)?;
    if let Some(original) = inner.direct_chat_preparations.get(&request.request_id) {
        if original.digest != digest
            || !original.runtime.ptr_eq(&Arc::downgrade(runtime))
            || !Arc::ptr_eq(&original.broker, broker)
        {
            return Err(UNAVAILABLE.into());
        }
        original.exact(&inner, &controls)?;
        original.current(&current)?;
        return Ok(Arc::clone(original));
    }
    let key = (Family::DirectChatPreparation, request.request_id);
    if inner
        .direct_chat_preparations_retired
        .contains_key(&request.request_id)
        || inner.entries.contains_key(&key)
        || inner.resources.contains_key(&key)
        || controls.contains_key(&request.request_id)
        || inner.capture.is_some()
        || inner.entries.len() >= LIMIT
        || inner.direct_chat_preparations.len() >= ACTIVE
        || controls.len() != inner.direct_chat_preparations.len()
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
    for original in inner.direct_chat_preparations.values() {
        original.exact(&inner, &controls)?;
    }
    // Freeze both identities exactly once, after duplicate and stale-session checks.
    let input = request.request.clone().freeze()?;
    let project = Uuid::parse_str(&input.project_id).map_err(|_| UNAVAILABLE)?;
    let message = PreparedMessage {
        input,
        intent_id: Uuid::new_v4().to_string(),
    };
    let resources =
        Resources::direct_chat_preparation(&current, request.request_id, project, digest.clone())?;
    let generation = next(&mut inner)?;
    let task = Arc::new(Task {
        activity: Arc::downgrade(activity),
        runtime: Arc::downgrade(runtime),
        broker: Arc::clone(broker),
        resources: Arc::clone(&resources),
        root: current.workspace_root.clone(),
        request,
        digest,
        message,
        generation,
        deadline: Instant::now() + DEADLINE,
        stopped: Arc::new(AtomicBool::new(false)),
        returned: AtomicBool::new(false),
        consumed: AtomicBool::new(false),
        lifecycle: Mutex::new(None),
        reply: Mutex::new(Reply {
            join: consent_join::Slot::default(),
            publication: Uuid::new_v4(),
            offered: false,
        }),
        #[cfg(test)]
        before_read: Mutex::new(None),
        #[cfg(test)]
        cleanup: Mutex::new(None),
        #[cfg(test)]
        read_boundaries: std::sync::atomic::AtomicUsize::new(0),
    });
    controls.insert(task.request.request_id, Arc::clone(&task.stopped));
    inner.entries.insert(
        key,
        Entry {
            family: key.0,
            original: key.1,
            generation,
            state: State::Held,
            attempted: true,
        },
    );
    inner.resources.insert(key, resources);
    inner
        .direct_chat_preparations
        .insert(key.1, Arc::clone(&task));
    Ok(task)
}
fn task(activity: &Arc<NativeActivity>, request: Uuid) -> Result<Arc<Task>> {
    activity
        .inner
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .direct_chat_preparations
        .get(&request)
        .cloned()
        .ok_or_else(|| UNAVAILABLE.into())
}
pub(crate) fn status(activity: &Arc<NativeActivity>, request: Identity) -> Result<View> {
    session_matches(activity, request.session_id)?;
    task(activity, request.request_id)?.view()
}
pub(crate) fn list(activity: &Arc<NativeActivity>) -> Result<Vec<View>> {
    let originals: Vec<_> = activity
        .inner
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .direct_chat_preparations
        .values()
        .cloned()
        .collect();
    originals.iter().map(|task| task.view()).collect()
}
pub(crate) fn stop(activity: &Arc<NativeActivity>, request: Identity) -> Result<View> {
    session_matches(activity, request.session_id)?;
    let signal = activity
        .direct_chat_preparation_controls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&request.request_id)
        .cloned()
        .ok_or(UNAVAILABLE)?;
    signal.store(true, Ordering::Release);
    status(activity, request)
}
pub(crate) fn stop_all(activity: &Arc<NativeActivity>) {
    for signal in activity
        .direct_chat_preparation_controls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .values()
    {
        signal.store(true, Ordering::Release);
    }
}
pub(crate) fn acknowledge(activity: &Arc<NativeActivity>, request: Acknowledge) -> Result<()> {
    session_matches(activity, request.session_id)?;
    let publication = request.publication;
    let request = request.request_id;
    if request.is_nil() || publication.is_nil() {
        return Err(UNAVAILABLE.into());
    }
    let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
    let mut controls = activity
        .direct_chat_preparation_controls
        .try_lock()
        .map_err(|_| UNAVAILABLE)?;
    let key = (Family::DirectChatPreparation, request);
    let Some(task) = inner.direct_chat_preparations.get(&request).cloned() else {
        if inner
            .direct_chat_preparations_retired
            .get(&request)
            .is_some_and(|(_, offered)| *offered == publication)
            && !inner.entries.contains_key(&key)
            && !inner.resources.contains_key(&key)
            && !controls.contains_key(&request)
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
        || reply.publication != publication
        || !reply.join.pending.as_ref().is_some_and(|result| {
            result.is_err()
                || task.consumed.load(Ordering::Acquire)
                || task.stopped.load(Ordering::Acquire)
        })
    {
        return Err(UNAVAILABLE.into());
    }
    // This removes only an unused preparation capability. It cannot ACK a send,
    // process, pending publication, repository writer or other activity family.
    task.broker
        .retire_preparation(&task.message.intent_id, &task)?;
    next(&mut inner)?;
    inner
        .direct_chat_preparations_retired
        .insert(request, (task.digest.clone(), publication));
    inner.entries.remove(&key);
    inner.resources.remove(&key);
    inner.direct_chat_preparations.remove(&request);
    controls.remove(&request);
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
    #[cfg(test)]
    pub(crate) fn note_read_boundary(&self) {
        self.read_boundaries.fetch_add(1, Ordering::Release);
    }

    fn exact(&self, inner: &Inner, controls: &BTreeMap<Uuid, Arc<AtomicBool>>) -> Result<()> {
        let key = (Family::DirectChatPreparation, self.request.request_id);
        if !inner
            .direct_chat_preparations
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
            return Err("Original message preparation is stopped or expired.".into());
        }
        Ok(())
    }
    pub(crate) fn check_current(&self) -> Result<()> {
        self.try_check_current().map_err(|error| match error {
            BoundaryError::Contended => UNAVAILABLE.into(),
            BoundaryError::Invalid(error) => error,
        })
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
        let controls = boundary_lock(&activity.direct_chat_preparation_controls)?;
        self.exact(&inner, &controls)
            .map_err(BoundaryError::Invalid)?;
        if inner.capture.is_some() {
            return Err(BoundaryError::Invalid(UNAVAILABLE.into()));
        }
        self.live().map_err(BoundaryError::Invalid)
    }
    pub(crate) fn worker_check(&self) -> Result<()> {
        loop {
            match self.try_check_current() {
                Ok(()) => return Ok(()),
                Err(BoundaryError::Invalid(error)) => return Err(error),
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
            .direct_chat_preparation_controls
            .try_lock()
            .map_err(|_| UNAVAILABLE)?;
        self.exact(&inner, &controls)?;
        let mut reply = self.reply.try_lock().map_err(|_| UNAVAILABLE)?;
        if reply.join.attempted {
            return Ok(());
        }
        reply.join.original = Some(self.request.request_id);
        reply.join.attempted = true;
        let (release, wait) = mpsc::sync_channel(1);
        let task = Arc::clone(self);
        reply.join.handle = Some(
            std::thread::Builder::new()
                .name(format!("direct-chat-prepare-{}", self.request.request_id))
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
    fn perform(self: &Arc<Self>) -> Result<PreparedMessage> {
        self.worker_check()?;
        let service = self.resources.service();
        let session = self.resources.session();
        let project = Uuid::parse_str(&self.request.request.project_id).map_err(|_| UNAVAILABLE)?;
        let owner = service
            .prepare_project_lifecycle_inspection(session, project, Arc::clone(&self.stopped))
            .map_err(|e| e.to_string())?;
        let mut source = self.lifecycle.lock().map_err(|_| UNAVAILABLE)?;
        if source.is_some() {
            return Err(UNAVAILABLE.into());
        }
        *source = Some(owner);
        let owner = source.as_mut().ok_or(UNAVAILABLE)?;
        while !owner.progress().complete {
            self.worker_check()?;
            service
                .advance_project_lifecycle_inspection(session, owner)
                .map_err(|e| e.to_string())?;
        }
        self.worker_check()?;
        let state = service
            .finish_project_lifecycle_inspection(session, owner)
            .map_err(|e| e.to_string())?;
        if state.project() != project || state.state() != NativeProjectLifecycleState::Active {
            return Err("Project deletion prevents message preparation.".into());
        }
        drop(source);
        #[cfg(test)]
        if let Some(pause) = self.before_read.lock().map_err(|_| UNAVAILABLE)?.take() {
            pause.wait()?;
        }
        self.worker_check()?;
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let message =
            self.broker
                .prepare_retained(&runtime, self.message.clone(), Arc::downgrade(self))?;
        self.check_prepared_current()?;
        Ok(message)
    }
    pub(crate) fn check_prepared_current(&self) -> Result<()> {
        self.check_current()?;
        let source = self.lifecycle.try_lock().map_err(|_| UNAVAILABLE)?;
        self.resources
            .service()
            .recheck_finished_project_lifecycle_inspection(
                self.resources.session(),
                source.as_ref().ok_or(UNAVAILABLE)?,
            )
            .map_err(|e| e.to_string())?;
        self.check_current()
    }
    pub(crate) fn consume(&self, request: &SubmitRequest) -> Result<()> {
        self.check_prepared_current()?;
        let reply = self.reply.try_lock().map_err(|_| UNAVAILABLE)?;
        if !self.returned.load(Ordering::Acquire)
            || !reply.join.joined
            || reply.join.observer_failed
            || !reply.offered
            || !reply
                .join
                .pending
                .as_ref()
                .is_some_and(|result| result.is_ok())
            || self.message.intent_id != request.intent_id
            || serde_json::to_value(&self.message.input).map_err(|_| UNAVAILABLE)?
                != serde_json::to_value(&request.input).map_err(|_| UNAVAILABLE)?
        {
            return Err(UNAVAILABLE.into());
        }
        self.live()?;
        self.consumed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| UNAVAILABLE)?;
        Ok(())
    }
    fn view(&self) -> Result<View> {
        let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        let controls = activity
            .direct_chat_preparation_controls
            .try_lock()
            .map_err(|_| UNAVAILABLE)?;
        self.exact(&inner, &controls)?;
        let mut reply = self.reply.try_lock().map_err(|_| UNAVAILABLE)?;
        consent_join::observe(&mut reply.join)?;
        let normal = self.returned.load(Ordering::Acquire) && !reply.join.observer_failed;
        if reply.join.joined && normal && reply.join.pending.is_some() {
            reply.offered = true;
        }
        let outcome = if reply.join.joined && normal {
            reply.join.pending.as_ref()
        } else {
            None
        };
        Ok(View {
            session_id: self.request.session_id,
            request_id: self.request.request_id,
            request: self.request.request.clone(),
            request_digest: self.digest.clone(),
            returned: self.returned.load(Ordering::Acquire) || reply.join.joined,
            joined: reply.join.joined,
            stopped: self.stopped.load(Ordering::Acquire),
            recovery_required: (reply.join.attempted
                && reply.join.handle.is_none()
                && reply.join.join.is_none())
                || reply.join.observer_failed
                || (reply.join.joined && !normal),
            result: outcome.and_then(|result| result.as_ref().ok()).cloned(),
            error: outcome
                .and_then(|result| result.as_ref().err())
                .cloned()
                .or_else(|| (reply.join.joined && !normal).then(|| UNAVAILABLE.into())),
            publication: reply.offered.then_some(reply.publication),
            consumed: self.consumed.load(Ordering::Acquire),
        })
    }
}
#[cfg(test)]
#[path = "native_activity_direct_chat_preparation_tests.rs"]
mod tests;
