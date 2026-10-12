//! Retained original native local-consent workers. No network or credential effect.
use super::{resources::Resources, *};
use crate::DesktopRuntime;
use codeswitch_orchestrator::external_connections::publication_grant::{
    GrantOwner, GrantPreview, GrantSelection, GrantState, GrantStop, NativeGrantAllocation,
};
use serde::Serialize;
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc, Weak,
    },
    thread::JoinHandle,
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
    Revoking,
    Revoked,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct View {
    pub original: Uuid,
    pub profile: &'static str,
    pub setup_original: Uuid,
    pub project: Uuid,
    pub phase: Phase,
    pub stopped: bool,
    pub original_commit_observed: bool,
    pub original_revocation_observed: bool,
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
    setup: Arc<github_publication_credential::Task>,
    control: GrantStop,
    owner: Mutex<Owner>,
    preview: Mutex<Option<GrantPreview>>,
    phase: AtomicU8,
    original_commit_observed: AtomicBool,
    original_revocation_observed: AtomicBool,
    workers: Mutex<Workers>,
    #[cfg(test)]
    before_work: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Preview,
    Approval,
    Inspection,
    Revocation,
}
enum Outcome {
    Preview(GrantPreview),
    Approval(GrantPreview),
    Inspection((bool, bool)),
    Revocation(GrantPreview),
}
#[path = "native_activity_consent_join.rs"]
mod joins;
#[derive(Default)]
struct Slot {
    original: Option<Uuid>,
    attempted: bool,
    handle: Option<JoinHandle<Result<Outcome>>>,
    join: Option<Arc<joins::OriginalJoin>>,
    observer: Option<tauri::async_runtime::JoinHandle<()>>,
    observer_complete: bool,
    observer_failed: bool,
    joined: bool,
    pending: Option<Result<Outcome>>,
}
#[derive(Default)]
struct Workers {
    preview: Slot,
    approval: Slot,
    inspection: Slot,
    revocation: Slot,
    retired_inspections: u64,
}
impl Workers {
    fn slot(&mut self, stage: Stage) -> &mut Slot {
        match stage {
            Stage::Preview => &mut self.preview,
            Stage::Approval => &mut self.approval,
            Stage::Inspection => &mut self.inspection,
            Stage::Revocation => &mut self.revocation,
        }
    }
}
pub(crate) fn prepare(activity: &Arc<NativeActivity>, selection: GrantSelection) -> Result<View> {
    let task = retain(activity, selection)?;
    task.start(activity, Stage::Preview, None)?;
    Ok(task.view())
}
fn retain(activity: &Arc<NativeActivity>, selection: GrantSelection) -> Result<Arc<Task>> {
    let allocation = NativeGrantAllocation::new(selection).map_err(|_| UNAVAILABLE)?;
    let original = allocation.original();
    let project = allocation.project();
    let setup_original = allocation.setup_original();
    let control = allocation.stop();
    // Reuse original native setup custody. IPC does not wait for startup/runtime,
    // Store, a repository, or a worker. All potentially blocking work runs below.
    let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
    if inner.capture.is_some()
        || inner.entries.len() >= LIMIT
        || inner.github_publication_grant_tasks.len() >= 32
        || inner
            .entries
            .contains_key(&(Family::GithubPublicationGrant, original))
    {
        return Err(UNAVAILABLE.into());
    }
    let setup = inner
        .github_publication_credential_tasks
        .get(&setup_original)
        .cloned()
        .ok_or(UNAVAILABLE)?;
    let (runtime, resources) = setup.consent_resources(original, project)?;
    let generation = next(&mut inner)?;
    let task = Arc::new(Task {
        original,
        setup_original,
        project,
        generation,
        runtime,
        resources: Arc::clone(&resources),
        setup,
        control: control.clone(),
        owner: Mutex::new(Owner {
            allocation: Some(allocation),
            grant: None,
        }),
        preview: Mutex::new(None),
        phase: AtomicU8::new(Phase::Retained as u8),
        original_commit_observed: AtomicBool::new(false),
        original_revocation_observed: AtomicBool::new(false),
        workers: Mutex::new(Workers::default()),
        #[cfg(test)]
        before_work: Mutex::new(None),
    });
    activity
        .github_publication_grant_controls
        .lock()
        .map_err(|_| UNAVAILABLE)?
        .insert(original, control);
    inner.entries.insert(
        (Family::GithubPublicationGrant, original),
        Entry {
            family: Family::GithubPublicationGrant,
            original,
            generation,
            state: State::Held,
            attempted: true,
        },
    );
    inner
        .resources
        .insert((Family::GithubPublicationGrant, original), resources);
    inner
        .github_publication_grant_tasks
        .insert(original, Arc::clone(&task));
    drop(inner);
    Ok(task)
}
fn task(activity: &NativeActivity, original: Uuid) -> Result<Arc<Task>> {
    activity
        .inner
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .github_publication_grant_tasks
        .get(&original)
        .cloned()
        .ok_or_else(|| UNAVAILABLE.into())
}
pub(crate) fn status(activity: &NativeActivity, original: Uuid) -> Result<View> {
    let task = task(activity, original)?;
    task.advance(activity);
    Ok(task.view())
}
pub(crate) fn list(activity: &NativeActivity) -> Result<Vec<View>> {
    let tasks: Vec<_> = activity
        .inner
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .github_publication_grant_tasks
        .values()
        .cloned()
        .collect();
    Ok(tasks
        .iter()
        .map(|task| {
            task.advance(activity);
            task.view()
        })
        .collect())
}
pub(crate) fn inspect(activity: &Arc<NativeActivity>, original: Uuid) -> Result<View> {
    let task = task(activity, original)?;
    task.advance(activity);
    task.start(activity, Stage::Inspection, None)?;
    Ok(task.view())
}
pub(crate) fn stop(activity: &NativeActivity, original: Uuid) -> Result<()> {
    activity
        .github_publication_grant_controls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&original)
        .cloned()
        .ok_or(UNAVAILABLE)?
        .stop();
    Ok(())
}
pub(crate) fn revoke(activity: &Arc<NativeActivity>, original: Uuid) -> Result<View> {
    // Stop is delivered before any potentially contended original worker lookup.
    stop(activity, original)?;
    let task = task(activity, original)?;
    task.advance(activity);
    task.start(activity, Stage::Revocation, None)?;
    Ok(task.view())
}
pub(crate) fn approve(
    activity: &Arc<NativeActivity>,
    original: Uuid,
    digest: &str,
) -> Result<View> {
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(UNAVAILABLE.into());
    }
    let task = task(activity, original)?;
    task.advance(activity);
    if task.phase.load(Ordering::Acquire) == Phase::Preview as u8 {
        task.start(activity, Stage::Approval, Some(digest.to_owned()))?;
    }
    Ok(task.view())
}
impl Task {
    fn start(
        self: &Arc<Self>,
        activity: &Arc<NativeActivity>,
        stage: Stage,
        digest: Option<String>,
    ) -> Result<()> {
        let mut workers = self.workers.try_lock().map_err(|_| UNAVAILABLE)?;
        // A repeated explicit inspection may allocate a fresh bounded read-only poll
        // only after the preceding exact handle joined and its observation published.
        if stage == Stage::Inspection
            && workers.inspection.attempted
            && workers.inspection.joined
            && workers.inspection.pending.is_none()
        {
            workers.retired_inspections = workers
                .retired_inspections
                .checked_add(1)
                .ok_or(UNAVAILABLE)?;
            workers.inspection = Slot::default();
        }
        let slot = workers.slot(stage);
        if slot.attempted {
            return Ok(());
        }
        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.exact(&inner)?;
        if stage != Stage::Inspection
            && (inner.capture.is_some() || (stage != Stage::Revocation && self.control.stopped()))
        {
            return Err(UNAVAILABLE.into());
        }
        if stage == Stage::Inspection
            && self.phase.load(Ordering::Acquire) == Phase::Preparing as u8
        {
            return Ok(());
        }
        slot.attempted = true;
        slot.original = Some(Uuid::new_v4());
        if stage != Stage::Inspection {
            self.phase.store(
                if stage == Stage::Preview {
                    Phase::Preparing
                } else if stage == Stage::Revocation {
                    Phase::Revoking
                } else {
                    Phase::Approving
                } as u8,
                Ordering::Release,
            );
        }
        let (release, wait) = mpsc::sync_channel(1);
        let task = Arc::clone(self);
        let activity = Arc::clone(activity);
        let spawn = std::thread::Builder::new()
            .name("codeswitch-publication-consent-original".into())
            .spawn(move || {
                wait.recv().map_err(|_| UNAVAILABLE)?;
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    #[cfg(test)]
                    {
                        let before = task.before_work.lock().unwrap().take();
                        if let Some(before) = before {
                            before();
                        }
                    }
                    match stage {
                        Stage::Preview => task.prepare_once(&activity).map(Outcome::Preview),
                        Stage::Approval => task
                            .approve_once(&activity, digest.as_deref().ok_or(UNAVAILABLE)?)
                            .map(Outcome::Approval),
                        Stage::Inspection => task.inspect_once().map(Outcome::Inspection),
                        Stage::Revocation => task.revoke_once(&activity).map(Outcome::Revocation),
                    }
                }))
                .unwrap_or_else(|_| Err(UNAVAILABLE.into()))
            });
        match spawn {
            Ok(handle) => slot.handle = Some(handle),
            Err(_) => {
                if stage != Stage::Inspection {
                    self.phase
                        .store(Phase::RecoveryRequired as u8, Ordering::Release);
                }
                return Err(UNAVAILABLE.into());
            }
        }
        // Retain the actual handle before releasing the only start latch.
        release.try_send(()).map_err(|_| UNAVAILABLE)?;
        Ok(())
    }
    fn exact(&self, inner: &Inner) -> Result<()> {
        if !inner
            .entries
            .get(&(Family::GithubPublicationGrant, self.original))
            .is_some_and(|e| {
                e.generation == self.generation && e.attempted && e.state == State::Held
            })
            || !inner
                .resources
                .get(&(Family::GithubPublicationGrant, self.original))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
            || !inner
                .github_publication_grant_tasks
                .get(&self.original)
                .is_some_and(|t| std::ptr::eq(t.as_ref(), self))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn advance(&self, activity: &NativeActivity) {
        let Ok(mut workers) = self.workers.try_lock() else {
            return;
        };
        for stage in [
            Stage::Preview,
            Stage::Approval,
            Stage::Inspection,
            Stage::Revocation,
        ] {
            let slot = workers.slot(stage);
            // Poll a retained observer only. Native TLS teardown and actual joins
            // never run on this synchronous status/list/approval path.
            if joins::observe(slot).is_err() {
                continue;
            }
        }
        let Ok(inner) = activity.inner.try_lock() else {
            return;
        };
        if self.exact(&inner).is_err() {
            return;
        }
        // Publish metadata only after consuming the exact original finished handle.
        // This never settles native resources or constructs any execution authority.
        for stage in [
            Stage::Preview,
            Stage::Approval,
            Stage::Inspection,
            Stage::Revocation,
        ] {
            let slot = workers.slot(stage);
            if !slot.joined || slot.original.is_none_or(|id| id.is_nil()) {
                continue;
            }
            if let Some(result) = slot.pending.take() {
                match result {
                    Ok(Outcome::Preview(preview)) => {
                        let mut saved = self.preview.lock().unwrap_or_else(|p| p.into_inner());
                        if !self.original_revocation_observed.load(Ordering::Acquire) {
                            *saved = Some(preview);
                        }
                        if !self.control.stopped()
                            && !self.original_revocation_observed.load(Ordering::Acquire)
                        {
                            self.phase.store(Phase::Preview as u8, Ordering::Release);
                        }
                    }
                    Ok(Outcome::Approval(preview)) => {
                        let mut saved = self.preview.lock().unwrap_or_else(|p| p.into_inner());
                        if !self.original_revocation_observed.load(Ordering::Acquire) {
                            *saved = Some(preview);
                        }
                        if !self.control.stopped()
                            && !self.original_revocation_observed.load(Ordering::Acquire)
                        {
                            self.phase.store(Phase::Approved as u8, Ordering::Release);
                        }
                    }
                    Ok(Outcome::Inspection((committed, revoked))) => {
                        if committed {
                            self.original_commit_observed.store(true, Ordering::Release);
                        }
                        if revoked {
                            self.original_revocation_observed
                                .store(true, Ordering::Release);
                            self.phase.store(Phase::Revoked as u8, Ordering::Release);
                        }
                    }
                    Ok(Outcome::Revocation(preview)) => {
                        *self.preview.lock().unwrap_or_else(|p| p.into_inner()) = Some(preview);
                        self.phase.store(Phase::Revoked as u8, Ordering::Release);
                        self.original_revocation_observed
                            .store(true, Ordering::Release);
                    }
                    Err(_) => {
                        // A delayed read/approval error cannot erase an authenticated
                        // revocation already observed from this original worker.
                        if !self.original_revocation_observed.load(Ordering::Acquire) {
                            self.phase
                                .store(Phase::RecoveryRequired as u8, Ordering::Release);
                        }
                    }
                }
            }
        }
    }
    fn inspect_once(&self) -> Result<(bool, bool)> {
        let owner = self.owner.lock().map_err(|_| UNAVAILABLE)?;
        let grant = owner.grant.as_ref().ok_or(UNAVAILABLE)?;
        Ok((
            grant.inspect_original().map_err(|_| UNAVAILABLE)?,
            grant.inspect_revocation().map_err(|_| UNAVAILABLE)?,
        ))
    }
    fn view(&self) -> View {
        let preview = self.preview.lock().unwrap_or_else(|p| p.into_inner());
        let phase = match self.phase.load(Ordering::Acquire) {
            0 => Phase::Retained,
            1 => Phase::Preparing,
            2 => Phase::Preview,
            3 => Phase::Approving,
            4 => Phase::Approved,
            6 => Phase::Revoking,
            7 => Phase::Revoked,
            _ => Phase::RecoveryRequired,
        };
        View {
            original: self.original,
            profile: codeswitch_orchestrator::external_connections::publication_profile::ADAPTER,
            setup_original: self.setup_original,
            project: self.project,
            phase,
            stopped: self.control.stopped(),
            original_commit_observed: self.original_commit_observed.load(Ordering::Acquire),
            original_revocation_observed: self.original_revocation_observed.load(Ordering::Acquire),
            preview: preview.clone(),
        }
    }
    fn validate_negative(&self, runtime: &DesktopRuntime, inner: &Inner) -> Result<()> {
        if inner.capture.is_some()
            || !Arc::ptr_eq(self.resources.service(), &runtime.service)
            || !Arc::ptr_eq(self.resources.session(), &runtime.execution_session)
            || !Arc::ptr_eq(self.resources.blobs(), &runtime.blobs)
            || !inner
                .entries
                .get(&(Family::GithubPublicationGrant, self.original))
                .is_some_and(|e| {
                    e.generation == self.generation && e.attempted && e.state == State::Held
                })
            || !inner
                .resources
                .get(&(Family::GithubPublicationGrant, self.original))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
            || !inner
                .github_publication_grant_tasks
                .get(&self.original)
                .is_some_and(|t| std::ptr::eq(t.as_ref(), self))
        {
            return Err(UNAVAILABLE.into());
        }
        super::runtime_inspection::same_leases(
            self.resources.application_lock(),
            &runtime._application_lock,
        )?;
        self.setup.validate_negative_sources(runtime, inner)
    }
    fn validate(&self, runtime: &DesktopRuntime, inner: &Inner) -> Result<()> {
        if self.control.stopped() {
            return Err(UNAVAILABLE.into());
        }
        self.validate_negative(runtime, inner)?;
        self.setup.validate_consent_sources(runtime, inner)
    }
    fn revoke_once(&self, activity: &NativeActivity) -> Result<GrantPreview> {
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let runtime = runtime.lock().map_err(|_| UNAVAILABLE)?;
        let mut owner = self.owner.lock().map_err(|_| UNAVAILABLE)?;
        let grant = owner.grant.as_mut().ok_or(UNAVAILABLE)?;
        let submission = grant.prepare_revocation().map_err(|_| UNAVAILABLE)?;
        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.validate_negative(&runtime, &inner)?;
        submission.commit().map_err(|_| UNAVAILABLE)?;
        Ok(grant.preview())
    }
    fn prepare_once(&self, activity: &NativeActivity) -> Result<GrantPreview> {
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
        Ok(owner.grant.as_ref().ok_or(UNAVAILABLE)?.preview())
    }
    fn approve_once(&self, activity: &NativeActivity, digest: &str) -> Result<GrantPreview> {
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
        Ok(preview)
    }
}

#[cfg(test)]
#[path = "native_activity_github_publication_grant_tests.rs"]
mod tests;

impl Task {
    pub(super) fn workflow_resources(
        &self,
        original: Uuid,
    ) -> Result<(Uuid, Weak<Mutex<DesktopRuntime>>, Arc<Resources>)> {
        Ok((
            self.project,
            self.runtime.clone(),
            self.resources
                .github_publication_workflow(original, self.project)?,
        ))
    }
    pub(super) fn validate_publication_sources(
        &self,
        runtime: &DesktopRuntime,
        inner: &Inner,
    ) -> Result<()> {
        self.validate(runtime, inner)?;
        if self.phase.load(Ordering::Acquire) != Phase::Approved as u8
            || !self.original_commit_observed.load(Ordering::Acquire)
            || self.original_revocation_observed.load(Ordering::Acquire)
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    pub(super) fn prepare_publication_workflow(&self, activity:&NativeActivity,runtime:&DesktopRuntime,preview:Uuid,check:codeswitch_orchestrator::integration_check_evidence::NativeCheckEvidenceRef,stop:codeswitch_workspace::VolumeCancellation)->Result<codeswitch_orchestrator::external_connections::publication_workflow::NativePublicationWorkflow>{
        {
            let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
            self.validate_publication_sources(runtime, &inner)?;
        }
        let owner = self.owner.lock().map_err(|_| UNAVAILABLE)?;
        let result=codeswitch_orchestrator::external_connections::publication_workflow::NativePublicationWorkflow::prepare(owner.grant.as_ref().ok_or(UNAVAILABLE)?,preview,check,self.resources.blobs(),stop).map_err(|_|UNAVAILABLE)?;
        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.validate_publication_sources(runtime, &inner)?;
        Ok(result)
    }
    pub(super) fn retain_publication_transport(&self,workflow:codeswitch_orchestrator::external_connections::publication_workflow::NativePublicationWorkflow)->Result<Arc<codeswitch_orchestrator::external_connections::publication_workflow::PublicationHttpOwner>>{
        self.setup.retain_publication_transport(workflow)
    }
}
