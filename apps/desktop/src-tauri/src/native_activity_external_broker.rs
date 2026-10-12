//! Desktop custody for the original MCP worker and each actual HTTP dequeue.
//! Local consent/history cannot issue a beta or transport qualification.
use super::*;
use crate::DesktopRuntime;
use codeswitch_orchestrator::external_connections::broker::{
    ActionStatus, BrokerHandle, BrokerStop, ExternalTransportActivation, NativeBrokerAllocation,
    NativeBrokerCustody, NativeBrokerDispatch, NativeBrokerHttp, NativeBrokerWorker,
    ReadToolRequest,
};
use serde::Serialize;
use std::{
    sync::{
        atomic::{AtomicU8, Ordering},
        Weak,
    },
    thread::JoinHandle,
};
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
#[repr(u8)]
pub(crate) enum Phase {
    QualificationRequired,
    Starting,
    Running,
    RecoveryRequired,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct View {
    pub original: Uuid,
    pub approval_original: Uuid,
    pub project: Uuid,
    pub phase: Phase,
    pub stopped: bool,
    pub starter_joined: bool,
    pub sdk_joined: bool,
    pub actions: Vec<ActionStatus>,
}
struct Owner {
    allocation: Option<NativeBrokerAllocation>,
    // Only the eventual genuine native qualification issuer may populate this.
    // No IPC field, policy boolean, metadata receipt or fixture initializes it.
    qualification: Option<ExternalTransportActivation>,
    worker: Option<NativeBrokerWorker>,
    starter: Option<JoinHandle<Result<()>>>,
    starter_joined: bool,
    sdk_joined: bool,
}
pub(crate) struct Task {
    activity: Weak<NativeActivity>,
    runtime: Weak<Mutex<DesktopRuntime>>,
    resources: Arc<resources::Resources>,
    grant: Arc<external_grant::Task>,
    original: Uuid,
    approval: Uuid,
    project: Uuid,
    generation: u64,
    control: BrokerStop,
    phase: AtomicU8,
    owner: Mutex<Owner>,
    handle: Mutex<Option<BrokerHandle>>,
}
pub(crate) fn prepare(activity: &Arc<NativeActivity>, approval: Uuid) -> Result<View> {
    let allocation = NativeBrokerAllocation::new();
    let original = allocation.original();
    let control = allocation.stop_handle();
    let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
    if inner.capture.is_some()
        || inner.entries.len() >= LIMIT
        || inner.external_broker_tasks.len() >= 16
    {
        return Err(UNAVAILABLE.into());
    }
    // Repeating prepare for the same original approval observes its native owner.
    if let Some(task) = inner
        .external_broker_tasks
        .values()
        .find(|t| t.approval == approval)
    {
        return task.view();
    }
    let grant = inner
        .external_grant_tasks
        .get(&approval)
        .cloned()
        .ok_or(UNAVAILABLE)?;
    let (project, runtime, resources) = grant.broker_resources(original)?;
    let generation = next(&mut inner)?;
    let task = Arc::new(Task {
        activity: Arc::downgrade(activity),
        runtime,
        resources: Arc::clone(&resources),
        grant,
        original,
        approval,
        project,
        generation,
        control: control.clone(),
        phase: AtomicU8::new(Phase::QualificationRequired as u8),
        owner: Mutex::new(Owner {
            allocation: Some(allocation),
            qualification: None,
            worker: None,
            starter: None,
            starter_joined: false,
            sdk_joined: false,
        }),
        handle: Mutex::new(None),
    });
    activity
        .external_broker_controls
        .lock()
        .map_err(|_| UNAVAILABLE)?
        .insert(original, control);
    inner.entries.insert(
        (Family::ExternalBroker, original),
        Entry {
            family: Family::ExternalBroker,
            original,
            generation,
            state: State::Held,
            attempted: true,
        },
    );
    inner
        .resources
        .insert((Family::ExternalBroker, original), resources);
    inner
        .external_broker_tasks
        .insert(original, Arc::clone(&task));
    drop(inner);
    task.view()
}
fn task(activity: &Arc<NativeActivity>, original: Uuid) -> Result<Arc<Task>> {
    activity
        .inner
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .external_broker_tasks
        .get(&original)
        .cloned()
        .ok_or_else(|| UNAVAILABLE.into())
}
pub(crate) fn start(activity: &Arc<NativeActivity>, original: Uuid) -> Result<View> {
    let task = task(activity, original)?;
    task.start()?;
    task.view()
}
pub(crate) fn status(activity: &Arc<NativeActivity>, original: Uuid) -> Result<View> {
    let task = task(activity, original)?;
    task.observe_join()?;
    task.view()
}
pub(crate) fn list(activity: &Arc<NativeActivity>) -> Result<Vec<View>> {
    let tasks = activity
        .inner
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .external_broker_tasks
        .values()
        .cloned()
        .collect::<Vec<_>>();
    tasks.iter().map(|t| t.view()).collect()
}
pub(crate) fn stop(activity: &Arc<NativeActivity>, original: Uuid) -> Result<()> {
    let control = activity
        .external_broker_controls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&original)
        .cloned()
        .ok_or(UNAVAILABLE)?;
    control.stop();
    Ok(())
}
fn broker_handle(activity: &Arc<NativeActivity>, original: Uuid) -> Result<BrokerHandle> {
    task(activity, original)?
        .handle
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .as_ref()
        .cloned()
        .ok_or_else(|| UNAVAILABLE.into())
}
pub(crate) async fn prepare_read(
    activity: &Arc<NativeActivity>,
    original: Uuid,
    request: ReadToolRequest,
) -> Result<ActionStatus> {
    // No guard spans await; Stop uses its independent control registry.
    broker_handle(activity, original)?
        .prepare(request)
        .await
        .map_err(|_| UNAVAILABLE.into())
}
pub(crate) async fn submit(
    activity: &Arc<NativeActivity>,
    original: Uuid,
    action: Uuid,
) -> Result<ActionStatus> {
    broker_handle(activity, original)?
        .submit(action)
        .await
        .map_err(|_| UNAVAILABLE.into())
}
pub(crate) fn cancel_action(
    activity: &Arc<NativeActivity>,
    original: Uuid,
    action: Uuid,
) -> Result<()> {
    task(activity, original)?
        .handle
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .as_ref()
        .ok_or(UNAVAILABLE)?
        .cancel(action)
        .map_err(|_| UNAVAILABLE.into())
}
impl Task {
    fn view(&self) -> Result<View> {
        let owner = self.owner.try_lock().map_err(|_| UNAVAILABLE)?;
        let phase = match self.phase.load(Ordering::Acquire) {
            0 => Phase::QualificationRequired,
            1 => Phase::Starting,
            2 => Phase::Running,
            _ => Phase::RecoveryRequired,
        };
        let actions = self
            .handle
            .try_lock()
            .map_err(|_| UNAVAILABLE)?
            .as_ref()
            .map(BrokerHandle::active)
            .transpose()
            .map_err(|_| UNAVAILABLE)?
            .unwrap_or_default();
        Ok(View {
            original: self.original,
            approval_original: self.approval,
            project: self.project,
            phase,
            stopped: self.control.stopped(),
            starter_joined: owner.starter_joined,
            sdk_joined: owner.sdk_joined,
            actions,
        })
    }
    fn validate(&self, runtime: &DesktopRuntime, inner: &Inner) -> Result<()> {
        if self.control.stopped()
            || inner.capture.is_some()
            || !Arc::ptr_eq(self.resources.service(), &runtime.service)
            || !Arc::ptr_eq(self.resources.session(), &runtime.execution_session)
            || !Arc::ptr_eq(self.resources.blobs(), &runtime.blobs)
            || !inner
                .entries
                .get(&(Family::ExternalBroker, self.original))
                .is_some_and(|e| {
                    e.generation == self.generation && e.attempted && e.state == State::Held
                })
            || !inner
                .resources
                .get(&(Family::ExternalBroker, self.original))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
            || !inner
                .external_broker_tasks
                .get(&self.original)
                .is_some_and(|t| std::ptr::eq(t.as_ref(), self))
        {
            return Err(UNAVAILABLE.into());
        }
        runtime_inspection::same_leases(
            self.resources.application_lock(),
            &runtime._application_lock,
        )?;
        self.grant.validate(runtime, inner)
    }
    fn start(self: &Arc<Self>) -> Result<()> {
        let mut owner = self.owner.try_lock().map_err(|_| UNAVAILABLE)?;
        if self.control.stopped() || owner.starter.is_some() || owner.starter_joined {
            return Err(UNAVAILABLE.into());
        }
        // No production activation issuer currently exists. This is an explicit
        // unmet qualification state, never a successful connection or grant.
        if owner.qualification.is_none() {
            return Ok(());
        }
        self.phase.store(Phase::Starting as u8, Ordering::Release);
        let allocation = owner.allocation.take().ok_or(UNAVAILABLE)?;
        let activation = owner.qualification.take().ok_or(UNAVAILABLE)?;
        let (send, receive) = std::sync::mpsc::channel();
        let original = Arc::clone(self);
        let handle = std::thread::Builder::new()
            .name(format!("codeswitch-mcp-start-{}", self.original))
            .spawn(move || {
                let result = (|| -> Result<()> {
                    receive.recv().map_err(|_| UNAVAILABLE)?;
                    let runtime = original.runtime.upgrade().ok_or(UNAVAILABLE)?;
                    let runtime = runtime.lock().map_err(|_| UNAVAILABLE)?;
                    let activity = original.activity.upgrade().ok_or(UNAVAILABLE)?;
                    {
                        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
                        original.validate(&runtime, &inner)?;
                    }
                    let custody: Arc<dyn NativeBrokerCustody> = original.clone();
                    let (handle, worker) = original
                        .grant
                        .retain_broker(allocation, activation, custody)?;
                    let mut owner = original.owner.lock().map_err(|_| UNAVAILABLE)?;
                    // Retain the actual SDK worker before releasing its own latch.
                    owner.worker = Some(worker);
                    *original.handle.lock().map_err(|_| UNAVAILABLE)? = Some(handle);
                    let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
                    original.validate(&runtime, &inner)?;
                    owner
                        .worker
                        .as_mut()
                        .ok_or(UNAVAILABLE)?
                        .release()
                        .map_err(|_| UNAVAILABLE)?;
                    original
                        .phase
                        .store(Phase::Running as u8, Ordering::Release);
                    Ok(())
                })();
                if result.is_err() {
                    original.control.stop();
                }
                result
            })
            .map_err(|_| UNAVAILABLE)?;
        owner.starter = Some(handle);
        send.send(()).map_err(|_| UNAVAILABLE)?;
        Ok(())
    }
    fn observe_join(&self) -> Result<()> {
        let mut owner = self.owner.try_lock().map_err(|_| UNAVAILABLE)?;
        if owner.starter.as_ref().is_some_and(JoinHandle::is_finished) {
            let handle = owner.starter.take().ok_or(UNAVAILABLE)?;
            owner.starter_joined = true;
            if !matches!(handle.join(), Ok(Ok(()))) {
                self.phase
                    .store(Phase::RecoveryRequired as u8, Ordering::Release);
            }
        }
        if let Some(worker) = owner.worker.as_mut() {
            if worker.finished() {
                owner.sdk_joined = worker.join_finished().map_err(|_| UNAVAILABLE)?;
                self.phase
                    .store(Phase::RecoveryRequired as u8, Ordering::Release);
            }
        }
        // Actual joins remain observations; neither releases the resource fence.
        Ok(())
    }
}
impl NativeBrokerCustody for Task {
    fn handoff(
        &self,
        mut request: NativeBrokerDispatch,
    ) -> codeswitch_orchestrator::Result<NativeBrokerHttp> {
        let unavailable = || codeswitch_orchestrator::Error::Permission(UNAVAILABLE.into());
        if request.original() != self.original {
            return Err(unavailable());
        }
        let runtime = self.runtime.upgrade().ok_or_else(unavailable)?;
        let runtime = runtime.lock().map_err(|_| unavailable())?;
        let submission = request.prepare()?;
        let activity = self.activity.upgrade().ok_or_else(unavailable)?;
        let inner = activity.inner.try_lock().map_err(|_| unavailable())?;
        self.validate(&runtime, &inner).map_err(|_| unavailable())?;
        submission.handoff()
    }
}

impl Task {
    pub(super) fn issue_context(
        &self,
        runtime: &Arc<Mutex<DesktopRuntime>>,
        resources: &resources::Resources,
        project: Uuid,
    ) -> Result<codeswitch_orchestrator::external_connections::issue_task::NativeIssueContext> {
        if self.project != project
            || self.control.stopped()
            || !self.resources.same_native_sources(resources)
            || self
                .runtime
                .upgrade()
                .is_none_or(|original| !Arc::ptr_eq(&original, runtime))
        {
            return Err(UNAVAILABLE.into());
        }
        runtime_inspection::same_leases(
            self.resources.application_lock(),
            resources.application_lock(),
        )?;
        self.handle
            .try_lock()
            .map_err(|_| UNAVAILABLE)?
            .as_ref()
            .ok_or(UNAVAILABLE)?
            .issue_context()
            .map_err(|_| UNAVAILABLE.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unknown_or_unapproved_original_cannot_create_a_broker_worker() {
        let activity = NativeActivity::new();
        let original = Uuid::new_v4();
        let executor = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        assert!(prepare(&activity, original).is_err());
        assert!(start(&activity, original).is_err());
        assert!(executor
            .block_on(prepare_read(
                &activity,
                original,
                ReadToolRequest {
                    tool: "issue_read".into(),
                    arguments: serde_json::json!({"method":"get","issue_number":1})
                }
            ))
            .is_err());
        assert!(executor
            .block_on(submit(&activity, original, Uuid::new_v4()))
            .is_err());
        assert!(activity
            .inner
            .lock()
            .unwrap()
            .external_broker_tasks
            .is_empty());
    }
    #[test]
    fn renderer_cannot_supply_activation_endpoint_credential_or_original_call_identity() {
        for extra in [
            "activation",
            "token",
            "endpoint",
            "original",
            "authorization",
        ] {
            let mut value = serde_json::json!({"tool":"issue_read","arguments":{"method":"get","issue_number":1}});
            value[extra] = serde_json::json!("not-authority");
            assert!(serde_json::from_value::<ReadToolRequest>(value).is_err());
        }
        let activity = NativeActivity::new();
        let capture = activity.collect().unwrap();
        assert!(prepare(&activity, Uuid::new_v4()).is_err());
        drop(capture);
    }
}
