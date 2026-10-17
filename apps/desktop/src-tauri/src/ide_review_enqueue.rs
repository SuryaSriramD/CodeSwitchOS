//! Optional review metadata workers are separate from replaceable task delivery.
//! Actual thread handles, original Stop and resources stay owned until known ACK.
use super::*;
use crate::native_activity::resources::Resources;
use codeswitch_orchestrator::{
    learning_review::{
        LearningReviewEnqueuePreparation, ReviewEnqueueReceipt, REVIEW_DEADLINE_SECONDS,
    },
    native_process_evidence::NativeProcessReceipt,
    native_process_evidence_query::NativeProcessEvidenceRef,
};
use std::{
    future::Future,
    pin::Pin,
    sync::mpsc,
    task::{Context, Poll, Waker},
    thread::JoinHandle,
};
const CAPACITY: usize = 4;
const RECENT: usize = 32;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewEnqueueView {
    pub reference: NativeProcessEvidenceRef,
    pub returned: bool,
    pub joined: bool,
    pub no_worker_started: bool,
    pub stopped: bool,
    pub recovery_required: bool,
    pub receipt: Option<ReviewEnqueueReceipt>,
    pub error: Option<String>,
    pub publication: Option<Uuid>,
    pub acknowledged: bool,
    pub history_only: bool,
    pub execution_available: bool,
}
#[derive(Default)]
struct ResultState {
    returned: bool,
    joined: bool,
    no_worker_started: bool,
    recovery_required: bool,
    receipt: Option<ReviewEnqueueReceipt>,
    error: Option<String>,
    publication: Option<Uuid>,
}
type Outcome = Result<ReviewEnqueueReceipt, String>;
struct OriginalJoin {
    worker: Mutex<Option<JoinHandle<Outcome>>>,
    joined: AtomicBool,
    result: Mutex<Option<Outcome>>,
}
impl OriginalJoin {
    fn join(&self) {
        let worker = self.worker.lock().unwrap_or_else(|p| p.into_inner()).take();
        let Some(worker) = worker else {
            return;
        };
        let joined = worker.join();
        self.joined.store(true, Ordering::Release);
        let (outcome, panic) = match joined {
            Ok(outcome) => (outcome, None),
            Err(payload) => (
                Err("Original metadata worker panicked; recovery required.".into()),
                Some(payload),
            ),
        };
        *self.result.lock().unwrap_or_else(|p| p.into_inner()) = Some(outcome);
        drop(panic);
    }
}
#[derive(Default)]
struct Handles {
    join: Option<Arc<OriginalJoin>>,
    observer: Option<tauri::async_runtime::JoinHandle<()>>,
    observer_complete: bool,
    observer_failed: bool,
    incorporated: bool,
}
impl Handles {
    fn retain(&mut self, worker: JoinHandle<Outcome>) {
        let join = Arc::new(OriginalJoin {
            worker: Mutex::new(Some(worker)),
            joined: AtomicBool::new(false),
            result: Mutex::new(None),
        });
        self.join = Some(Arc::clone(&join));
        self.observer = Some(tauri::async_runtime::spawn_blocking(move || join.join()));
    }
    /// Poll the actual asynchronous join task. Never invoke OS join on a caller
    /// thread, including when a native handle's is_finished flag is already set.
    fn observe(&mut self) -> Result<Option<Outcome>, String> {
        if let Some(observer) = self.observer.as_mut() {
            let mut context = Context::from_waker(Waker::noop());
            if let Poll::Ready(result) = Pin::new(observer).poll(&mut context) {
                self.observer = None;
                self.observer_complete = true;
                self.observer_failed = result.is_err();
            }
        }
        if self.incorporated || !self.observer_complete {
            return Ok(None);
        }
        let join = self
            .join
            .as_ref()
            .ok_or("Original metadata join owner disappeared")?;
        if !join.joined.load(Ordering::Acquire) {
            return Err("Original metadata thread has not joined".into());
        }
        let result = join
            .result
            .try_lock()
            .map_err(err)?
            .take()
            .ok_or("Original metadata result is unavailable")?;
        self.incorporated = true;
        Ok(Some(if self.observer_failed {
            Err("Original metadata observer failed".into())
        } else {
            result
        }))
    }
}
struct Entry {
    reference: NativeProcessEvidenceRef,
    backend: Backend,
    _resources: Option<Arc<Resources>>,
    stop: Arc<AtomicBool>,
    parent_stop: Arc<AtomicBool>,
    deadline: Instant,
    #[cfg(test)]
    panic_worker: bool,
    #[cfg(test)]
    before_work: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    state: Mutex<ResultState>,
    handles: Mutex<Handles>,
}
impl Entry {
    fn view(&self) -> Result<ReviewEnqueueView, String> {
        if let Some(outcome) = self.handles.try_lock().map_err(err)?.observe()? {
            let mut state = self.state.lock().map_err(err)?;
            state.joined = true;
            match outcome {
                Ok(receipt) => {
                    state.receipt = Some(receipt);
                    state.publication = Some(Uuid::new_v4());
                }
                Err(error) => {
                    state.error = Some(error);
                    state.recovery_required = true;
                }
            }
        }
        let state = self.state.lock().map_err(err)?;
        Ok(ReviewEnqueueView {
            reference: self.reference.clone(),
            returned: state.returned,
            joined: state.joined,
            no_worker_started: state.no_worker_started,
            stopped: self.stop.load(Ordering::Acquire) || self.parent_stop.load(Ordering::Acquire),
            recovery_required: state.recovery_required,
            receipt: state.receipt.clone(),
            error: state.error.clone(),
            publication: state.publication,
            acknowledged: false,
            history_only: false,
            execution_available: false,
        })
    }
    fn before_write(&self) -> bool {
        !self.stop.load(Ordering::Acquire)
            && !self.parent_stop.load(Ordering::Acquire)
            && Instant::now() < self.deadline
    }
}
#[derive(Default)]
struct RegistryState {
    active: BTreeMap<Uuid, Arc<Entry>>,
    recent: VecDeque<ReviewEnqueueView>,
}
#[derive(Default)]
pub(super) struct Registry {
    state: Mutex<RegistryState>,
    #[cfg(test)]
    panic_worker: AtomicBool,
    #[cfg(test)]
    before_work: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}
impl Registry {
    /// The caller has persisted the exact event already. Starting optional work
    /// never waits for Store access, a source page, or the worker's response.
    pub(super) fn submit(
        self: &Arc<Self>,
        backend: &Backend,
        resources: Option<Arc<Resources>>,
        parent_stop: Arc<AtomicBool>,
        receipt: &NativeProcessReceipt,
    ) -> Result<Option<ReviewEnqueueView>, String> {
        self.retire_known()?;
        let reference = reference(receipt)?;
        let event = reference.command_id;
        if let Some(resources) = &resources {
            if !Arc::ptr_eq(resources.service(), &backend.service)
                || !Arc::ptr_eq(resources.session(), &backend.session)
            {
                return Err("Review metadata resources changed".into());
            }
        } else {
            #[cfg(not(test))]
            return Err("Review metadata native resources are unavailable".into());
        }
        let mut registry = self.state.lock().map_err(err)?;
        if let Some(original) = registry.active.get(&event) {
            if original.reference != reference
                || !Arc::ptr_eq(&original.backend.service, &backend.service)
                || !Arc::ptr_eq(&original.backend.session, &backend.session)
                || !Arc::ptr_eq(&original.parent_stop, &parent_stop)
                || match (&original._resources, &resources) {
                    (Some(original), Some(current)) => !Arc::ptr_eq(original, current),
                    (None, None) => false,
                    _ => true,
                }
            {
                return Err("Review metadata original source/control changed".into());
            }
            return original.view().map(Some);
        }
        if let Some(original) = registry
            .recent
            .iter()
            .find(|v| v.reference.command_id == event)
        {
            if original.reference != reference {
                return Err("Review metadata original changed".into());
            }
            return Ok(Some(original.clone()));
        }
        if registry.active.len() >= CAPACITY {
            // Optional work can be omitted. Pending or uncertain originals are
            // never evicted and do not block the foreground process receipt.
            return Ok(None);
        }
        let entry = Arc::new(Entry {
            reference,
            backend: Backend {
                service: Arc::clone(&backend.service),
                session: Arc::clone(&backend.session),
                _lock: backend._lock.try_clone().map_err(err)?,
            },
            _resources: resources,
            parent_stop,
            stop: Arc::new(AtomicBool::new(false)),
            deadline: Instant::now() + Duration::from_secs(REVIEW_DEADLINE_SECONDS),
            #[cfg(test)]
            panic_worker: self.panic_worker.load(Ordering::Acquire),
            #[cfg(test)]
            before_work: Mutex::new(self.before_work.lock().unwrap().take()),
            state: Mutex::default(),
            handles: Mutex::default(),
        });
        registry.active.insert(event, Arc::clone(&entry));
        // Keep the bounded registry lock through handle attachment so another
        // submit cannot acknowledge this same event during a spawn handoff gap.
        let (release, wait) = mpsc::sync_channel(1);
        let worker_entry = Arc::clone(&entry);
        let worker = std::thread::Builder::new()
            .name("review-enqueue-metadata".into())
            .spawn(move || {
                let outcome = if wait.recv().is_ok() {
                    collect(&worker_entry)
                } else {
                    Ok(omitted("Original metadata worker was not released."))
                };
                worker_entry
                    .state
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .returned = true;
                outcome
            });
        let worker = match worker {
            Ok(worker) => worker,
            Err(error) => {
                let mut state = entry.state.lock().map_err(err)?;
                state.returned = true;
                state.no_worker_started = true;
                state.receipt = Some(omitted("Optional metadata worker could not start."));
                state.error = Some(codeswitch_storage::redact_text(&error.to_string()));
                state.publication = Some(Uuid::new_v4());
                drop(state);
                return entry.view().map(Some);
            }
        };
        entry.handles.lock().map_err(err)?.retain(worker);
        // Both actual handles have an owner before any source work or before
        // the caller releases the private process acknowledgement.
        release.send(()).map_err(err)?;
        drop(registry);
        entry.view().map(Some)
    }
    pub(super) fn list(&self, project: Uuid) -> Result<Vec<ReviewEnqueueView>, String> {
        let state = self.state.lock().map_err(err)?;
        let mut views = state
            .recent
            .iter()
            .filter(|v| v.reference.project_id == project)
            .cloned()
            .collect::<Vec<_>>();
        for entry in state
            .active
            .values()
            .filter(|e| e.reference.project_id == project)
        {
            views.push(entry.view()?);
        }
        Ok(views)
    }
    pub(super) fn stop(&self, project: Uuid, event: Uuid) -> Result<ReviewEnqueueView, String> {
        let entry = self.entry(project, event)?;
        entry.stop.store(true, Ordering::Release);
        entry.view()
    }
    pub(super) fn stop_all(&self) {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        for entry in state.active.values() {
            entry.stop.store(true, Ordering::Release);
        }
    }
    fn entry(&self, project: Uuid, event: Uuid) -> Result<Arc<Entry>, String> {
        self.state
            .lock()
            .map_err(err)?
            .active
            .get(&event)
            .filter(|e| e.reference.project_id == project)
            .cloned()
            .ok_or("Original review metadata worker is unavailable".into())
    }
    pub(super) fn acknowledge(
        &self,
        project: Uuid,
        event: Uuid,
        publication: Uuid,
    ) -> Result<ReviewEnqueueView, String> {
        if let Some(previous) = self.state.lock().map_err(err)?.recent.iter().find(|v| {
            v.reference.project_id == project
                && v.reference.command_id == event
                && v.publication == Some(publication)
        }) {
            return Ok(previous.clone());
        }
        let entry = self.entry(project, event)?;
        let view = entry.view()?;
        if !(view.joined || view.no_worker_started)
            || !view.returned
            || view.recovery_required
            || view.receipt.is_none()
            || view.publication != Some(publication)
        {
            return Err("Original metadata result is not ready for acknowledgement".into());
        }
        {
            let handles = entry.handles.try_lock().map_err(err)?;
            if !view.no_worker_started
                && (!handles.observer_complete
                    || !handles.incorporated
                    || handles.observer.is_some())
            {
                return Err("Original metadata observer is still retained".into());
            }
        }
        let mut registry = self.state.lock().map_err(err)?;
        if !registry
            .active
            .get(&event)
            .is_some_and(|current| Arc::ptr_eq(current, &entry))
        {
            return Err("Original metadata acknowledgement changed".into());
        }
        let mut view = entry.view()?;
        if view.publication != Some(publication) || view.recovery_required {
            return Err("Original metadata publication changed".into());
        }
        view.acknowledged = true;
        view.history_only = true;
        registry.active.remove(&event);
        registry.recent.push_back(view.clone());
        while registry.recent.len() > RECENT {
            registry.recent.pop_front();
        }
        Ok(view)
    }
    fn retire_known(&self) -> Result<(), String> {
        let candidates = self
            .state
            .lock()
            .map_err(err)?
            .active
            .values()
            .cloned()
            .collect::<Vec<_>>();
        for entry in candidates {
            let view = entry.view()?;
            if let Some(publication) = view.publication.filter(|_| {
                (view.joined || view.no_worker_started)
                    && !view.recovery_required
                    && view.receipt.is_some()
            }) {
                // A normal joined result has already incorporated the exact
                // authenticated durable queue receipt or a verified no-effect
                // omission. Retirement never settles its parent process.
                let _ = self.acknowledge(
                    view.reference.project_id,
                    view.reference.command_id,
                    publication,
                )?;
            }
        }
        Ok(())
    }
}
fn reference(receipt: &NativeProcessReceipt) -> Result<NativeProcessEvidenceRef, String> {
    if receipt.execution_available
        || receipt.event_id != Some(receipt.command_id)
        || receipt.command_id.is_nil()
        || receipt.process_run_id.is_nil()
        || receipt.project_id.is_nil()
    {
        return Err("Review metadata requires its exact retained process observation".into());
    }
    Ok(NativeProcessEvidenceRef {
        project_id: receipt.project_id,
        process_run_id: receipt.process_run_id,
        command_id: receipt.command_id,
        project_sequence: receipt.project_sequence,
        revision: receipt.revision,
        event_id: receipt.event_id,
        request_digest: receipt.request_digest.clone(),
    })
}
fn omitted(detail: &str) -> ReviewEnqueueReceipt {
    ReviewEnqueueReceipt {
        original: None,
        phase: None,
        duplicate: false,
        omitted: Some(detail.into()),
        execution_available: false,
    }
}
fn collect(entry: &Entry) -> Result<ReviewEnqueueReceipt, String> {
    #[cfg(test)]
    if let Some(before) = entry.before_work.lock().unwrap().take() {
        before();
    }
    #[cfg(test)]
    if entry.panic_worker {
        panic!("actual optional metadata worker panic fixture");
    }
    if !entry.before_write() {
        return Ok(omitted(
            "Optional metadata collection was stopped before work.",
        ));
    }
    let mut owner = match LearningReviewEnqueuePreparation::begin(
        Arc::clone(&entry.backend.service),
        Arc::clone(&entry.backend.session),
        entry.reference.clone(),
        Arc::clone(&entry.stop),
        Arc::clone(&entry.parent_stop),
        entry.deadline,
    ) {
        Ok(owner) => owner,
        Err(error) => {
            return Ok(omitted(&format!(
                "Optional metadata preparation unavailable: {}",
                codeswitch_storage::redact_text(&error.to_string())
            )))
        }
    };
    while !owner.ready() {
        if let Err(error) = owner.advance() {
            return Ok(omitted(&format!(
                "Optional metadata collection incomplete: {}",
                codeswitch_storage::redact_text(&error.to_string())
            )));
        }
        std::thread::yield_now();
    }
    if !entry.before_write() {
        return Ok(omitted(
            "Optional metadata collection was stopped before publication.",
        ));
    }
    // After entering this publisher, an error may conceal a committed result.
    // Keep that original pending; do not automatically create another attempt.
    owner
        .finish()
        .map_err(|error| codeswitch_storage::redact_text(&error.to_string()))
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ReviewEnqueueOwner {
    Service {
        #[serde(rename = "sessionId")]
        session_id: Uuid,
    },
    Terminal,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewEnqueueQuery {
    owner: ReviewEnqueueOwner,
    project_id: Uuid,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewEnqueueStop {
    owner: ReviewEnqueueOwner,
    project_id: Uuid,
    event_id: Uuid,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewEnqueueAcknowledge {
    owner: ReviewEnqueueOwner,
    project_id: Uuid,
    event_id: Uuid,
    publication: Uuid,
}
fn registry(
    owner: &ReviewEnqueueOwner,
    terminal: &IdeWorkspaceBroker,
    services: &IdeServiceBroker,
) -> Result<Arc<Registry>, String> {
    match owner {
        ReviewEnqueueOwner::Terminal => Ok(Arc::clone(&terminal.review_enqueues)),
        ReviewEnqueueOwner::Service { session_id } => services.review_registry(*session_id),
    }
}
#[tauri::command]
pub async fn ide_review_enqueue_list(
    terminal: State<'_, Arc<IdeWorkspaceBroker>>,
    services: State<'_, Arc<IdeServiceBroker>>,
    request: ReviewEnqueueQuery,
) -> Result<Vec<ReviewEnqueueView>, String> {
    registry(&request.owner, &terminal, &services)?.list(request.project_id)
}
#[tauri::command]
pub async fn ide_review_enqueue_stop(
    terminal: State<'_, Arc<IdeWorkspaceBroker>>,
    services: State<'_, Arc<IdeServiceBroker>>,
    request: ReviewEnqueueStop,
) -> Result<ReviewEnqueueView, String> {
    registry(&request.owner, &terminal, &services)?.stop(request.project_id, request.event_id)
}
#[tauri::command]
pub async fn ide_review_enqueue_acknowledge(
    terminal: State<'_, Arc<IdeWorkspaceBroker>>,
    services: State<'_, Arc<IdeServiceBroker>>,
    request: ReviewEnqueueAcknowledge,
) -> Result<ReviewEnqueueView, String> {
    registry(&request.owner, &terminal, &services)?.acknowledge(
        request.project_id,
        request.event_id,
        request.publication,
    )
}

#[cfg(test)]
#[path = "ide_review_enqueue_tests.rs"]
mod tests;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewEnqueueProjectQuery {
    project_id: Uuid,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewEnqueueItem {
    owner: ReviewEnqueueOwner,
    view: ReviewEnqueueView,
}
#[tauri::command]
pub async fn ide_review_enqueue_project(
    terminal: State<'_, Arc<IdeWorkspaceBroker>>,
    services: State<'_, Arc<IdeServiceBroker>>,
    request: ReviewEnqueueProjectQuery,
) -> Result<Vec<ReviewEnqueueItem>, String> {
    if request.project_id.is_nil() {
        return Err("Review metadata project is missing".into());
    }
    let mut result = terminal
        .review_enqueues
        .list(request.project_id)?
        .into_iter()
        .map(|view| ReviewEnqueueItem {
            owner: ReviewEnqueueOwner::Terminal,
            view,
        })
        .collect::<Vec<_>>();
    // Copy the bounded retained registry identities first. No service map lock
    // is held while observing a worker; observation only polls its async join.
    for (session_id, registry) in services.review_registry_entries()? {
        result.extend(registry.list(request.project_id)?.into_iter().map(|view| {
            ReviewEnqueueItem {
                owner: ReviewEnqueueOwner::Service { session_id },
                view,
            }
        }));
    }
    if result.len() > 512 {
        return Err("Review metadata listing exceeds its retained bound".into());
    }
    Ok(result)
}
