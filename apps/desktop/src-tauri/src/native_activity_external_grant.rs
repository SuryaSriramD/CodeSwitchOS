//! Retained native local-consent requests. No network/session/credential effect.
use super::{
    resources::{Resources, Scope},
    *,
};
use crate::DesktopRuntime;
use codeswitch_orchestrator::external_connections::grant::{
    GrantOwner, GrantPreview, GrantSelection, GrantState, GrantStop, NativeGrantAllocation,
};
use serde::Serialize;
use std::sync::{
    atomic::{AtomicBool, AtomicU8, Ordering},
    Weak,
};

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Phase {
    Retained,
    Preparing,
    Preview,
    Approving,
    Approved,
    RecoveryRequired,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct View {
    pub original: Uuid,
    pub setup_original: Uuid,
    pub project: Uuid,
    pub phase: Phase,
    pub stopped: bool,
    pub original_commit_observed: bool,
    pub preview: Option<GrantPreview>,
}
struct Owner {
    allocation: Option<NativeGrantAllocation>,
    grant: Option<GrantOwner>,
}
pub(crate) struct Task {
    original: Uuid,
    setup_original: Uuid,
    project: Uuid,
    generation: u64,
    runtime: Weak<Mutex<DesktopRuntime>>,
    resources: Arc<Resources>,
    setup: Arc<external_credential::Task>,
    control: GrantStop,
    owner: Mutex<Owner>,
    preview: Mutex<Option<GrantPreview>>,
    phase: AtomicU8,
    original_commit_observed: AtomicBool,
}
pub(crate) fn prepare(
    activity: &Arc<NativeActivity>,
    selection: GrantSelection,
    runtime: impl FnOnce() -> Result<Arc<Mutex<DesktopRuntime>>>,
) -> Result<View> {
    let allocation = NativeGrantAllocation::new(selection).map_err(|_| UNAVAILABLE)?;
    let original = allocation.original();
    let project = allocation.project();
    let setup_original = allocation.setup_original();
    let control = allocation.stop();
    let setup = external_credential::task(activity, setup_original)?;
    let mut ticket = activity.admit(Family::ExternalProjectGrant, original)?;
    activity
        .external_grant_controls
        .lock()
        .map_err(|_| UNAVAILABLE)?
        .insert(original, control.clone());
    let runtime = runtime()?;
    let resources =
        ticket.bind_runtime(&runtime, Scope::ExternalProjectGrant { original, project })?;
    ticket.begin()?;
    let task = Arc::new(Task {
        original,
        setup_original,
        project,
        generation: ticket.generation,
        runtime: Arc::downgrade(&runtime),
        resources,
        setup,
        control,
        owner: Mutex::new(Owner {
            allocation: Some(allocation),
            grant: None,
        }),
        preview: Mutex::new(None),
        phase: AtomicU8::new(Phase::Retained as u8),
        original_commit_observed: AtomicBool::new(false),
    });
    {
        let mut inner = activity.lock()?;
        if inner.capture.is_some()
            || !ticket.exact(&mut inner)?.attempted
            || inner.external_grant_tasks.contains_key(&original)
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        inner
            .external_grant_tasks
            .insert(original, Arc::clone(&task));
    }
    ticket.returned = true;
    // The retained original exists before any preview Store/root observation.
    if task.prepare_once(activity).is_err() {
        task.phase
            .store(Phase::RecoveryRequired as u8, Ordering::Release);
        return Err(UNAVAILABLE.into());
    }
    Ok(task.view())
}
fn task(activity: &NativeActivity, original: Uuid) -> Result<Arc<Task>> {
    activity
        .lock()?
        .external_grant_tasks
        .get(&original)
        .cloned()
        .ok_or_else(|| UNAVAILABLE.into())
}
pub(crate) fn status(activity: &NativeActivity, original: Uuid) -> Result<View> {
    Ok(task(activity, original)?.view())
}
pub(crate) fn list(activity: &NativeActivity) -> Result<Vec<View>> {
    let tasks: Vec<_> = activity
        .lock()?
        .external_grant_tasks
        .values()
        .cloned()
        .collect();
    Ok(tasks.iter().map(|t| t.view()).collect())
}
pub(crate) fn inspect(activity: &NativeActivity, original: Uuid) -> Result<View> {
    let task = task(activity, original)?;
    let owner = task.owner.lock().map_err(|_| UNAVAILABLE)?;
    let committed = owner
        .grant
        .as_ref()
        .ok_or(UNAVAILABLE)?
        .inspect_original()
        .map_err(|_| UNAVAILABLE)?;
    if committed {
        task.original_commit_observed.store(true, Ordering::Release);
    }
    Ok(task.view())
}
pub(crate) fn stop(activity: &NativeActivity, original: Uuid) -> Result<()> {
    activity
        .external_grant_controls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&original)
        .cloned()
        .ok_or(UNAVAILABLE)?
        .stop();
    Ok(())
}
pub(crate) fn approve(activity: &NativeActivity, original: Uuid, digest: &str) -> Result<View> {
    let task = task(activity, original)?;
    if task.approve_once(activity, digest).is_err() {
        task.phase
            .store(Phase::RecoveryRequired as u8, Ordering::Release);
        return Err(UNAVAILABLE.into());
    }
    Ok(task.view())
}
impl Task {
    fn view(&self) -> View {
        let phase = match self.phase.load(Ordering::Acquire) {
            0 => Phase::Retained,
            1 => Phase::Preparing,
            2 => Phase::Preview,
            3 => Phase::Approving,
            4 => Phase::Approved,
            _ => Phase::RecoveryRequired,
        };
        View {
            original: self.original,
            setup_original: self.setup_original,
            project: self.project,
            phase,
            stopped: self.control.stopped(),
            original_commit_observed: self.original_commit_observed.load(Ordering::Acquire),
            preview: self
                .preview
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone(),
        }
    }
    fn validate(&self, runtime: &DesktopRuntime, inner: &Inner) -> Result<()> {
        if self.control.stopped()
            || inner.capture.is_some()
            || !Arc::ptr_eq(self.resources.service(), &runtime.service)
            || !Arc::ptr_eq(self.resources.session(), &runtime.execution_session)
            || !Arc::ptr_eq(self.resources.blobs(), &runtime.blobs)
            || !inner
                .entries
                .get(&(Family::ExternalProjectGrant, self.original))
                .is_some_and(|e| {
                    e.generation == self.generation && e.attempted && e.state == State::Held
                })
            || !inner
                .resources
                .get(&(Family::ExternalProjectGrant, self.original))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
            || !inner
                .external_grant_tasks
                .get(&self.original)
                .is_some_and(|t| std::ptr::eq(t.as_ref(), self))
        {
            return Err(UNAVAILABLE.into());
        }
        super::runtime_inspection::same_leases(
            self.resources.application_lock(),
            &runtime._application_lock,
        )?;
        self.setup.validate_consent_sources(runtime, inner)
    }
    fn prepare_once(&self, activity: &NativeActivity) -> Result<()> {
        self.phase
            .compare_exchange(
                Phase::Retained as u8,
                Phase::Preparing as u8,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .map_err(|_| UNAVAILABLE)?;
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let runtime = runtime.lock().map_err(|_| UNAVAILABLE)?;
        {
            let inner = activity.lock()?;
            self.validate(&runtime, &inner)?;
        }
        let mut owner = self.owner.lock().map_err(|_| UNAVAILABLE)?;
        let allocation = owner.allocation.take().ok_or(UNAVAILABLE)?;
        let source = self.setup.consent_source()?;
        let grant = allocation.preview(source).map_err(|_| UNAVAILABLE)?;
        // Retain the exact observed preview even if final source publication fails.
        owner.grant = Some(grant);
        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.validate(&runtime, &inner)?;
        *self.preview.lock().map_err(|_| UNAVAILABLE)? =
            owner.grant.as_ref().map(GrantOwner::preview);
        self.phase.store(Phase::Preview as u8, Ordering::Release);
        Ok(())
    }
    fn approve_once(&self, activity: &NativeActivity, digest: &str) -> Result<()> {
        if self
            .phase
            .compare_exchange(
                Phase::Preview as u8,
                Phase::Approving as u8,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_err()
        {
            return Ok(());
        }
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let runtime = runtime.lock().map_err(|_| UNAVAILABLE)?;
        let mut owner = self.owner.lock().map_err(|_| UNAVAILABLE)?;
        let grant = owner.grant.as_mut().ok_or(UNAVAILABLE)?;
        let submission = grant.prepare_approval(digest).map_err(|_| UNAVAILABLE)?;
        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.validate(&runtime, &inner)?;
        submission.commit().map_err(|_| UNAVAILABLE)?;
        let preview = grant.preview();
        if preview.state != GrantState::Approved {
            return Err(UNAVAILABLE.into());
        }
        *self.preview.lock().map_err(|_| UNAVAILABLE)? = Some(preview);
        self.phase.store(Phase::Approved as u8, Ordering::Release);
        Ok(())
    }
}

#[cfg(test)]
#[path = "native_activity_external_grant_tests.rs"]
mod tests;
