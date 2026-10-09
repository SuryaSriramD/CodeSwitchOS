//! Scoped workspace ownership. Only display metadata and bounded controls cross threads.
//! The background owner retains the application lock and all real workspace borrows.
use crate::DesktopRuntime;
#[cfg(test)]
use std::fs::File;
#[path = "workspace_dependencies.rs"]
pub(crate) mod dependencies;
use codeswitch_orchestrator::{
    execution::CoreSession,
    managed_workspace::ManagedWorkspaceExecution,
    service::CoordinatorService,
    workspace_jobs::{
        PrepareAssignmentWorkspaceRequest, WorkspaceCreationOutcome, WorkspacePreparationStatus,
        WorkspacePreparationView,
    },
};
use codeswitch_storage::BlobStore;
use codeswitch_workspace::{VolumeCancellation, VolumeOperationOptions};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    panic::{catch_unwind, AssertUnwindSafe},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
        Arc, Mutex, Weak,
    },
    thread,
    time::{Duration, Instant},
};

const MAX_JOBS: usize = 64;
const MAX_CANCEL_COMMANDS: usize = 16;
const POLL: Duration = Duration::from_millis(20);
const AUTHORITY_POLL: Duration = Duration::from_millis(500);
const UNAVAILABLE: &str = "Workspace ownership is unavailable. Refresh saved recovery status.";
const RECONCILE: &str = "Workspace ownership ended without a complete result. Inspect saved recovery before continuing.";
const STALE: &str = "The workspace control changed. Refresh before trying again.";

/// Trusted Rust callers only. A renderer cannot provide this closure, its native
/// profile or an execution permit. Each task must obtain fresh admission itself.
#[allow(dead_code)] // The production native dispatch endpoint remains gated.
pub(crate) type WorkspaceTask = Box<
    dyn for<'workspace> FnOnce(
            &ManagedWorkspaceExecution<'workspace>,
            Arc<AtomicBool>,
        ) -> codeswitch_orchestrator::Result<()>
        + Send
        + 'static,
>;
pub(crate) type ControlledWorkspaceTask = Box<
    dyn for<'workspace> FnOnce(
            &ManagedWorkspaceExecution<'workspace>,
            Arc<AtomicBool>,
            VolumeCancellation,
        ) -> codeswitch_orchestrator::Result<()>
        + Send
        + 'static,
>;

/// Trusted worker callback: the optional control exists only inside an original
/// dependency owner. No live turn or borrowed workspace crosses the task channel.
pub(crate) type WorkerWorkspaceTask = Box<
    dyn for<'workspace, 'session> FnOnce(
            &ManagedWorkspaceExecution<'workspace>,
            Arc<AtomicBool>,
            Option<&dependencies::DependencySessionControl<'session>>,
        ) -> codeswitch_orchestrator::Result<()>
        + Send
        + 'static,
>;
enum QueuedWorkspaceTask {
    Ordinary(ControlledWorkspaceTask),
    Worker(WorkerWorkspaceTask),
}
impl QueuedWorkspaceTask {
    fn retained_worker(&self) -> bool {
        matches!(self, Self::Worker(_))
    }
    fn cancellation(&self, controls: &Controls) -> Arc<AtomicBool> {
        Arc::clone(if self.retained_worker() {
            &controls.attempt
        } else {
            &controls.turn
        })
    }
    fn run(
        self,
        workspace: &ManagedWorkspaceExecution<'_>,
        cancellation: Arc<AtomicBool>,
        helper: VolumeCancellation,
        session: Option<&dependencies::DependencySessionControl<'_>>,
    ) -> codeswitch_orchestrator::Result<()> {
        match self {
            Self::Ordinary(task) => task(workspace, cancellation, helper),
            Self::Worker(task) => task(workspace, cancellation, session),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum WorkspaceOwnerPhase {
    Preparing,
    Ready,
    TaskQueued,
    Running,
    CancellationRequested,
    Ended,
    ReconciliationRequired,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkspaceExecutorView {
    /// Registry/control revision, distinct from the durable job revision.
    pub revision: u64,
    pub job: WorkspacePreparationView,
    pub phase: WorkspaceOwnerPhase,
    pub live: bool,
    pub cancellation_requested: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WorkspaceCancelInput {
    pub job_id: String,
    pub expected_revision: u64,
    pub command_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkspaceCancelReceipt {
    pub request: WorkspaceCancelInput,
    pub state: WorkspaceCancelState,
    /// An acknowledgment of the control request, never stopped-process proof.
    pub cancellation_requested: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum WorkspaceCancelState {
    Requested,
    AlreadyEnded,
    ReconciliationRequired,
}

#[derive(Clone, Default)]
pub(crate) struct Controls(Arc<ControlState>);
#[derive(Default)]
pub(crate) struct ControlState {
    helper: VolumeCancellation,
    pub(crate) turn: Arc<AtomicBool>,
    attempt: Arc<AtomicBool>,
}
impl std::ops::Deref for Controls {
    type Target = ControlState;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl Controls {
    pub(crate) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    pub(crate) fn cancel(&self) {
        self.turn.store(true, Ordering::Release);
        self.attempt.store(true, Ordering::Release);
        self.helper.cancel();
    }
}

struct Entry {
    view: WorkspaceExecutorView,
    controls: Option<Controls>,
    sender: Option<SyncSender<QueuedWorkspaceTask>>,
    cancel_commands: BTreeMap<String, WorkspaceCancelReceipt>,
    /// Restoring a newly journaled Pending record must not steal its first
    /// explicit launch. Once reserved, an owner is never implicitly recreated.
    launch_started: bool,
    queued_at_revision: Option<u64>,
    dependency: Option<dependencies::DependencyEntry>,
    task: Option<Weak<crate::native_activity::workspace_task::Task>>,
}

#[derive(Default)]
pub(crate) struct WorkspaceExecutor {
    activity: Weak<crate::native_activity::NativeActivity>,
    entries: Mutex<BTreeMap<String, Entry>>,
    dependency_change: Mutex<Option<dependencies::DependencyChange>>,
    dependency_lane: Mutex<()>,
}

struct Inputs {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    blobs: Arc<BlobStore>,
    root: PathBuf,
    // Sealed leases retain both original base and selected-store ownership.
    _application_lock: crate::application_lock::ApplicationLockLease,
}
impl Inputs {
    fn capture(runtime: &Arc<Mutex<DesktopRuntime>>) -> Result<Self, String> {
        let runtime = runtime.lock().map_err(|_| UNAVAILABLE)?;
        Ok(Self {
            service: Arc::clone(&runtime.service),
            session: Arc::clone(&runtime.execution_session),
            blobs: Arc::clone(&runtime.blobs),
            root: runtime.workspace_root.clone(),
            _application_lock: runtime
                ._application_lock
                .try_clone()
                .map_err(|_| UNAVAILABLE)?,
        })
    }
}

impl WorkspaceExecutor {
    pub(crate) fn belongs_to_activity(
        &self,
        owner: &Arc<crate::native_activity::NativeActivity>,
    ) -> bool {
        self.activity.ptr_eq(&Arc::downgrade(owner))
    }
    pub(crate) fn with_activity(
        activity: &Arc<crate::native_activity::NativeActivity>,
    ) -> Arc<Self> {
        Arc::new(Self {
            activity: Arc::downgrade(activity),
            ..Self::default()
        })
    }
    #[cfg(test)]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Call from the desktop's blocking pool. Only bounded journaling happens
    /// before this returns; archive/Keychain/native work runs on the owner thread.
    pub fn start(
        self: &Arc<Self>,
        runtime: Arc<Mutex<DesktopRuntime>>,
        request: PrepareAssignmentWorkspaceRequest,
    ) -> Result<WorkspaceExecutorView, String> {
        let (mut activity, resources, inputs) = self.original_inputs(&runtime, &request)?;
        activity.begin()?;
        let outcome = inputs.service.create_original_assignment_workspace(&inputs.session, &request, &inputs.root)
            .map_err(|_| "Workspace preparation could not be journaled. Refresh the approved assignment and baseline.".to_string())?;
        let original = match outcome {
            WorkspaceCreationOutcome::Historical(job) => {
                activity.scope_returned()?;
                self.merge_history(vec![*job.clone()])?;
                return self.get(&job.job_id.to_string());
            }
            WorkspaceCreationOutcome::Original(original) => original,
        };
        let service = Arc::clone(&inputs.service);
        let session = Arc::clone(&inputs.session);
        let root = inputs.root.clone();
        let job = original.view().clone();
        original
            .consume_for_launch(&service, &session, &request, &root, |_| {
                self.launch_original(
                    activity,
                    resources,
                    job,
                    None,
                    move |owner, id, controls, receiver| {
                        // Explicitly move the lock into this scope: Rust's precise closure
                        // capture must not leave an otherwise-unused field in the caller.
                        let _application_lock = inputs._application_lock;
                        let options = VolumeOperationOptions {
                            cancellation: controls.helper.clone(),
                            ..VolumeOperationOptions::default()
                        };
                        let jobs = inputs.service.assignment_workspaces();
                        let job_id = id.parse().map_err(|_| UNAVAILABLE.to_string())?;
                        let result = jobs.with_prepared(
                            &inputs.session,
                            job_id,
                            &inputs.blobs,
                            &options,
                            |execution| {
                                let prepared = jobs.get(&inputs.session, job_id)?;
                                owner
                                    .publish_job(&id, prepared)
                                    .map_err(codeswitch_orchestrator::Error::InvalidState)?;
                                owner
                                    .scoped_task(&id, execution, &controls, receiver, || {
                                        jobs.validate_owner(&inputs.session, job_id)
                                    })
                                    .map_err(codeswitch_orchestrator::Error::InvalidState)
                            },
                        );
                        // A failed/panicked stage can leave durable recovery facts. Refresh
                        // them without ever replaying its helper or recreating the handle.
                        if let Ok(saved) = jobs.get(&inputs.session, job_id) {
                            let _ = owner.publish_job(&id, saved);
                        }
                        result.map(|_| ()).map_err(|_| RECONCILE.to_string())
                    },
                )
                .map_err(codeswitch_orchestrator::Error::InvalidState)
            })
            .map_err(|_| RECONCILE.to_string())
    }

    fn original_inputs(
        &self,
        runtime: &Arc<Mutex<DesktopRuntime>>,
        request: &PrepareAssignmentWorkspaceRequest,
    ) -> Result<
        (
            crate::native_activity::Ticket,
            Arc<crate::native_activity::resources::Resources>,
            Inputs,
        ),
        String,
    > {
        let owner = self.activity.upgrade().ok_or(UNAVAILABLE)?;
        let mut ticket = owner.admit(
            crate::native_activity::Family::WorkspacePreparation,
            uuid::Uuid::new_v4(),
        )?;
        let runtime = runtime.lock().map_err(|_| UNAVAILABLE)?;
        let resources = ticket.bind_original(
            &runtime.service,
            &runtime.execution_session,
            &runtime.blobs,
            &runtime._application_lock,
            crate::native_activity::resources::Scope::workspace(request)?,
        )?;
        let inputs = Inputs {
            service: Arc::clone(&runtime.service),
            session: Arc::clone(&runtime.execution_session),
            blobs: Arc::clone(&runtime.blobs),
            root: runtime.workspace_root.clone(),
            _application_lock: runtime
                ._application_lock
                .try_clone()
                .map_err(|_| UNAVAILABLE)?,
        };
        Ok((ticket, resources, inputs))
    }

    /// Metadata refresh/restore only. Run outside the UI thread; this starts no
    /// helper, mount, archive authentication, task or callback after restart.
    pub fn restore(
        &self,
        runtime: Arc<Mutex<DesktopRuntime>>,
    ) -> Result<Vec<WorkspaceExecutorView>, String> {
        let inputs = Inputs::capture(&runtime)?;
        let jobs = inputs
            .service
            .assignment_workspaces()
            .list(&inputs.session)
            .map_err(|_| UNAVAILABLE)?;
        self.merge_history(jobs)?;
        self.status()
    }

    /// No runtime lock or database/native IO is needed for controls and status.
    pub fn status(&self) -> Result<Vec<WorkspaceExecutorView>, String> {
        Ok(self
            .entries
            .lock()
            .map_err(|_| UNAVAILABLE)?
            .values()
            .map(|entry| entry.view.clone())
            .collect())
    }

    pub fn cancel(&self, request: WorkspaceCancelInput) -> Result<WorkspaceCancelReceipt, String> {
        validate_command(&request.command_id)?;
        let mut entries = self.entries.lock().map_err(|_| UNAVAILABLE)?;
        let entry = entries.get_mut(&request.job_id).ok_or(UNAVAILABLE)?;
        if let Some(receipt) = entry.cancel_commands.get(&request.command_id) {
            return if receipt.request == request {
                Ok(receipt.clone())
            } else {
                Err(STALE.into())
            };
        }
        if entry.cancel_commands.len() >= MAX_CANCEL_COMMANDS {
            return Err(UNAVAILABLE.into());
        }
        let state = if !entry.view.live {
            // Informational only; no callback/owner can be recreated. This can
            // settle a lost IPC reply even if the caller's revision is old.
            if entry.view.phase == WorkspaceOwnerPhase::Ended {
                WorkspaceCancelState::AlreadyEnded
            } else {
                WorkspaceCancelState::ReconciliationRequired
            }
        } else {
            // Stop is monotonic for this immutable job/core identity. A phase
            // change after the last poll cannot prevent stopping the same owner.
            if request.expected_revision > entry.view.revision {
                return Err(STALE.into());
            }
            let controls = entry.controls.as_ref().ok_or(UNAVAILABLE)?;
            // These two atomic controls perform no native or filesystem IO.
            controls.cancel();
            entry.view.cancellation_requested = true;
            entry.view.phase = WorkspaceOwnerPhase::CancellationRequested;
            advance(&mut entry.view)?;
            WorkspaceCancelState::Requested
        };
        let receipt = WorkspaceCancelReceipt {
            request,
            state,
            cancellation_requested: state == WorkspaceCancelState::Requested,
        };
        entry
            .cancel_commands
            .insert(receipt.request.command_id.clone(), receipt.clone());
        Ok(receipt)
    }

    #[allow(dead_code)] // Core-only until the selected provider execution gate passes.
    pub fn submit(&self, job_id: &str, task: WorkspaceTask) -> Result<(), String> {
        self.submit_controlled(
            job_id,
            Box::new(move |workspace, turn, _helper| task(workspace, turn)),
        )
    }

    pub fn submit_controlled(
        &self,
        job_id: &str,
        task: ControlledWorkspaceTask,
    ) -> Result<(), String> {
        self.submit_queued(job_id, QueuedWorkspaceTask::Ordinary(task))
    }

    pub fn submit_worker(&self, job_id: &str, task: WorkerWorkspaceTask) -> Result<(), String> {
        self.submit_queued(job_id, QueuedWorkspaceTask::Worker(task))
    }

    fn submit_queued(&self, job_id: &str, task: QueuedWorkspaceTask) -> Result<(), String> {
        let (sender, queued_at_revision) = {
            let mut entries = self.entries.lock().map_err(|_| UNAVAILABLE)?;
            let entry = entries.get_mut(job_id).ok_or(UNAVAILABLE)?;
            if !entry.view.live
                || entry.view.cancellation_requested
                || entry.view.phase != WorkspaceOwnerPhase::Ready
            {
                return Err(UNAVAILABLE.into());
            }
            self.before_queue(entry)?;
            let sender = entry.sender.as_ref().ok_or(UNAVAILABLE)?.clone();
            entry.view.phase = WorkspaceOwnerPhase::TaskQueued;
            advance(&mut entry.view)?;
            entry.queued_at_revision = Some(entry.view.revision);
            (sender, entry.view.revision)
        };
        // Bounded, non-blocking. Even rejected closure destruction is outside
        // the status lock. There is at most one task during this fresh scope.
        match sender.try_send(task) {
            Ok(()) => Ok(()),
            Err(rejected) => {
                let update = self.failed_send(job_id, queued_at_revision);
                // The closure may own objects with nontrivial Drop behavior.
                // The update's mutex guard is gone before those objects drop.
                drop(rejected);
                update?;
                Err(UNAVAILABLE.into())
            }
        }
    }

    fn failed_send(&self, job_id: &str, queued_at_revision: u64) -> Result<(), String> {
        let mut entries = self.entries.lock().map_err(|_| UNAVAILABLE)?;
        let entry = entries.get_mut(job_id).ok_or(UNAVAILABLE)?;
        if entry.view.live
            && entry.view.phase == WorkspaceOwnerPhase::TaskQueued
            && entry.queued_at_revision == Some(queued_at_revision)
        {
            if let Some(controls) = &entry.controls {
                controls.cancel();
            }
            entry.view.cancellation_requested = true;
            entry.view.phase = WorkspaceOwnerPhase::CancellationRequested;
            entry.view.error = Some(RECONCILE.into());
            advance(&mut entry.view)?;
        }
        // A later cancellation, running transition or ended owner is retained.
        // Only the owner can report that the scope actually ended.
        Ok(())
    }

    fn scoped_task(
        &self,
        id: &str,
        execution: &ManagedWorkspaceExecution<'_>,
        controls: &Controls,
        receiver: Receiver<QueuedWorkspaceTask>,
        validate: impl Fn() -> codeswitch_orchestrator::Result<()>,
    ) -> Result<(), String> {
        validate().map_err(|_| RECONCILE.to_string())?;
        self.phase(id, WorkspaceOwnerPhase::Ready)?;
        let mut checked = Instant::now();
        loop {
            if controls.turn.load(Ordering::Acquire) {
                return Ok(());
            }
            match receiver.recv_timeout(POLL) {
                Ok(task) => {
                    if controls.turn.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    if validate().is_err() {
                        controls.cancel();
                        return Err(RECONCILE.into());
                    }
                    self.phase(id, WorkspaceOwnerPhase::Running)?;
                    if controls.turn.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    return task
                        .run(
                            execution,
                            Arc::clone(&controls.turn),
                            controls.helper.clone(),
                            None,
                        )
                        .map_err(|_| RECONCILE.to_string());
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err(RECONCILE.into()),
            }
            if checked.elapsed() >= AUTHORITY_POLL {
                if validate().is_err() {
                    controls.cancel();
                    return Err(RECONCILE.into());
                }
                checked = Instant::now();
            }
        }
    }

    #[cfg(test)]
    fn launch(
        self: &Arc<Self>,
        job: WorkspacePreparationView,
        operation: impl FnOnce(&Self, String, Controls, Receiver<QueuedWorkspaceTask>) -> Result<(), String>
            + Send
            + 'static,
    ) -> Result<WorkspaceExecutorView, String> {
        self.launch_kind(job, None, None, operation)
    }

    fn launch_original(
        self: &Arc<Self>,
        ticket: crate::native_activity::Ticket,
        resources: Arc<crate::native_activity::resources::Resources>,
        job: WorkspacePreparationView,
        dependency: Option<dependencies::DependencyEntry>,
        operation: impl FnOnce(&Self, String, Controls, Receiver<QueuedWorkspaceTask>) -> Result<(), String>
            + Send
            + 'static,
    ) -> Result<WorkspaceExecutorView, String> {
        self.launch_kind(job, dependency, Some((ticket, resources)), operation)
    }

    fn before_queue(&self, entry: &Entry) -> Result<(), String> {
        if let Some(task) = &entry.task {
            return task.upgrade().ok_or(UNAVAILABLE)?.before_queue();
        }
        #[cfg(test)]
        if self.activity.upgrade().is_none() {
            return Ok(());
        }
        Err(UNAVAILABLE.into())
    }

    fn launch_kind(
        self: &Arc<Self>,
        job: WorkspacePreparationView,
        dependency: Option<dependencies::DependencyEntry>,
        native: Option<(
            crate::native_activity::Ticket,
            Arc<crate::native_activity::resources::Resources>,
        )>,
        operation: impl FnOnce(&Self, String, Controls, Receiver<QueuedWorkspaceTask>) -> Result<(), String>
            + Send
            + 'static,
    ) -> Result<WorkspaceExecutorView, String> {
        let id = job.job_id.to_string();
        if job.status != WorkspacePreparationStatus::Pending || job.execution_eligible {
            return Err(RECONCILE.into());
        }
        let controls = Controls::default();
        let (sender, receiver) = mpsc::sync_channel(1);
        {
            let mut entries = self.entries.lock().map_err(|_| UNAVAILABLE)?;
            let revision = if let Some(old) = entries.get(&id) {
                if !same_job(&old.view.job, &job)? {
                    return Err(STALE.into());
                }
                if let (Some(old), Some(next)) = (&old.dependency, &dependency) {
                    if !dependencies::same(&old.request, &next.request)? {
                        return Err(STALE.into());
                    }
                }
                if old.launch_started
                    || old.view.live
                    || old.view.job.status != WorkspacePreparationStatus::Pending
                    || old.view.job.revision != job.revision
                    || !old.cancel_commands.is_empty()
                {
                    return Ok(old.view.clone());
                }
                // `start` just fetched this Pending result under the current
                // core. The existing entry is only a racing metadata refresh.
                old.view.revision.checked_add(1).ok_or(UNAVAILABLE)?
            } else {
                1
            };
            if !entries.contains_key(&id) && entries.len() >= MAX_JOBS {
                return Err(UNAVAILABLE.into());
            }
            entries.insert(
                id.clone(),
                Entry {
                    view: WorkspaceExecutorView {
                        revision,
                        job,
                        phase: WorkspaceOwnerPhase::Preparing,
                        live: true,
                        cancellation_requested: false,
                        error: None,
                    },
                    controls: Some(controls.clone()),
                    sender: Some(sender),
                    cancel_commands: BTreeMap::new(),
                    launch_started: true,
                    queued_at_revision: None,
                    dependency,
                    task: None,
                },
            );
        }
        if let Some((ticket, resources)) = native {
            let job = self.get(&id)?.job;
            let admission = match ticket.workspace_task(&resources, &job, self, &controls) {
                Ok(admission) => admission,
                Err(error) => {
                    self.finish(&id, true);
                    return Err(error);
                }
            };
            self.entries
                .lock()
                .map_err(|_| UNAVAILABLE)?
                .get_mut(&id)
                .ok_or(UNAVAILABLE)?
                .task = Some(Arc::downgrade(&admission.task()));
            let owner_id = id.clone();
            let scheduled = admission.spawn(move |run| {
                let result = catch_unwind(AssertUnwindSafe(|| {
                    operation(
                        &run.executor,
                        owner_id.clone(),
                        run.controls.clone(),
                        receiver,
                    )
                }));
                run.controls.cancel();
                run.executor
                    .finish(&owner_id, !matches!(result, Ok(Ok(()))));
                result.map_err(|_| RECONCILE.to_string())?
            });
            if scheduled.is_err() {
                self.finish(&id, true);
                return Err(RECONCILE.into());
            }
        } else {
            #[cfg(not(test))]
            return Err(UNAVAILABLE.into());
            #[cfg(test)]
            {
                // Legacy metadata/control fixture only; production always
                // consumes an original native create token and retained task.
                let owner = Arc::clone(self);
                let owner_id = id.clone();
                let cleanup = controls.clone();
                if thread::Builder::new()
                    .name("codeswitch-workspace-fixture".into())
                    .spawn(move || {
                        let result = catch_unwind(AssertUnwindSafe(|| {
                            operation(&owner, owner_id.clone(), controls, receiver)
                        }));
                        cleanup.cancel();
                        owner.finish(&owner_id, !matches!(result, Ok(Ok(()))));
                    })
                    .is_err()
                {
                    self.finish(&id, true);
                }
            }
        }
        self.get(&id)
    }

    fn get(&self, id: &str) -> Result<WorkspaceExecutorView, String> {
        self.entries
            .lock()
            .map_err(|_| UNAVAILABLE)?
            .get(id)
            .map(|entry| entry.view.clone())
            .ok_or_else(|| UNAVAILABLE.into())
    }

    fn phase(&self, id: &str, phase: WorkspaceOwnerPhase) -> Result<(), String> {
        let mut entries = self.entries.lock().map_err(|_| UNAVAILABLE)?;
        let entry = entries.get_mut(id).ok_or(UNAVAILABLE)?;
        if !entry.view.live {
            return Err(UNAVAILABLE.into());
        }
        if !entry.view.cancellation_requested {
            entry.view.phase = phase;
            advance(&mut entry.view)?;
        }
        Ok(())
    }

    fn publish_job(&self, id: &str, job: WorkspacePreparationView) -> Result<(), String> {
        let mut entries = self.entries.lock().map_err(|_| UNAVAILABLE)?;
        let entry = entries.get_mut(id).ok_or(UNAVAILABLE)?;
        if !same_job(&entry.view.job, &job)? {
            return Err(STALE.into());
        }
        if job.revision > entry.view.job.revision {
            entry.view.job = job;
            advance(&mut entry.view)?;
        }
        Ok(())
    }

    fn merge_history(&self, jobs: Vec<WorkspacePreparationView>) -> Result<(), String> {
        if jobs.len() > MAX_JOBS {
            return Err(UNAVAILABLE.into());
        }
        for job in jobs {
            let id = job.job_id.to_string();
            let mut entries = self.entries.lock().map_err(|_| UNAVAILABLE)?;
            if let Some(entry) = entries.get_mut(&id) {
                if !same_job(&entry.view.job, &job)? {
                    return Err(STALE.into());
                }
                let mut changed = false;
                if (job.status == WorkspacePreparationStatus::ReconciliationRequired
                    || (entry.dependency.is_some()
                        && job.revision >= entry.view.job.revision
                        && job.status != WorkspacePreparationStatus::Prepared
                        && matches!(
                            entry.view.phase,
                            WorkspaceOwnerPhase::Ready
                                | WorkspaceOwnerPhase::TaskQueued
                                | WorkspaceOwnerPhase::Running
                        )))
                    && entry.view.live
                    && !entry.view.cancellation_requested
                {
                    if let Some(controls) = &entry.controls {
                        controls.cancel();
                    }
                    entry.view.cancellation_requested = true;
                    entry.view.phase = WorkspaceOwnerPhase::CancellationRequested;
                    entry.view.error = Some(RECONCILE.into());
                    changed = true;
                }
                if job.revision > entry.view.job.revision
                    || (job.revision == entry.view.job.revision
                        && job.status != entry.view.job.status)
                {
                    // The core can overlay ReconciliationRequired after a
                    // restart without mutating the historical record revision.
                    entry.view.job = job;
                    changed = true;
                }
                if changed {
                    advance(&mut entry.view)?;
                }
                // Durable Prepared is never a source of live actionability.
                continue;
            }
            if entries.len() >= MAX_JOBS {
                return Err(UNAVAILABLE.into());
            }
            let phase = if job.status == WorkspacePreparationStatus::OwnerEnded {
                WorkspaceOwnerPhase::Ended
            } else {
                WorkspaceOwnerPhase::ReconciliationRequired
            };
            entries.insert(
                id,
                Entry {
                    view: WorkspaceExecutorView {
                        revision: 1,
                        job,
                        phase,
                        live: false,
                        cancellation_requested: false,
                        error: (phase == WorkspaceOwnerPhase::ReconciliationRequired)
                            .then(|| RECONCILE.into()),
                    },
                    controls: None,
                    sender: None,
                    cancel_commands: BTreeMap::new(),
                    launch_started: false,
                    queued_at_revision: None,
                    dependency: None,
                    task: None,
                },
            );
        }
        Ok(())
    }

    fn finish(&self, id: &str, failed: bool) {
        if let Ok(mut entries) = self.entries.lock() {
            if let Some(entry) = entries.get_mut(id) {
                entry.view.live = false;
                entry.view.phase = if failed {
                    WorkspaceOwnerPhase::ReconciliationRequired
                } else {
                    WorkspaceOwnerPhase::Ended
                };
                entry.view.error = failed.then(|| RECONCILE.into());
                if let Some(dependency) = &mut entry.dependency {
                    if let Some(job) = dependency.ended(failed) {
                        if job.revision >= entry.view.job.revision {
                            entry.view.job = job;
                        }
                    }
                }
                let _ = advance(&mut entry.view);
                entry.controls = None;
                entry.sender = None;
            }
        }
    }

    /// Nonblocking application exit: signal retained owners, never join the UI
    /// thread or release durable workspace/lifecycle fences.
    pub fn cancel_all(&self) {
        if let Ok(mut entries) = self.entries.lock() {
            for entry in entries.values_mut().filter(|entry| entry.view.live) {
                if let Some(controls) = &entry.controls {
                    controls.cancel();
                }
                entry.view.cancellation_requested = true;
                entry.view.phase = WorkspaceOwnerPhase::CancellationRequested;
                let _ = advance(&mut entry.view);
            }
        }
    }
}

fn advance(view: &mut WorkspaceExecutorView) -> Result<(), String> {
    view.revision = view.revision.checked_add(1).ok_or(UNAVAILABLE)?;
    Ok(())
}
fn same_job(a: &WorkspacePreparationView, b: &WorkspacePreparationView) -> Result<bool, String> {
    Ok(a.job_id == b.job_id
        && a.project_id == b.project_id
        && a.team_id == b.team_id
        && a.capture_id == b.capture_id
        && a.snapshot_id == b.snapshot_id
        && a.capture_digest == b.capture_digest
        && a.volume_id == b.volume_id
        && a.workspace_id == b.workspace_id
        && a.volume_size_mib == b.volume_size_mib
        && !a.execution_eligible
        && !b.execution_eligible
        && a.originating_core == b.originating_core
        && a.originating_generation == b.originating_generation
        && serde_json::to_value(&a.request).map_err(|_| UNAVAILABLE)?
            == serde_json::to_value(&b.request).map_err(|_| UNAVAILABLE)?)
}
fn validate_command(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.:".contains(&c))
    {
        Err(STALE.into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fs2::FileExt;
    use std::sync::atomic::AtomicUsize;
    use std::time::Instant;

    pub(super) fn job() -> WorkspacePreparationView {
        serde_json::from_value(serde_json::json!({
            "revision":1,
            "jobId":"00000000-0000-0000-0000-000000000001",
            "request":{
                "commandId":"prepare-fixture",
                "selection":{
                    "expectedProjectId":"00000000-0000-0000-0000-000000000002",
                    "expectedTeamId":"00000000-0000-0000-0000-000000000003",
                    "expectedSelectionRevision":1
                },
                "approvedPlanRevision":1,"approvedPlanHash":"a".repeat(64),
                "assignmentId":"00000000-0000-0000-0000-000000000004",
                "assignmentGeneration":1,"expectedCaptureSelectionRevision":1,
                "expectedRevision":0
            },
            "projectId":"00000000-0000-0000-0000-000000000002",
            "teamId":"00000000-0000-0000-0000-000000000003",
            "captureId":"00000000-0000-0000-0000-000000000005",
            "snapshotId":"fixture-snapshot","captureDigest":"b".repeat(64),
            "workspaceId":"00000000-0000-0000-0000-000000000006",
            "volumeId":"00000000-0000-0000-0000-000000000007",
            "volumeSizeMib":4096,"stage":"journaled","status":"pending",
            "executionEligible":false,
            "originatingCore":"00000000-0000-0000-0000-000000000008",
            "originatingGeneration":1
        }))
        .unwrap()
    }

    pub(super) fn wait_ended(owner: &WorkspaceExecutor) -> WorkspaceExecutorView {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let view = owner.status().unwrap().remove(0);
            if !view.live {
                return view;
            }
            assert!(Instant::now() < deadline, "Owner did not finish: {view:?}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn blocked_owner_retains_lock_and_exact_cancel_without_holding_status() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("application.lock");
        let lock = File::create(&path).unwrap();
        lock.try_lock_exclusive().unwrap();
        let owned_lock = lock.try_clone().unwrap();
        let contender = File::options().read(true).write(true).open(&path).unwrap();
        let owner = WorkspaceExecutor::new();
        let initial = job();
        let (entered, started) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        let count = Arc::new(AtomicUsize::new(0));
        let calls = count.clone();
        owner
            .launch(initial.clone(), move |_, _, controls, _receiver| {
                let _application_lock = owned_lock;
                calls.fetch_add(1, Ordering::AcqRel);
                assert!(!controls.turn.load(Ordering::Acquire));
                entered.send(()).unwrap();
                blocked.recv().unwrap();
                assert!(controls.helper.is_cancelled());
                assert!(controls.turn.load(Ordering::Acquire));
                Ok(())
            })
            .unwrap();
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        drop(lock);
        assert!(contender.try_lock_exclusive().is_err());
        owner
            .launch(initial, |_, _, _, _| {
                panic!("Duplicate start ran another owner")
            })
            .unwrap();
        let at = Instant::now();
        let navigation = owner.status().unwrap().remove(0);
        assert!(at.elapsed() < Duration::from_secs(1));
        let request = WorkspaceCancelInput {
            job_id: navigation.job.job_id.to_string(),
            expected_revision: navigation.revision,
            command_id: "stop-fixture".into(),
        };
        drop(navigation);
        assert_eq!(owner.cancel(request.clone()).unwrap().request, request);
        assert_eq!(owner.cancel(request.clone()).unwrap().request, request);
        let mut conflict = request.clone();
        conflict.expected_revision += 1;
        assert!(owner.cancel(conflict).is_err());
        let cancelling = owner.status().unwrap().remove(0);
        assert!(cancelling.live && cancelling.cancellation_requested);
        assert_eq!(cancelling.phase, WorkspaceOwnerPhase::CancellationRequested);
        assert!(contender.try_lock_exclusive().is_err());
        release.send(()).unwrap();
        let ended = wait_ended(&owner);
        assert_eq!(ended.phase, WorkspaceOwnerPhase::Ended);
        assert!(!ended.job.execution_eligible);
        assert_eq!(count.load(Ordering::Acquire), 1);
        assert!(owner.cancel(request).unwrap().cancellation_requested);
        contender.try_lock_exclusive().unwrap();
    }

    #[test]
    fn queued_trusted_task_is_bounded_and_cancelled_before_it_can_run() {
        let owner = WorkspaceExecutor::new();
        let (ready, observed) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        owner
            .launch(job(), move |owner, id, controls, receiver| {
                owner.phase(&id, WorkspaceOwnerPhase::Ready)?;
                ready.send(()).unwrap();
                blocked.recv().unwrap();
                assert!(controls.turn.load(Ordering::Acquire));
                assert!(receiver.try_recv().is_ok());
                Ok(())
            })
            .unwrap();
        observed.recv_timeout(Duration::from_secs(2)).unwrap();
        let id = job().job_id.to_string();
        owner
            .submit(&id, Box::new(|_, _| panic!("Cancelled task was executed")))
            .unwrap();
        assert!(owner.submit(&id, Box::new(|_, _| Ok(()))).is_err());
        let queued = owner.status().unwrap().remove(0);
        assert_eq!(queued.phase, WorkspaceOwnerPhase::TaskQueued);
        owner
            .cancel(WorkspaceCancelInput {
                job_id: id,
                expected_revision: queued.revision,
                command_id: "cancel-queued".into(),
            })
            .unwrap();
        release.send(()).unwrap();
        assert_eq!(wait_ended(&owner).phase, WorkspaceOwnerPhase::Ended);
    }

    #[test]
    fn panic_leaves_fixed_reconciliation_status_and_no_live_controls() {
        let owner = WorkspaceExecutor::new();
        owner
            .launch(job(), |_, _, _, _| {
                panic!("private native credential detail")
            })
            .unwrap();
        let ended = wait_ended(&owner);
        assert_eq!(ended.phase, WorkspaceOwnerPhase::ReconciliationRequired);
        assert_eq!(ended.error.as_deref(), Some(RECONCILE));
        assert!(!ended.error.unwrap().contains("private"));
        assert_eq!(
            owner
                .cancel(WorkspaceCancelInput {
                    job_id: ended.job.job_id.to_string(),
                    expected_revision: ended.revision,
                    command_id: "after-owner".into(),
                })
                .unwrap()
                .state,
            WorkspaceCancelState::ReconciliationRequired
        );
    }

    #[test]
    fn restored_prepared_metadata_never_restores_a_live_scope_or_callback() {
        let owner = WorkspaceExecutor::new();
        let mut prepared = job();
        prepared.revision = 9;
        prepared.stage =
            codeswitch_orchestrator::workspace_jobs::WorkspacePreparationStage::Prepared;
        prepared.status = WorkspacePreparationStatus::Prepared;
        owner.merge_history(vec![prepared.clone()]).unwrap();
        let first = owner.status().unwrap().remove(0);
        assert!(!first.live && !first.job.execution_eligible);
        assert_eq!(first.phase, WorkspaceOwnerPhase::ReconciliationRequired);
        assert!(owner
            .submit(&prepared.job_id.to_string(), Box::new(|_, _| Ok(())))
            .is_err());
        prepared.revision += 1;
        owner.merge_history(vec![prepared]).unwrap();
        assert!(!owner.status().unwrap()[0].live);
    }

    #[test]
    fn restored_core_uncertainty_cancels_old_owner_without_claiming_it_stopped() {
        let owner = WorkspaceExecutor::new();
        let (ready, observed) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        owner
            .launch(job(), move |_, _, controls, _| {
                ready.send(()).unwrap();
                blocked.recv().unwrap();
                assert!(controls.turn.load(Ordering::Acquire));
                Ok(())
            })
            .unwrap();
        observed.recv_timeout(Duration::from_secs(2)).unwrap();
        let mut historical = job();
        historical.status = WorkspacePreparationStatus::ReconciliationRequired;
        owner.merge_history(vec![historical]).unwrap();
        let current = owner.status().unwrap().remove(0);
        assert!(current.live && current.cancellation_requested);
        assert_eq!(current.phase, WorkspaceOwnerPhase::CancellationRequested);
        release.send(()).unwrap();
        wait_ended(&owner);
    }

    #[test]
    fn cancellation_dto_rejects_renderer_authority_fields() {
        let value = serde_json::json!({
            "jobId":job().job_id,"expectedRevision":1,"commandId":"stop",
            "actor":"User"
        });
        assert!(serde_json::from_value::<WorkspaceCancelInput>(value).is_err());
    }

    #[test]
    fn metadata_refresh_cannot_steal_first_pending_launch_or_recreate_an_ended_owner() {
        let owner = WorkspaceExecutor::new();
        owner.merge_history(vec![job()]).unwrap();
        assert!(!owner.status().unwrap()[0].live);
        let (entered, started) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        let count = Arc::new(AtomicUsize::new(0));
        let calls = count.clone();
        owner
            .launch(job(), move |_, _, _, _| {
                calls.fetch_add(1, Ordering::AcqRel);
                entered.send(()).unwrap();
                blocked.recv().unwrap();
                Ok(())
            })
            .unwrap();
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(owner.status().unwrap()[0].live);
        owner
            .launch(job(), |_, _, _, _| panic!("Duplicate pending launch"))
            .unwrap();
        release.send(()).unwrap();
        wait_ended(&owner);
        owner
            .launch(job(), |_, _, _, _| panic!("Ended owner was recreated"))
            .unwrap();
        assert!(!owner.status().unwrap()[0].live);
        assert_eq!(count.load(Ordering::Acquire), 1);
        let mut old = job();
        old.status = WorkspacePreparationStatus::ReconciliationRequired;
        assert!(WorkspaceExecutor::new()
            .launch(old, |_, _, _, _| panic!("An earlier core was relaunched"))
            .is_err());
    }

    #[test]
    fn phase_progress_cannot_block_an_exact_older_stop_but_future_revisions_fail() {
        let owner = WorkspaceExecutor::new();
        let (entered, started) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        owner
            .launch(job(), move |owner, id, controls, _| {
                owner.phase(&id, WorkspaceOwnerPhase::Ready)?;
                entered.send(()).unwrap();
                blocked.recv().unwrap();
                assert!(controls.turn.load(Ordering::Acquire));
                Ok(())
            })
            .unwrap();
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        let view = owner.status().unwrap().remove(0);
        assert!(view.revision > 1);
        assert!(owner
            .cancel(WorkspaceCancelInput {
                job_id: view.job.job_id.to_string(),
                expected_revision: view.revision + 1,
                command_id: "future-stop".into(),
            })
            .is_err());
        let original = WorkspaceCancelInput {
            job_id: view.job.job_id.to_string(),
            expected_revision: 1,
            command_id: "stop-from-older-view".into(),
        };
        let first = owner.cancel(original.clone()).unwrap();
        assert_eq!(first.state, WorkspaceCancelState::Requested);
        assert_eq!(first.request, original);
        assert_eq!(owner.cancel(original.clone()).unwrap().request, original);
        release.send(()).unwrap();
        wait_ended(&owner);
        let ended = owner
            .cancel(WorkspaceCancelInput {
                command_id: "after-completion".into(),
                ..original
            })
            .unwrap();
        assert_eq!(ended.state, WorkspaceCancelState::AlreadyEnded);
        assert!(!ended.cancellation_requested);
    }

    #[test]
    fn disconnected_task_queue_requests_cancellation_without_claiming_owner_ended() {
        struct DropProbe {
            owner: Arc<WorkspaceExecutor>,
            dropped: Arc<AtomicBool>,
        }
        impl Drop for DropProbe {
            fn drop(&mut self) {
                assert!(self.owner.entries.try_lock().is_ok());
                self.dropped.store(true, Ordering::Release);
            }
        }
        let owner = WorkspaceExecutor::new();
        let (entered, started) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        owner
            .launch(job(), move |owner, id, controls, receiver| {
                owner.phase(&id, WorkspaceOwnerPhase::Ready)?;
                drop(receiver);
                entered.send(()).unwrap();
                blocked.recv().unwrap();
                assert!(controls.turn.load(Ordering::Acquire));
                assert!(controls.helper.is_cancelled());
                Ok(())
            })
            .unwrap();
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        let id = job().job_id.to_string();
        let dropped = Arc::new(AtomicBool::new(false));
        let probe = DropProbe {
            owner: owner.clone(),
            dropped: dropped.clone(),
        };
        assert!(owner
            .submit(
                &id,
                Box::new(move |_, _| {
                    drop(probe);
                    panic!("A rejected task must not execute")
                }),
            )
            .is_err());
        assert!(dropped.load(Ordering::Acquire));
        let pending = owner.status().unwrap().remove(0);
        assert!(pending.live && pending.cancellation_requested);
        assert_eq!(pending.phase, WorkspaceOwnerPhase::CancellationRequested);
        assert_eq!(pending.error.as_deref(), Some(RECONCILE));
        let queued_revision = owner.entries.lock().unwrap()[&id]
            .queued_at_revision
            .unwrap();
        // A delayed failure notification cannot overwrite newer cancellation
        // or the owner's actual terminal transition.
        owner.failed_send(&id, queued_revision).unwrap();
        assert_eq!(owner.status().unwrap()[0].revision, pending.revision);
        release.send(()).unwrap();
        let ended = wait_ended(&owner);
        owner.failed_send(&id, queued_revision).unwrap();
        let retained = owner.status().unwrap().remove(0);
        assert!(!retained.live);
        assert_eq!(retained.phase, WorkspaceOwnerPhase::Ended);
        assert_eq!(retained.revision, ended.revision);
    }
}

#[cfg(test)]
#[path = "workspace_executor_custody_tests.rs"]
mod custody_tests;
