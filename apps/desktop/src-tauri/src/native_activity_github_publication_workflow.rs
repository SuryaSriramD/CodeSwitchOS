//! Retained native content-review, approval and exact publication custody.
//! No IPC field or stored record can populate the native runtime qualification.
use super::{resources::Resources, *};
use crate::DesktopRuntime;
use codeswitch_orchestrator::{
    external_connections::publication_workflow::{
        NativePublicationCustody, NativePublicationDispatch, NativePublicationWorker,
        NativePublicationWorkflow, PublicationApprovalPreview, PublicationHttpOwner,
        PublicationHttpRoute, PublicationStop, PublicationWorkflowView,
        QualifiedPublicationRuntime,
    },
    integration_check_evidence::NativeCheckEvidenceRef,
};
use codeswitch_workspace::VolumeCancellation;
use serde::{Deserialize, Serialize};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Weak,
    },
    task::{Context, Poll, Waker},
    thread::JoinHandle,
};
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Selection {
    grant: Uuid,
    preview: Uuid,
    check: NativeCheckEvidenceRef,
}
#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Phase {
    Preparing,
    Review,
    Approving,
    Approved,
    QualificationRequired,
    Ready,
    Running,
    Stopped,
    RecoveryRequired,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct View {
    original: Uuid,
    project: Uuid,
    grant: Uuid,
    preview_original: Uuid,
    phase: Phase,
    stopped: bool,
    approval: Option<PublicationApprovalPreview>,
    outcome: Option<PublicationWorkflowView>,
    action: Option<ActionView>,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ActionView {
    original: Uuid,
    reconciliation: bool,
    started: bool,
    joined: bool,
    outcome: Option<PublicationWorkflowView>,
}
#[derive(Clone)]
pub(crate) struct Control {
    stopped: Arc<AtomicBool>,
    transport: Arc<Mutex<Option<PublicationStop>>>,
}
impl Control {
    fn new() -> Self {
        Self {
            stopped: Arc::new(AtomicBool::new(false)),
            transport: Arc::new(Mutex::new(None)),
        }
    }
    fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        if let Some(control) = &*self.transport.lock().unwrap_or_else(|p| p.into_inner()) {
            control.stop();
        }
    }
    fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }
    fn volume(&self) -> VolumeCancellation {
        VolumeCancellation::from_shared_flag(Arc::clone(&self.stopped))
    }
}
struct Owner {
    workflow: Option<NativePublicationWorkflow>,
    transport: Option<Arc<PublicationHttpOwner>>,
    // Native-only exact runtime custody. There is deliberately no accepting
    // constructor, renderer setter, history restore or positive fixture here.
    qualification: Option<QualifiedPublicationRuntime>,
}
#[derive(Default)]
struct Slot {
    attempted: bool,
    handle: Option<JoinHandle<Result<Outcome>>>,
    observer: Option<tauri::async_runtime::JoinHandle<()>>,
    native_joined: bool,
    joining: bool,
    joined: bool,
    pending: Option<Result<Outcome>>,
}
#[derive(Default)]
struct Workers {
    prepare: Slot,
    approve: Slot,
    activate: Slot,
    observe: Slot,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Prepare,
    Approve,
    Activate,
    Observe,
}
impl Workers {
    fn slot(&mut self, stage: Stage) -> &mut Slot {
        match stage {
            Stage::Prepare => &mut self.prepare,
            Stage::Approve => &mut self.approve,
            Stage::Activate => &mut self.activate,
            Stage::Observe => &mut self.observe,
        }
    }
}
enum Outcome {
    Review(PublicationApprovalPreview),
    Approved(PublicationWorkflowView),
    Ready,
    Observed(PublicationWorkflowView),
    QualificationRequired,
}
struct Action {
    worker: NativePublicationWorker,
    reconciliation: bool,
    started: bool,
    outcome: Option<PublicationWorkflowView>,
}
impl Action {
    fn view(&self) -> ActionView {
        ActionView {
            original: self.worker.original(),
            reconciliation: self.reconciliation,
            started: self.started,
            joined: self.worker.joined(),
            outcome: self.outcome.clone(),
        }
    }
}
pub(crate) struct Task {
    activity: Weak<NativeActivity>,
    runtime: Weak<Mutex<DesktopRuntime>>,
    resources: Arc<Resources>,
    grant: Arc<github_publication_grant::Task>,
    original: Uuid,
    project: Uuid,
    generation: u64,
    selection: Selection,
    control: Control,
    owner: Mutex<Owner>,
    workers: Mutex<Workers>,
    view: Mutex<View>,
    action: Mutex<Option<Action>>,
    #[cfg(test)]
    before_work: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}
pub(crate) fn prepare(activity: &Arc<NativeActivity>, selection: Selection) -> Result<View> {
    let task = retain(activity, selection)?;
    task.start(Stage::Prepare, None)?;
    task.view()
}
fn retain(activity: &Arc<NativeActivity>, selection: Selection) -> Result<Arc<Task>> {
    if selection.grant.is_nil() || selection.preview.is_nil() || selection.check.project_id.is_nil()
    {
        return Err(UNAVAILABLE.into());
    }
    let original = Uuid::new_v4();
    let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
    if inner.capture.is_some()
        || inner.entries.len() >= LIMIT
        || inner.github_publication_workflow_tasks.len() >= 8
    {
        return Err(UNAVAILABLE.into());
    }
    // Repeating preparation after a lost reply finds the exact retained source
    // selection; it cannot allocate another approval or inference request.
    if let Some(task) = inner.github_publication_workflow_tasks.values().find(|t| {
        t.selection.grant == selection.grant
            && t.selection.preview == selection.preview
            && t.selection.check == selection.check
    }) {
        return Ok(Arc::clone(task));
    }
    let grant = inner
        .github_publication_grant_tasks
        .get(&selection.grant)
        .cloned()
        .ok_or(UNAVAILABLE)?;
    let (project, runtime, resources) = grant.workflow_resources(original)?;
    if selection.check.project_id != project {
        return Err(UNAVAILABLE.into());
    }
    let generation = next(&mut inner)?;
    let control = Control::new();
    let view = View {
        original,
        project,
        grant: selection.grant,
        preview_original: selection.preview,
        phase: Phase::Preparing,
        stopped: false,
        approval: None,
        outcome: None,
        action: None,
    };
    let task = Arc::new(Task {
        activity: Arc::downgrade(activity),
        runtime,
        resources: Arc::clone(&resources),
        grant,
        original,
        project,
        generation,
        selection,
        control: control.clone(),
        owner: Mutex::new(Owner {
            workflow: None,
            transport: None,
            qualification: None,
        }),
        workers: Mutex::new(Workers::default()),
        view: Mutex::new(view),
        action: Mutex::new(None),
        #[cfg(test)]
        before_work: Mutex::new(None),
    });
    inner.entries.insert(
        (Family::GithubPublicationWorkflow, original),
        Entry {
            family: Family::GithubPublicationWorkflow,
            original,
            generation,
            state: State::Held,
            attempted: true,
        },
    );
    inner
        .resources
        .insert((Family::GithubPublicationWorkflow, original), resources);
    inner
        .github_publication_workflow_tasks
        .insert(original, Arc::clone(&task));
    activity
        .github_publication_workflow_controls
        .lock()
        .map_err(|_| UNAVAILABLE)?
        .insert(original, control);
    drop(inner);
    Ok(task)
}
fn task(activity: &Arc<NativeActivity>, original: Uuid) -> Result<Arc<Task>> {
    activity
        .inner
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .github_publication_workflow_tasks
        .get(&original)
        .cloned()
        .ok_or_else(|| UNAVAILABLE.into())
}
pub(crate) fn status(activity: &Arc<NativeActivity>, original: Uuid) -> Result<View> {
    let task = task(activity, original)?;
    task.advance();
    task.view()
}
pub(crate) fn list(activity: &Arc<NativeActivity>) -> Result<Vec<View>> {
    let tasks = activity
        .inner
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .github_publication_workflow_tasks
        .values()
        .cloned()
        .collect::<Vec<_>>();
    tasks
        .iter()
        .map(|t| {
            t.advance();
            t.view()
        })
        .collect()
}
pub(crate) fn stop(activity: &NativeActivity, original: Uuid) -> Result<()> {
    let control = activity
        .github_publication_workflow_controls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&original)
        .cloned()
        .ok_or(UNAVAILABLE)?;
    control.stop();
    Ok(())
}
pub(crate) fn approve(
    activity: &Arc<NativeActivity>,
    original: Uuid,
    digest: String,
) -> Result<View> {
    if digest.len() != 64 {
        return Err(UNAVAILABLE.into());
    }
    let task = task(activity, original)?;
    task.advance();
    task.start(Stage::Approve, Some(digest))?;
    task.view()
}
pub(crate) fn activate(activity: &Arc<NativeActivity>, original: Uuid) -> Result<View> {
    let task = task(activity, original)?;
    task.advance();
    task.start(Stage::Activate, None)?;
    task.view()
}
pub(crate) fn prepare_action(
    activity: &Arc<NativeActivity>,
    original: Uuid,
    after: Option<Uuid>,
    reconciliation: bool,
) -> Result<View> {
    let task = task(activity, original)?;
    task.advance();
    let runtime = task.runtime.upgrade().ok_or(UNAVAILABLE)?;
    let runtime = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
    let owner = task.owner.try_lock().map_err(|_| UNAVAILABLE)?;
    let mut action = task.action.try_lock().map_err(|_| UNAVAILABLE)?;
    if let Some(current) = &*action {
        if after != Some(current.worker.original()) {
            drop(action);
            drop(owner);
            return task.view();
        }
        if current.outcome.is_none() || !current.worker.joined() {
            return Err(UNAVAILABLE.into());
        }
    } else if after.is_some() {
        return Err(UNAVAILABLE.into());
    }
    let mut workers = task.workers.try_lock().map_err(|_| UNAVAILABLE)?;
    // Completed outcome publication requires the original join observer Future
    // to have returned; no pending observer is discarded by stage replacement.
    if workers.observe.observer.is_some() {
        return Err(UNAVAILABLE.into());
    }
    let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
    task.validate(&runtime, &inner)?;
    let transport = owner.transport.as_ref().ok_or(UNAVAILABLE)?;
    let custody: Arc<dyn NativePublicationCustody> = task.clone();
    let worker = transport
        .retain_worker(
            if reconciliation {
                PublicationHttpRoute::InspectOriginal
            } else {
                PublicationHttpRoute::SubmitNext
            },
            custody,
        )
        .map_err(|_| UNAVAILABLE)?;
    *action = Some(Action {
        worker,
        reconciliation,
        started: false,
        outcome: None,
    });
    workers.observe = Slot::default();
    drop(workers);
    drop(inner);
    drop(action);
    drop(owner);
    task.view()
}
pub(crate) fn submit_action(
    activity: &Arc<NativeActivity>,
    original: Uuid,
    action_original: Uuid,
) -> Result<View> {
    let task = task(activity, original)?;
    {
        let mut held = task.action.try_lock().map_err(|_| UNAVAILABLE)?;
        let action = held.as_mut().ok_or(UNAVAILABLE)?;
        if action.worker.original() != action_original {
            return Err(UNAVAILABLE.into());
        }
        if !action.started {
            action.started = true;
            action.worker.release_original().map_err(|_| UNAVAILABLE)?;
            task.view.lock().map_err(|_| UNAVAILABLE)?.phase = Phase::Running;
        }
    }
    task.view()
}
impl Task {
    fn view(&self) -> Result<View> {
        let mut view = self.view.try_lock().map_err(|_| UNAVAILABLE)?.clone();
        view.stopped = self.control.stopped();
        if view.stopped {
            view.phase = Phase::Stopped;
            view.approval = None;
        }
        view.action = self
            .action
            .try_lock()
            .map_err(|_| UNAVAILABLE)?
            .as_ref()
            .map(Action::view);
        Ok(view)
    }
    fn exact(&self, inner: &Inner) -> Result<()> {
        if inner.capture.is_some()
            || !inner
                .github_publication_workflow_tasks
                .get(&self.original)
                .is_some_and(|t| std::ptr::eq(t.as_ref(), self))
            || !inner
                .entries
                .get(&(Family::GithubPublicationWorkflow, self.original))
                .is_some_and(|e| {
                    e.generation == self.generation && e.attempted && e.state == State::Held
                })
            || !inner
                .resources
                .get(&(Family::GithubPublicationWorkflow, self.original))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn validate_resources(&self, runtime: &DesktopRuntime, inner: &Inner) -> Result<()> {
        self.exact(inner)?;
        if self.selection.check.project_id != self.project {
            return Err(UNAVAILABLE.into());
        }
        if !Arc::ptr_eq(self.resources.service(), &runtime.service)
            || !Arc::ptr_eq(self.resources.session(), &runtime.execution_session)
            || !Arc::ptr_eq(self.resources.blobs(), &runtime.blobs)
        {
            return Err(UNAVAILABLE.into());
        }
        runtime_inspection::same_leases(
            self.resources.application_lock(),
            &runtime._application_lock,
        )
    }
    fn validate(&self, runtime: &DesktopRuntime, inner: &Inner) -> Result<()> {
        if self.control.stopped() {
            return Err(UNAVAILABLE.into());
        }
        self.validate_resources(runtime, inner)?;
        self.grant.validate_publication_sources(runtime, inner)
    }
    fn start(self: &Arc<Self>, stage: Stage, digest: Option<String>) -> Result<()> {
        let mut workers = self.workers.try_lock().map_err(|_| UNAVAILABLE)?;
        let slot = workers.slot(stage);
        if slot.attempted {
            return Ok(());
        }
        let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.exact(&inner)?;
        if stage != Stage::Observe && self.control.stopped() {
            return Err(UNAVAILABLE.into());
        }
        let phase = self.view.try_lock().map_err(|_| UNAVAILABLE)?.phase;
        if (stage == Stage::Approve && phase != Phase::Review)
            || (stage == Stage::Activate && phase != Phase::Approved)
        {
            return Err(UNAVAILABLE.into());
        }
        slot.attempted = true;
        let (release, wait) = std::sync::mpsc::sync_channel(1);
        let original = Arc::clone(self);
        let handle = std::thread::Builder::new()
            .name(format!("codeswitch-publication-workflow-{}", self.original))
            .spawn(move || {
                wait.recv().map_err(|_| UNAVAILABLE)?;
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    original.perform(stage, digest)
                }))
                .unwrap_or_else(|_| Err(UNAVAILABLE.into()))
            })
            .map_err(|_| UNAVAILABLE)?;
        slot.handle = Some(handle);
        let (observe, observe_wait) = std::sync::mpsc::sync_channel(1);
        let original = Arc::downgrade(self);
        let observer = tauri::async_runtime::spawn_blocking(move || {
            if observe_wait.recv().is_ok() {
                if let Some(original) = original.upgrade() {
                    original.join_original(stage);
                }
            }
        });
        // Both actual handles belong to this original before either thread is
        // released. Status never joins a thread, including this observer.
        slot.observer = Some(observer);
        observe.try_send(()).map_err(|_| UNAVAILABLE)?;
        if stage == Stage::Approve {
            self.view.lock().map_err(|_| UNAVAILABLE)?.phase = Phase::Approving;
        }
        release.try_send(()).map_err(|_| UNAVAILABLE)?;
        Ok(())
    }
    fn join_original(&self, stage: Stage) {
        let handle = {
            let mut workers = self.workers.lock().unwrap_or_else(|p| p.into_inner());
            let slot = workers.slot(stage);
            if slot.joining || slot.joined {
                return;
            }
            let Some(handle) = slot.handle.take() else {
                return;
            };
            slot.joining = true;
            handle
        };
        // TLS destructors can run after is_finished becomes true. Joining is
        // confined to this retained observer with no task/source/ledger locks.
        let result = handle.join().unwrap_or_else(|_| Err(UNAVAILABLE.into()));
        let mut workers = self.workers.lock().unwrap_or_else(|p| p.into_inner());
        let slot = workers.slot(stage);
        slot.pending = Some(result);
        slot.native_joined = true;
        slot.joining = false;
        // Actual observer task completion is observed separately by Future
        // polling. Its result alone cannot release the original native owner.
    }
    fn perform(&self, stage: Stage, digest: Option<String>) -> Result<Outcome> {
        #[cfg(test)]
        {
            let before = self.before_work.lock().unwrap().take();
            if let Some(before) = before {
                before();
            }
        }
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let runtime = runtime.lock().map_err(|_| UNAVAILABLE)?;
        let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
        {
            let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
            if stage == Stage::Observe {
                self.validate_resources(&runtime, &inner)?;
            } else {
                self.validate(&runtime, &inner)?;
            }
        }
        let mut owner = self.owner.lock().map_err(|_| UNAVAILABLE)?;
        match stage {
            Stage::Prepare => {
                if owner.workflow.is_some() {
                    return Err(UNAVAILABLE.into());
                }
                let workflow = self.grant.prepare_publication_workflow(
                    &activity,
                    &runtime,
                    self.selection.preview,
                    self.selection.check.clone(),
                    self.control.volume(),
                )?;
                let preview = workflow.preview();
                owner.workflow = Some(workflow);
                Ok(Outcome::Review(preview))
            }
            Stage::Approve => {
                let submission = owner
                    .workflow
                    .as_mut()
                    .ok_or(UNAVAILABLE)?
                    .prepare_approval(digest.as_deref().ok_or(UNAVAILABLE)?)
                    .map_err(|_| UNAVAILABLE)?;
                let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
                self.validate(&runtime, &inner)?;
                submission
                    .commit()
                    .map(Outcome::Approved)
                    .map_err(|_| UNAVAILABLE.into())
            }
            Stage::Activate => {
                let Some(qualification) = owner.qualification.take() else {
                    return Ok(Outcome::QualificationRequired);
                };
                let workflow = owner.workflow.as_mut().ok_or(UNAVAILABLE)?;
                workflow.arm(qualification).map_err(|_| UNAVAILABLE)?;
                let transport = self
                    .grant
                    .retain_publication_transport(owner.workflow.take().ok_or(UNAVAILABLE)?)?;
                let control = transport.stop_control();
                *self.control.transport.lock().map_err(|_| UNAVAILABLE)? = Some(control.clone());
                if self.control.stopped() {
                    control.stop();
                }
                // Retain the original credential/transport owner before any
                // later fallible desktop validation can lose its custody.
                owner.transport = Some(transport);
                let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
                self.validate(&runtime, &inner)?;
                Ok(Outcome::Ready)
            }
            Stage::Observe => {
                let mut action = self.action.lock().map_err(|_| UNAVAILABLE)?;
                let action = action.as_mut().ok_or(UNAVAILABLE)?;
                let result = action
                    .worker
                    .join_and_publish()
                    .map_err(|_| UNAVAILABLE)?
                    .ok_or(UNAVAILABLE)?;
                let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
                self.validate_resources(&runtime, &inner)?;
                action.outcome = Some(result.clone());
                Ok(Outcome::Observed(result))
            }
        }
    }
    fn advance(self: &Arc<Self>) {
        let Ok(mut workers) = self.workers.try_lock() else {
            return;
        };
        for stage in [
            Stage::Prepare,
            Stage::Approve,
            Stage::Activate,
            Stage::Observe,
        ] {
            let slot = workers.slot(stage);
            if slot
                .observer
                .as_ref()
                .is_some_and(|handle| handle.inner().is_finished())
            {
                let mut cx = Context::from_waker(Waker::noop());
                if let Some(observer) = slot.observer.as_mut() {
                    if let Poll::Ready(result) = Pin::new(observer).poll(&mut cx) {
                        slot.observer = None;
                        slot.joined = result.is_ok() && slot.native_joined;
                        if !slot.joined {
                            slot.pending = Some(Err(UNAVAILABLE.into()));
                        }
                    }
                }
            }
        }
        let Some(activity) = self.activity.upgrade() else {
            return;
        };
        let Some(runtime) = self.runtime.upgrade() else {
            return;
        };
        let Ok(runtime) = runtime.try_lock() else {
            return;
        };
        let Ok(inner) = activity.inner.try_lock() else {
            return;
        };
        if self.validate_resources(&runtime, &inner).is_err() {
            return;
        }
        let Ok(mut view) = self.view.try_lock() else {
            return;
        };
        for stage in [
            Stage::Prepare,
            Stage::Approve,
            Stage::Activate,
            Stage::Observe,
        ] {
            let slot = workers.slot(stage);
            if slot.observer.is_some()
                || (slot.pending.as_ref().is_some_and(Result::is_ok) && !slot.joined)
            {
                continue;
            }
            if let Some(result) = slot.pending.take() {
                match result {
                    Ok(Outcome::Review(preview)) => {
                        if !self.control.stopped() {
                            view.approval = Some(preview);
                            view.phase = Phase::Review;
                        }
                    }
                    Ok(Outcome::Approved(result)) => {
                        view.outcome = Some(result);
                        if !self.control.stopped() {
                            view.phase = Phase::Approved;
                        }
                    }
                    Ok(Outcome::Ready) => {
                        if !self.control.stopped() {
                            view.phase = Phase::Ready;
                        }
                    }
                    Ok(Outcome::Observed(result)) => {
                        view.outcome = Some(result);
                        if !self.control.stopped() {
                            view.phase = Phase::Ready;
                        }
                    }
                    Ok(Outcome::QualificationRequired) => {
                        if !self.control.stopped() {
                            view.phase = Phase::QualificationRequired;
                        }
                    }
                    Err(_) => {
                        if !self.control.stopped() {
                            view.phase = Phase::RecoveryRequired;
                        }
                    }
                }
            }
        }
        drop(view);
        drop(inner);
        drop(runtime);
        let observe = !workers.observe.attempted
            && self
                .action
                .try_lock()
                .ok()
                .is_some_and(|a| a.as_ref().is_some_and(|a| a.worker.is_finished()));
        drop(workers);
        if observe {
            let _ = self.start(Stage::Observe, None);
        }
    }
}
impl NativePublicationCustody for Task {
    fn handoff(
        &self,
        dispatch: &mut NativePublicationDispatch,
    ) -> codeswitch_orchestrator::Result<()> {
        let mut native = || -> Result<()> {
            let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
            let runtime = runtime.lock().map_err(|_| UNAVAILABLE)?;
            // Bind the dispatch to this exact retained native action and owner,
            // before Store admission. Polling reads use try_lock and cannot make
            // an ordinary transient status read abort the original submission.
            let owner = self.owner.lock().map_err(|_| UNAVAILABLE)?;
            let action = self.action.lock().map_err(|_| UNAVAILABLE)?;
            let current = action.as_ref().ok_or(UNAVAILABLE)?;
            if current.worker.original() != dispatch.original()
                || !current.started
                || !dispatch.belongs_to(owner.transport.as_ref().ok_or(UNAVAILABLE)?.as_ref())
            {
                return Err(UNAVAILABLE.into());
            }
            // Runtime → desktop owner/action → native workflow/slot → Store →
            // activity.try_lock. Independent Stop acquires none of these locks.
            let submission = dispatch.prepare().map_err(|_| UNAVAILABLE)?;
            let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
            let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
            self.validate(&runtime, &inner)?;
            submission.handoff().map_err(|_| UNAVAILABLE.into())
        };
        native().map_err(|_| codeswitch_orchestrator::Error::Permission(UNAVAILABLE.into()))
    }
}

#[cfg(test)]
#[path = "native_activity_github_publication_workflow_tests.rs"]
mod tests;
