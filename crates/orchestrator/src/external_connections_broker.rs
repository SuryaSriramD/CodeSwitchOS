//! Retained MCP owner. Requests, SDK objects, native credentials and HTTP task
//! handles remain inside its named current-thread runtime. History is inert.
use super::{
    broker_journal as journal,
    grant::{BrokerSource, GrantOwner},
    persistence,
    setup::{BrokerCredential, CredentialSetup},
    unavailable, Result,
};
use crate::execution::CoreSession;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    net::SocketAddr,
    sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        Arc, Condvar, Mutex, Weak,
    },
    thread::JoinHandle,
    time::Duration,
};
use tokio::sync::{mpsc, oneshot, Notify};
use uuid::Uuid;

pub use super::mcp_http::{NativeBrokerDispatch, NativeBrokerHttp};
/// Implemented by the native desktop resource owner. This boundary provides
/// only the opaque fixed dispatch, never a caller-provided effect closure.
pub trait NativeBrokerCustody: Send + Sync {
    fn handoff(&self, request: NativeBrokerDispatch) -> Result<NativeBrokerHttp>;
}
#[derive(Clone)]
pub struct BrokerStop(SessionControl);
impl BrokerStop {
    pub fn stop(&self) {
        self.0.cancel();
    }
    pub fn stopped(&self) -> bool {
        self.0.cancelled()
    }
}
pub struct NativeBrokerAllocation {
    original: Uuid,
    control: SessionControl,
}
impl Default for NativeBrokerAllocation {
    fn default() -> Self {
        Self::new()
    }
}
impl NativeBrokerAllocation {
    pub fn new() -> Self {
        Self {
            original: Uuid::new_v4(),
            control: SessionControl::new(),
        }
    }
    pub fn original(&self) -> Uuid {
        self.original
    }
    pub fn stop_handle(&self) -> BrokerStop {
        BrokerStop(self.control.clone())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[repr(u8)]
pub enum ActionPhase {
    Queued,
    Prepared,
    DispatchClaimed,
    Completed,
    StoppedBeforeDispatch,
    FailedBeforeDispatch,
    Uncertain,
    RejectedBeforeDispatch,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BrokerFailure {
    Stopped,
    Unavailable,
    Bound,
    Protocol,
    Authentication,
    Transport,
    Journal,
    CatalogChanged,
    Qualification,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionStatus {
    pub original: Uuid,
    pub phase: ActionPhase,
    pub stopped: bool,
    pub failure: Option<BrokerFailure>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadToolRequest {
    pub tool: String,
    pub arguments: Value,
}
struct Control {
    stopped: AtomicBool,
    wake: Notify,
    released: Mutex<bool>,
    startup_wake: Condvar,
}
#[derive(Clone)]
pub(super) struct SessionControl(Arc<Control>);
impl SessionControl {
    pub(super) fn new() -> Self {
        Self(Arc::new(Control {
            stopped: AtomicBool::new(false),
            wake: Notify::new(),
            released: Mutex::new(false),
            startup_wake: Condvar::new(),
        }))
    }
    pub(super) fn cancelled(&self) -> bool {
        self.0.stopped.load(Ordering::Acquire)
    }
    pub(super) fn cancel(&self) {
        self.0.stopped.store(true, Ordering::Release);
        self.0.wake.notify_waiters();
        // The same original thread may still be behind its release latch.
        // Holding this tiny local mutex prevents a check-to-wait lost wakeup.
        let _latch = self.0.released.lock().unwrap_or_else(|p| p.into_inner());
        self.0.startup_wake.notify_all();
    }
    pub(super) fn wait_for_release(&self) -> bool {
        let mut released = self.0.released.lock().unwrap_or_else(|p| p.into_inner());
        while !*released && !self.cancelled() {
            released = self
                .0
                .startup_wake
                .wait(released)
                .unwrap_or_else(|p| p.into_inner());
        }
        *released && !self.cancelled()
    }
    pub(super) fn release_original(&self) -> Result<()> {
        let mut released = self.0.released.lock().map_err(persistence)?;
        if *released || self.cancelled() {
            return Err(unavailable());
        }
        *released = true;
        self.0.startup_wake.notify_all();
        Ok(())
    }
    pub(super) async fn cancelled_future(&self) {
        loop {
            let wake = self.0.wake.notified();
            if self.cancelled() {
                return;
            }
            wake.await;
        }
    }
}
pub(super) struct Action {
    pub(super) original: Uuid,
    control: SessionControl,
    phase: AtomicU8,
    submitted: AtomicBool,
    failure: Mutex<Option<BrokerFailure>>,
    pub(super) journal: Mutex<Option<journal::ActionJournal>>,
}
impl Action {
    pub(super) fn new() -> Self {
        Self {
            original: Uuid::new_v4(),
            control: SessionControl::new(),
            phase: AtomicU8::new(ActionPhase::Queued as u8),
            submitted: AtomicBool::new(false),
            failure: Mutex::new(None),
            journal: Mutex::new(None),
        }
    }
    pub(super) fn cancelled(&self) -> bool {
        self.control.cancelled()
    }
    pub(super) async fn cancelled_future(&self) {
        self.control.cancelled_future().await
    }
    pub(super) fn publish(&self, phase: ActionPhase, failure: Option<BrokerFailure>) {
        *self.failure.lock().unwrap_or_else(|p| p.into_inner()) = failure;
        self.phase.store(phase as u8, Ordering::Release);
    }
    fn status(&self) -> ActionStatus {
        let phase = match self.phase.load(Ordering::Acquire) {
            0 => ActionPhase::Queued,
            1 => ActionPhase::Prepared,
            2 => ActionPhase::DispatchClaimed,
            3 => ActionPhase::Completed,
            4 => ActionPhase::StoppedBeforeDispatch,
            5 => ActionPhase::FailedBeforeDispatch,
            _ => ActionPhase::Uncertain,
        };
        ActionStatus {
            original: self.original,
            phase,
            stopped: self.cancelled(),
            failure: *self.failure.lock().unwrap_or_else(|p| p.into_inner()),
        }
    }
}
/// Opaque qualified runtime custody. No production issuer exists until exact
/// local-beta and transport/resource qualification has passed. No constructor,
/// deserialization, caller boolean or historical receipt can create this value.
/// Its eventual native issuer must retain the actual candidate/resource proof.
pub struct ExternalTransportActivation {
    core: Weak<CoreSession>,
    setup: Uuid,
    approval: Uuid,
    configuration: String,
    peer: SocketAddr,
    original: Uuid,
}
impl ExternalTransportActivation {
    pub(super) fn peer(&self) -> SocketAddr {
        self.peer
    }
    pub(super) fn matches_source(&self, source: &BrokerSource, session: Uuid) -> Result<()> {
        if self.original.is_nil()
            || self.original != session
            || self
                .core
                .upgrade()
                .is_none_or(|core| !Arc::ptr_eq(&core, &source.core))
            || self.setup != source.setup_original()
            || self.approval != source.approval_original()
            || self.configuration != source.account().configuration.digest()
            || self.peer.port() != 443
            || !codeswitch_runner::release_dns::public_address(self.peer.ip())
        {
            return Err(unavailable());
        }
        Ok(())
    }
}
struct Prepare {
    action: Arc<Action>,
    request: ReadToolRequest,
    admitted: oneshot::Sender<Result<ActionStatus>>,
}
enum Job {
    Prepare(Prepare),
    Submit {
        action: Arc<Action>,
        observed: oneshot::Sender<Result<ActionStatus>>,
    },
}
struct Shared {
    issue_source: Option<Arc<BrokerSource>>,
    actions: Mutex<BTreeMap<Uuid, Arc<Action>>>,
    control: SessionControl,
}
/// Negative controls and bounded metadata only; not an SDK/client/credential.
#[derive(Clone)]
pub struct BrokerHandle {
    shared: Arc<Shared>,
    send: mpsc::Sender<Job>,
    original: Uuid,
}
impl BrokerHandle {
    pub fn issue_context(&self) -> Result<super::issue_task::NativeIssueContext> {
        if self.shared.control.cancelled() {
            return Err(unavailable());
        }
        Ok(super::issue_task::NativeIssueContext::new(
            Arc::clone(self.shared.issue_source.as_ref().ok_or_else(unavailable)?),
            self.original,
            BrokerStop(self.shared.control.clone()),
        ))
    }
    pub fn original(&self) -> Uuid {
        self.original
    }
    /// A successful reply acknowledges the authenticated durable original, not
    /// merely insertion into the in-memory queue. Dropping this reply never
    /// cancels or retries the retained original. Status/Stop remain independent.
    pub async fn prepare(&self, request: ReadToolRequest) -> Result<ActionStatus> {
        let admitted = self.enqueue_preparation(request)?;
        admitted.await.map_err(|_| unavailable())?
    }
    fn enqueue_preparation(
        &self,
        request: ReadToolRequest,
    ) -> Result<oneshot::Receiver<Result<ActionStatus>>> {
        if self.shared.control.cancelled() {
            return Err(unavailable());
        }
        let mut actions = self.shared.actions.try_lock().map_err(|_| unavailable())?;
        // Completed rows can be read from durable paging after this projection
        // evicts them. Original UUIDs are never accepted as new submissions.
        actions.retain(|_, a| {
            matches!(
                a.status().phase,
                ActionPhase::Queued
                    | ActionPhase::Prepared
                    | ActionPhase::DispatchClaimed
                    | ActionPhase::Uncertain
            )
        });
        if actions.len() >= 8 {
            return Err(unavailable());
        }
        let action = Arc::new(Action::new());
        let (admitted, observation) = oneshot::channel();
        actions.insert(action.original, Arc::clone(&action));
        if self
            .send
            .try_send(Job::Prepare(Prepare {
                action: Arc::clone(&action),
                request,
                admitted,
            }))
            .is_err()
        {
            action.publish(
                ActionPhase::FailedBeforeDispatch,
                Some(BrokerFailure::Bound),
            );
        }
        Ok(observation)
    }
    /// Submit only the already durable native original. Repeating this call
    /// after losing a reply observes the same action and cannot enqueue again.
    pub async fn submit(&self, original: Uuid) -> Result<ActionStatus> {
        match self.enqueue_submission(original)? {
            Some(reply) => reply.await.map_err(|_| unavailable())?,
            None => self.status(original)?.ok_or_else(unavailable),
        }
    }
    fn enqueue_submission(
        &self,
        original: Uuid,
    ) -> Result<Option<oneshot::Receiver<Result<ActionStatus>>>> {
        let actions = self.shared.actions.try_lock().map_err(|_| unavailable())?;
        let action = actions.get(&original).ok_or_else(unavailable)?;
        // Known attempts remain observable after Stop; observation cannot revive
        // a grant or change the immutable request. History cannot create Action.
        if action.submitted.load(Ordering::Acquire) {
            return Ok(None);
        }
        if self.shared.control.cancelled()
            || action.cancelled()
            || action.status().phase != ActionPhase::Prepared
        {
            return Err(unavailable());
        }
        if action.submitted.swap(true, Ordering::AcqRel) {
            return Ok(None);
        }
        let (observed, reply) = oneshot::channel();
        if self
            .send
            .try_send(Job::Submit {
                action: Arc::clone(action),
                observed,
            })
            .is_err()
        {
            action.publish(ActionPhase::Uncertain, Some(BrokerFailure::Bound));
        }
        Ok(Some(reply))
    }
    pub fn status(&self, original: Uuid) -> Result<Option<ActionStatus>> {
        Ok(self
            .shared
            .actions
            .try_lock()
            .map_err(|_| unavailable())?
            .get(&original)
            .map(|a| a.status()))
    }
    pub fn active(&self) -> Result<Vec<ActionStatus>> {
        Ok(self
            .shared
            .actions
            .try_lock()
            .map_err(|_| unavailable())?
            .values()
            .map(|a| a.status())
            .collect())
    }
    pub fn cancel(&self, original: Uuid) -> Result<()> {
        let actions = self.shared.actions.try_lock().map_err(|_| unavailable())?;
        if let Some(action) = actions.get(&original) {
            action.control.cancel();
        }
        Ok(())
    }
    pub fn stop(&self) {
        self.shared.control.cancel();
    }
}
/// An actual thread handle is retained before release. A finished callback is
/// not settlement: the enclosing NativeActivity owner must join this handle.
pub struct NativeBrokerWorker {
    handle: Option<JoinHandle<()>>,
    control: SessionControl,
}
impl NativeBrokerWorker {
    pub fn release(&mut self) -> Result<()> {
        self.control.release_original()
    }
    pub fn finished(&self) -> bool {
        self.handle.as_ref().is_some_and(JoinHandle::is_finished)
    }
    /// Transfer the original finished thread to native join custody. This
    /// performs no join: a caller must retain the returned owner before
    /// scheduling its blocking observation, and never infer settlement here.
    pub fn take_finished_join(&mut self) -> Result<Arc<NativeBrokerJoin>> {
        if !self.finished() {
            return Err(unavailable());
        }
        Ok(Arc::new(NativeBrokerJoin {
            original: Mutex::new(Some(self.handle.take().ok_or_else(unavailable)?)),
            outcome: AtomicU8::new(0),
        }))
    }
    pub fn stop(&self) {
        self.control.cancel();
    }
}
/// Actual original SDK thread custody, retained by the desktop before the
/// blocking observer is scheduled. It cannot dispatch, release, or recreate SDK
/// work. Its atomic result survives observer metadata and panic-payload failure.
pub struct NativeBrokerJoin {
    original: Mutex<Option<JoinHandle<()>>>,
    outcome: AtomicU8,
}
impl NativeBrokerJoin {
    pub fn join(&self) {
        let original = match self.original.lock() {
            Ok(mut held) => held.take(),
            Err(_) => return,
        };
        if let Some(original) = original {
            let result = original.join();
            self.outcome
                .store(if result.is_ok() { 1 } else { 2 }, Ordering::Release);
            // Do not drop a user panic payload before recording the actual join.
            drop(result);
        }
    }
    pub fn outcome(&self) -> Option<bool> {
        match self.outcome.load(Ordering::Acquire) {
            1 => Some(true),
            2 => Some(false),
            _ => None,
        }
    }
}
impl Drop for NativeBrokerWorker {
    fn drop(&mut self) {
        self.control.cancel(); /* Desktop retains this owner until actual join; Drop grants no settlement. */
    }
}
/// Allocate only after native activity has retained the original setup/consent
/// resources. The explicit activation argument cannot be supplied by IPC.
pub fn retain(
    allocation: NativeBrokerAllocation,
    setup: &mut CredentialSetup,
    consent: GrantOwner,
    activation: ExternalTransportActivation,
    custody: Arc<dyn NativeBrokerCustody>,
) -> Result<(BrokerHandle, NativeBrokerWorker)> {
    let original = allocation.original;
    let control = allocation.control;
    if control.cancelled() {
        return Err(unavailable());
    }
    let source = Arc::new(consent.into_broker_source()?);
    source.link_stop(BrokerStop(control.clone()))?;
    activation.matches_source(&source, original)?;
    let gate = source.service.store.dispatch_guard().map_err(persistence)?;
    source.current(&gate)?;
    let credential = setup.take_broker_credential(&source, &gate, BrokerStop(control.clone()))?;
    drop(gate);
    let shared = Arc::new(Shared {
        issue_source: Some(Arc::clone(&source)),
        actions: Mutex::new(BTreeMap::new()),
        control: control.clone(),
    });
    let (send, receive) = mpsc::channel(8);
    let actor_shared = Arc::clone(&shared);
    let actor_control = control.clone();
    let thread = retained_thread(original, control.clone(), move || {
        let _scope = tracing::subscriber::set_default(tracing::subscriber::NoSubscriber::default());
        // No ambient subscriber is inherited by runtime-created workers.
        thread_local! {static TRACE:std::cell::RefCell<Option<tracing::subscriber::DefaultGuard>>=const {std::cell::RefCell::new(None)};}
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .on_thread_start(|| {
                TRACE.with(|t| {
                    *t.borrow_mut() = Some(tracing::subscriber::set_default(
                        tracing::subscriber::NoSubscriber::default(),
                    ))
                })
            })
            .on_thread_stop(|| {
                TRACE.with(|t| {
                    t.borrow_mut().take();
                })
            })
            .build();
        if let Ok(runtime) = runtime {
            runtime.block_on(run(
                original,
                source,
                credential,
                activation,
                custody,
                receive,
                Arc::clone(&actor_shared),
            ));
        }
        actor_control.cancel();
        for action in actor_shared
            .actions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .values()
        {
            if matches!(
                action.status().phase,
                ActionPhase::Queued | ActionPhase::Prepared | ActionPhase::DispatchClaimed
            ) {
                action.publish(ActionPhase::Uncertain, Some(BrokerFailure::Unavailable));
            }
        }
    })?;
    Ok((
        BrokerHandle {
            shared,
            send,
            original,
        },
        NativeBrokerWorker {
            handle: Some(thread),
            control,
        },
    ))
}
fn retained_thread(
    original: Uuid,
    control: SessionControl,
    run: impl FnOnce() + Send + 'static,
) -> Result<JoinHandle<()>> {
    std::thread::Builder::new()
        .name(format!("codeswitch-mcp-{original}"))
        .spawn(move || {
            if control.wait_for_release() {
                run();
            }
        })
        .map_err(persistence)
}
async fn run(
    original: Uuid,
    source: Arc<BrokerSource>,
    credential: BrokerCredential,
    activation: ExternalTransportActivation,
    custody: Arc<dyn NativeBrokerCustody>,
    mut jobs: mpsc::Receiver<Job>,
    shared: Arc<Shared>,
) {
    use rmcp::{
        model::{ClientCapabilities, ClientConfig, Implementation, ProtocolVersion},
        ServiceExt,
    };
    let catalog = Arc::new(Mutex::new(None));
    let (transport, outgoing, incoming) =
        super::mcp_wire::ClosedTransport::new(original, shared.control.clone());
    let driver = tokio::spawn(super::mcp_http::drive(super::mcp_http::DriverInputs {
        session: original,
        source: Arc::clone(&source),
        credential,
        activation,
        control: shared.control.clone(),
        custody,
        catalog: Arc::clone(&catalog),
        queue: outgoing,
        incoming,
    }));
    let config = ClientConfig::new(
        ClientCapabilities::default(),
        Implementation::new("CodeSwitchOS", "0.1.0"),
    )
    .with_protocol_version(ProtocolVersion::V_2025_11_25);
    let service = tokio::time::timeout(Duration::from_secs(60), config.serve(transport)).await;
    if let Ok(Ok(service)) = service {
        if super::mcp_wire::catalog(service.peer(), original)
            .await
            .is_ok()
        {
            loop {
                let job = tokio::select! { _=shared.control.cancelled_future()=>break, job=jobs.recv()=>match job {Some(j)=>j,None=>break} };
                let (action, observed) = match job {
                    Job::Prepare(request) => {
                        admit(original, &source, &catalog, request);
                        continue;
                    }
                    Job::Submit { action, observed } => (action, observed),
                };
                // Preparation has already persisted its exact immutable request.
                // This queue can contain at most one Submit for this native action.
                let (tool, arguments) = {
                    let guard = action.journal.lock().unwrap_or_else(|p| p.into_inner());
                    let Some(journal) = guard.as_ref() else {
                        let _ = observed.send(Err(unavailable()));
                        action.publish(ActionPhase::Uncertain, Some(BrokerFailure::Journal));
                        continue;
                    };
                    (
                        journal.record().binding.tool.clone(),
                        journal.record().binding.arguments.clone(),
                    )
                };
                let _ = observed.send(Ok(action.status()));
                if super::mcp_wire::call(
                    service.peer(),
                    original,
                    Arc::clone(&action),
                    tool,
                    arguments,
                )
                .await
                .is_err()
                    && matches!(
                        action.status().phase,
                        ActionPhase::Prepared | ActionPhase::DispatchClaimed
                    )
                {
                    action.publish(ActionPhase::Uncertain, Some(BrokerFailure::Protocol));
                }
            }
        }
        shared.control.cancel();
        // Retain and await the actual SDK close future, including its service
        // task. No timeout drops it and invents a successful native close.
        let _closed = service.cancel().await;
    }
    shared.control.cancel();
    let joined = driver.await.is_ok();
    if joined {
        let actions: Vec<_> = shared
            .actions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .cloned()
            .collect();
        for action in actions {
            if matches!(
                action.status().phase,
                ActionPhase::Prepared | ActionPhase::DispatchClaimed | ActionPhase::Uncertain
            ) {
                let unfinished = action
                    .journal
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .as_ref()
                    .is_some_and(|journal| journal.record().stage < 3);
                if unfinished {
                    super::mcp_http::finish_stopped(&source, &action);
                }
            }
        }
    }
}
fn admit(
    session: Uuid,
    source: &BrokerSource,
    catalog: &Mutex<Option<journal::CapturedCatalog>>,
    job: Prepare,
) {
    if prepare(session, source, catalog, &job).is_err() {
        let attempted = job
            .action
            .journal
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_some();
        job.action.publish(
            if attempted {
                ActionPhase::Uncertain
            } else if job.action.cancelled() {
                ActionPhase::StoppedBeforeDispatch
            } else {
                ActionPhase::FailedBeforeDispatch
            },
            Some(BrokerFailure::Unavailable),
        );
        let _ = job.admitted.send(Err(unavailable()));
        return;
    }
    // The single-use stage1 claim is durable before acknowledging admission or
    // sending this request through the SDK peer. Lost replies do not retry it.
    let _ = job.admitted.send(Ok(job.action.status()));
}
fn prepare(
    session: Uuid,
    source: &BrokerSource,
    catalog: &Mutex<Option<journal::CapturedCatalog>>,
    job: &Prepare,
) -> Result<()> {
    if job.action.cancelled() {
        return Err(unavailable());
    }
    let catalog = catalog.lock().map_err(persistence)?;
    let catalog = catalog.as_ref().ok_or_else(unavailable)?;
    if !catalog.tools.contains(&job.request.tool) {
        return Err(unavailable());
    }
    let arguments = source.tool_arguments(&job.request.tool, &job.request.arguments)?;
    let gate = source.service.store.dispatch_guard().map_err(persistence)?;
    let guards = source.current(&gate)?;
    let binding = journal::Binding {
        project: source.project(),
        session,
        setup: source.setup_original(),
        approval: source.approval_original(),
        account: source.account().clone(),
        consent_digest: source.consent_digest()?,
        catalog_digest: catalog.digest.clone(),
        tool: job.request.tool.clone(),
        arguments,
    };
    let mut retained = job.action.journal.lock().map_err(persistence)?;
    if retained.is_some() {
        return Err(unavailable());
    }
    *retained = Some(journal::ActionJournal::new(
        job.action.original,
        binding,
        guards,
    ));
    retained
        .as_mut()
        .ok_or_else(unavailable)?
        .write(&source.service, &gate)?;
    job.action.publish(ActionPhase::Prepared, None);
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPage {
    pub actions: Vec<ActionStatus>,
    pub after: Option<String>,
    pub upper_bound: Option<String>,
    pub has_more: bool,
}
impl crate::service::CoordinatorService {
    /// Paged authenticated originals, independently of the active native map.
    /// Restored history can be inspected but never acquires a worker/permit.
    pub fn external_action_history(
        &self,
        core: &CoreSession,
        project: Uuid,
        after: Option<&str>,
        upper_bound: Option<&str>,
        limit: usize,
    ) -> Result<HistoryPage> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        let catalog = self.project_catalog(core)?;
        if !catalog.projects.iter().any(|p| p.id == project.to_string()) {
            return Err(unavailable());
        }
        crate::project_lifecycle::active_project_fence(&self.store, project)?;
        let prefix = format!("project.external.action.v1.{project}.");
        let page = self
            .store
            .command_projection_keys_page(&prefix, after, upper_bound, limit)
            .map_err(persistence)?;
        let mut actions = Vec::new();
        for key in &page.keys {
            let original = key
                .strip_prefix(&prefix)
                .and_then(|v| Uuid::parse_str(v).ok())
                .ok_or_else(unavailable)?;
            let record = journal::read(self, &gate, project, original)?;
            actions.push(ActionStatus {
                original,
                phase: record.phase,
                stopped: record.failure == Some(BrokerFailure::Stopped),
                failure: record.failure,
            });
        }
        Ok(HistoryPage {
            actions,
            after: page.keys.last().cloned(),
            upper_bound: page.upper_bound,
            has_more: page.has_more,
        })
    }
    pub fn inspect_external_action(
        &self,
        core: &CoreSession,
        project: Uuid,
        original: Uuid,
    ) -> Result<ActionStatus> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        let catalog = self.project_catalog(core)?;
        if !catalog.projects.iter().any(|p| p.id == project.to_string()) {
            return Err(unavailable());
        }
        crate::project_lifecycle::active_project_fence(&self.store, project)?;
        let record = journal::read(self, &gate, project, original)?;
        Ok(ActionStatus {
            original,
            phase: record.phase,
            stopped: record.failure == Some(BrokerFailure::Stopped),
            failure: record.failure,
        })
    }
}

#[cfg(test)]
pub(super) fn test_durable_admission(source: &BrokerSource) {
    let gate = source.service.store.dispatch_guard().unwrap();
    let captured = journal::retain_catalog(
        source,
        &gate,
        br#"{"tools":[{"name":"issue_read","inputSchema":{"type":"object"}}]}"#,
    )
    .unwrap();
    drop(gate);
    let catalog = Mutex::new(Some(captured));
    let (send, mut receive) = mpsc::channel(8);
    let handle = BrokerHandle {
        shared: Arc::new(Shared {
            issue_source: None,
            actions: Mutex::new(BTreeMap::new()),
            control: SessionControl::new(),
        }),
        send,
        original: Uuid::new_v4(),
    };
    let request = || ReadToolRequest {
        tool: "issue_read".into(),
        arguments: serde_json::json!({"method":"get","issue_number":1}),
    };
    let mut acknowledgment = handle.enqueue_preparation(request()).unwrap();
    assert!(matches!(
        acknowledgment.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    let Job::Prepare(queued) = receive.try_recv().unwrap() else {
        panic!("preparation cannot submit")
    };
    let original = queued.action.original;
    assert!(handle.enqueue_submission(original).is_err());
    admit(handle.original, source, &catalog, queued);
    let observed = acknowledgment.try_recv().unwrap().unwrap();
    assert_eq!(observed.original, original);
    assert_eq!(observed.phase, ActionPhase::Prepared);
    assert!(receive.try_recv().is_err());
    let gate = source.service.store.dispatch_guard().unwrap();
    assert_eq!(
        journal::read(&source.service, &gate, source.project(), original)
            .unwrap()
            .phase,
        ActionPhase::Prepared
    );
    drop(gate);
    // A lost submit reply and concurrent repeated submit share one native owner.
    let lost = handle.enqueue_submission(original).unwrap().unwrap();
    drop(lost);
    let duplicate = handle.clone();
    assert!(
        std::thread::spawn(move || duplicate.enqueue_submission(original).unwrap().is_none())
            .join()
            .unwrap()
    );
    assert!(handle.enqueue_submission(original).unwrap().is_none());
    let Job::Submit { action, observed } = receive.try_recv().unwrap() else {
        panic!("exact submission expected")
    };
    assert_eq!(action.original, original);
    assert!(observed.send(Ok(action.status())).is_err());
    assert!(receive.try_recv().is_err());
    // The actual durable claim rejects a second request identity even if a
    // duplicate adapter accidentally tried to reuse the existing native owner.
    let gate = source.service.store.dispatch_guard().unwrap();
    let mut held = action.journal.lock().unwrap();
    let journal = held.as_mut().unwrap();
    journal
        .claim(source, &gate, serde_json::json!(91), "a".repeat(64))
        .unwrap();
    assert!(journal
        .claim(source, &gate, serde_json::json!(92), "b".repeat(64))
        .is_err());
    drop(held);
    drop(gate);
    let core = source.service.begin_execution_lifecycle().unwrap();
    assert_eq!(
        source
            .service
            .inspect_external_action(&core, source.project(), original)
            .unwrap()
            .phase,
        ActionPhase::DispatchClaimed
    );
    let (send, mut fresh_queue) = mpsc::channel(8);
    let restored = BrokerHandle {
        shared: Arc::new(Shared {
            issue_source: None,
            actions: Mutex::new(BTreeMap::new()),
            control: SessionControl::new(),
        }),
        send,
        original: Uuid::new_v4(),
    };
    assert!(restored.enqueue_submission(original).is_err());
    assert!(fresh_queue.try_recv().is_err());
    assert!(handle.enqueue_submission(original).unwrap().is_none());
    assert!(receive.try_recv().is_err());
}

#[cfg(test)]
pub(super) fn test_activation_identity(source: &BrokerSource) {
    let original = Uuid::new_v4();
    let activation = ExternalTransportActivation {
        core: Arc::downgrade(&source.core),
        setup: source.setup_original(),
        approval: source.approval_original(),
        configuration: source.account().configuration.digest().to_owned(),
        peer: "1.1.1.1:443".parse().unwrap(),
        original,
    };
    assert!(activation.matches_source(source, original).is_ok());
    assert!(activation.matches_source(source, Uuid::new_v4()).is_err());
    assert!(activation.matches_source(source, Uuid::nil()).is_err());
}
#[cfg(test)]
mod startup_tests {
    use super::*;
    #[test]
    fn stop_wakes_and_joins_the_same_unreleased_worker_without_running_it() {
        for stop_before_wait in [false, true] {
            let control = SessionControl::new();
            let entered = Arc::new(AtomicBool::new(false));
            if stop_before_wait {
                control.cancel();
            }
            let observed = Arc::clone(&entered);
            let handle = retained_thread(Uuid::new_v4(), control.clone(), move || {
                observed.store(true, Ordering::Release);
            })
            .unwrap();
            let mut worker = NativeBrokerWorker {
                handle: Some(handle),
                control: control.clone(),
            };
            // Represents both negative Stop and failed final source validation;
            // neither can release a replacement thread or claim it has joined.
            BrokerStop(control).stop();
            assert!(worker.release().is_err());
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while !worker.finished() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(worker.finished());
            let joined = worker.take_finished_join().unwrap();
            assert!(worker.take_finished_join().is_err());
            assert_eq!(joined.outcome(), None);
            joined.join();
            assert_eq!(joined.outcome(), Some(true));
            assert!(!entered.load(Ordering::Acquire));
        }
    }
    #[test]
    fn sdk_join_owner_keeps_status_and_negative_stop_independent_of_tls_teardown() {
        struct Exit(
            std::sync::mpsc::SyncSender<()>,
            std::sync::mpsc::Receiver<()>,
        );
        impl Drop for Exit {
            fn drop(&mut self) {
                self.0.send(()).unwrap();
                self.1.recv_timeout(Duration::from_secs(5)).unwrap();
            }
        }
        thread_local! {static EXIT:std::cell::RefCell<Option<Exit>>=const{std::cell::RefCell::new(None)};}
        let control = SessionControl::new();
        let (entered, wait) = std::sync::mpsc::sync_channel(1);
        let (release, finish) = std::sync::mpsc::sync_channel(1);
        let handle = std::thread::spawn(move || {
            EXIT.with(|v| *v.borrow_mut() = Some(Exit(entered, finish)))
        });
        let mut worker = NativeBrokerWorker {
            handle: Some(handle),
            control: control.clone(),
        };
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !worker.finished() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        let original = worker.take_finished_join().unwrap();
        let retained = Arc::clone(&original);
        let observer = std::thread::spawn(move || retained.join());
        assert_eq!(original.outcome(), None);
        assert!(worker.take_finished_join().is_err());
        BrokerStop(control).stop();
        assert_eq!(original.outcome(), None);
        release.send(()).unwrap();
        observer.join().unwrap();
        assert_eq!(original.outcome(), Some(true));
        assert!(worker.handle.is_none());
    }
}
