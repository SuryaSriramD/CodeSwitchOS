//! One retained local issue-to-copy operation. Native join is observed
//! asynchronously; status/Stop never wait for copy work or thread destructors.
use super::{resources::Resources, *};
use crate::DesktopRuntime;
use codeswitch_orchestrator::external_connections::issue_task::{
    IssueTaskSelection, IssueTaskView, NativeIssueAllocation, NativeIssueContext, NativeIssueTask,
};
use codeswitch_workspace::VolumeCancellation;
use serde::{Deserialize, Serialize};
use std::{
    future::Future,
    pin::Pin,
    sync::Weak,
    task::{Context, Poll, Waker},
    thread::JoinHandle,
};
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Selection {
    session: Uuid,
    task: IssueTaskSelection,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct View {
    original: Uuid,
    project: Uuid,
    session: Uuid,
    issue_action: Uuid,
    started: bool,
    stopped: bool,
    returned: bool,
    joined: bool,
    result: Option<IssueTaskView>,
    error: Option<String>,
}
struct Owner {
    allocation: Option<NativeIssueAllocation>,
    context: Option<NativeIssueContext>,
    task: Option<NativeIssueTask>,
}
#[derive(Default)]
struct Slot {
    started: bool,
    returned: bool,
    native_joined: bool,
    joined: bool,
    handle: Option<JoinHandle<()>>,
    observer: Option<tauri::async_runtime::JoinHandle<()>>,
    result: Option<IssueTaskView>,
    error: Option<String>,
}
pub(crate) struct Task {
    activity: Weak<NativeActivity>,
    runtime: Weak<Mutex<DesktopRuntime>>,
    resources: Arc<Resources>,
    original: Uuid,
    project: Uuid,
    session: Uuid,
    issue_action: Uuid,
    generation: u64,
    stop: VolumeCancellation,
    parent: std::path::PathBuf,
    owner: Mutex<Owner>,
    slot: Mutex<Slot>,
    #[cfg(test)]
    before_work: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}
pub(crate) fn prepare(
    activity: &Arc<NativeActivity>,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    request: Selection,
) -> Result<View> {
    let allocation = NativeIssueAllocation::new(request.task.clone()).map_err(|_| UNAVAILABLE)?;
    let original = allocation.original();
    let project = allocation.project();
    let stop = allocation.stop();
    let current = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
    let resources = Resources::github_issue_task(&current, original, project)?;
    let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
    if inner.capture.is_some()
        || inner.entries.len() >= LIMIT
        || inner.github_issue_tasks.len() >= 8
    {
        return Err(UNAVAILABLE.into());
    }
    let broker = inner
        .external_broker_tasks
        .get(&request.session)
        .ok_or(UNAVAILABLE)?;
    let context = broker.issue_context(runtime, &resources, project)?;
    let generation = next(&mut inner)?;
    let task = Arc::new(Task {
        activity: Arc::downgrade(activity),
        runtime: Arc::downgrade(runtime),
        resources: Arc::clone(&resources),
        original,
        project,
        session: request.session,
        issue_action: request.task.issue_action,
        generation,
        stop: stop.clone(),
        parent: current.workspace_root.join("issue-copies"),
        owner: Mutex::new(Owner {
            allocation: Some(allocation),
            context: Some(context),
            task: None,
        }),
        slot: Mutex::new(Slot::default()),
        #[cfg(test)]
        before_work: Mutex::new(None),
    });
    activity
        .github_issue_controls
        .lock()
        .map_err(|_| UNAVAILABLE)?
        .insert(original, stop);
    inner.entries.insert(
        (Family::GithubIssueTask, original),
        Entry {
            family: Family::GithubIssueTask,
            original,
            generation,
            state: State::Held,
            attempted: true,
        },
    );
    inner
        .resources
        .insert((Family::GithubIssueTask, original), resources);
    inner.github_issue_tasks.insert(original, Arc::clone(&task));
    drop(inner);
    drop(current);
    task.view()
}
fn task(activity: &Arc<NativeActivity>, original: Uuid) -> Result<Arc<Task>> {
    activity
        .inner
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .github_issue_tasks
        .get(&original)
        .cloned()
        .ok_or_else(|| UNAVAILABLE.into())
}
pub(crate) fn submit(activity: &Arc<NativeActivity>, original: Uuid) -> Result<View> {
    let task = task(activity, original)?;
    task.start()?;
    task.view()
}
pub(crate) fn status(activity: &Arc<NativeActivity>, original: Uuid) -> Result<View> {
    task(activity, original)?.view()
}
pub(crate) fn list(activity: &Arc<NativeActivity>) -> Result<Vec<View>> {
    let tasks = activity
        .inner
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .github_issue_tasks
        .values()
        .cloned()
        .collect::<Vec<_>>();
    tasks.iter().map(|task| task.view()).collect()
}
pub(crate) fn stop(activity: &Arc<NativeActivity>, original: Uuid) -> Result<()> {
    activity
        .github_issue_controls
        .lock()
        .map_err(|_| UNAVAILABLE)?
        .get(&original)
        .ok_or(UNAVAILABLE)?
        .cancel();
    Ok(())
}
impl Task {
    fn exact(&self, inner: &Inner) -> Result<()> {
        if inner.capture.is_some()
            || inner
                .github_issue_tasks
                .get(&self.original)
                .is_none_or(|task| !std::ptr::eq(task.as_ref(), self))
            || inner
                .resources
                .get(&(Family::GithubIssueTask, self.original))
                .is_none_or(|r| !Arc::ptr_eq(r, &self.resources))
            || inner
                .entries
                .get(&(Family::GithubIssueTask, self.original))
                .is_none_or(|e| e.generation != self.generation)
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn view(&self) -> Result<View> {
        let mut slot = self.slot.try_lock().map_err(|_| UNAVAILABLE)?;
        if let Some(observer) = slot.observer.as_mut() {
            let mut context = Context::from_waker(Waker::noop());
            if let Poll::Ready(result) = Pin::new(observer).poll(&mut context) {
                slot.observer = None;
                if result.is_ok() && slot.native_joined {
                    slot.joined = true;
                } else {
                    slot.error = Some(UNAVAILABLE.into());
                }
            }
        }
        Ok(View {
            original: self.original,
            project: self.project,
            session: self.session,
            issue_action: self.issue_action,
            started: slot.started,
            stopped: self.stop.is_cancelled(),
            returned: slot.returned,
            joined: slot.joined,
            result: slot.joined.then(|| slot.result.clone()).flatten(),
            error: slot.joined.then(|| slot.error.clone()).flatten(),
        })
    }
    fn start(self: &Arc<Self>) -> Result<()> {
        let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.exact(&inner)?;
        let mut slot = self.slot.try_lock().map_err(|_| UNAVAILABLE)?;
        if slot.started || self.stop.is_cancelled() {
            return Err(UNAVAILABLE.into());
        }
        slot.started = true;
        let (release, wait) = std::sync::mpsc::sync_channel(1);
        let original = Arc::clone(self);
        let handle = std::thread::Builder::new()
            .name(format!("codeswitch-issue-{}", self.original))
            .spawn(move || {
                let result = if wait.recv().is_ok() {
                    original.perform()
                } else {
                    Err(UNAVAILABLE.into())
                };
                if let Err(error) = result {
                    let mut slot = original.slot.lock().unwrap_or_else(|p| p.into_inner());
                    slot.returned = true;
                    slot.error = Some(error);
                }
            })
            .map_err(|_| UNAVAILABLE)?;
        slot.handle = Some(handle);
        let (observe, observing) = std::sync::mpsc::sync_channel(1);
        let original = Arc::downgrade(self);
        slot.observer = Some(tauri::async_runtime::spawn_blocking(move || {
            if observing.recv().is_ok() {
                if let Some(original) = original.upgrade() {
                    original.join_original();
                }
            }
        }));
        observe.try_send(()).map_err(|_| UNAVAILABLE)?;
        release.try_send(()).map_err(|_| UNAVAILABLE)?;
        Ok(())
    }
    fn join_original(&self) {
        let handle = match self.slot.lock() {
            Ok(mut slot) => slot.handle.take(),
            Err(_) => return,
        };
        if let Some(handle) = handle {
            let result = handle.join();
            if let Ok(mut slot) = self.slot.lock() {
                slot.native_joined = result.is_ok();
                if result.is_err() {
                    slot.returned = true;
                    slot.error = Some(UNAVAILABLE.into());
                }
            }
        }
    }
    fn perform(&self) -> Result<()> {
        #[cfg(test)]
        if let Some(hook) = self.before_work.lock().unwrap().take() {
            hook();
        }

        if self.stop.is_cancelled() {
            return Err(UNAVAILABLE.into());
        }
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        // The exact runtime and original application lease stay held through
        // this bounded local materialization; negative Stop has its own map.
        let current = runtime.lock().map_err(|_| UNAVAILABLE)?;
        if !Arc::ptr_eq(self.resources.service(), &current.service)
            || !Arc::ptr_eq(self.resources.session(), &current.execution_session)
            || !Arc::ptr_eq(self.resources.blobs(), &current.blobs)
            || self.parent != current.workspace_root.join("issue-copies")
        {
            return Err(UNAVAILABLE.into());
        }
        runtime_inspection::same_leases(
            self.resources.application_lock(),
            &current._application_lock,
        )?;
        let mut owner = self.owner.lock().map_err(|_| UNAVAILABLE)?;
        let context = owner.context.take().ok_or(UNAVAILABLE)?;
        let mut allocation = owner.allocation.take().ok_or(UNAVAILABLE)?;
        let mut submission = allocation
            .prepare(self.resources.service(), self.resources.session(), context)
            .map_err(|_| UNAVAILABLE)?;
        let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.exact(&inner)?;
        if self.stop.is_cancelled() {
            return Err(UNAVAILABLE.into());
        }
        let original = submission.commit().map_err(|_| UNAVAILABLE)?;
        owner.task = Some(original);
        drop(inner);
        drop(submission);
        let result = owner
            .task
            .as_mut()
            .ok_or(UNAVAILABLE)?
            .materialize(&self.parent)
            .map_err(|_| UNAVAILABLE)?;
        // Historical metadata is reauthenticated under Store after local copy
        // completion. No writer/provider permission or resource retirement follows.
        let mut slot = self.slot.lock().map_err(|_| UNAVAILABLE)?;
        self.resources
            .service()
            .publish_github_issue_task_record(
                self.resources.session(),
                self.project,
                self.original,
                2,
                |view| {
                    let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
                    self.exact(&inner)?;
                    if self.stop.is_cancelled()
                        || serde_json::to_value(&view).map_err(|_| UNAVAILABLE)?
                            != serde_json::to_value(&result).map_err(|_| UNAVAILABLE)?
                    {
                        return Err(UNAVAILABLE.into());
                    }
                    slot.result = Some(view);
                    slot.returned = true;
                    Ok(())
                },
            )
            .map_err(|_| UNAVAILABLE)?
    }
}

#[cfg(test)]
#[path = "native_activity_github_issue_task_tests.rs"]
mod tests;
