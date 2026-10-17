//! Original native setup workers. IDs and status never restart an entry or add.
use super::{
    resources::{Resources, Scope},
    *,
};
use crate::DesktopRuntime;
use codeswitch_orchestrator::external_connections::{
    publication_profile::GithubPublicationConfiguration,
    publication_setup::{
        CredentialSetup, EnteredCredential, EntryPermit, NativeAllocation, SetupControl, SetupPhase,
    },
};
use serde::Serialize;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Weak,
    },
    thread::JoinHandle,
};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct View {
    pub original: Uuid,
    pub profile: &'static str,
    pub connection: Uuid,
    pub owner: String,
    pub repository: String,
    pub phase: SetupPhase,
    pub stopped: bool,
    pub thread_attached: bool,
    pub start_released: bool,
    pub worker_returned: bool,
    pub registered_in_this_app: bool,
    pub original_thread_joined: Option<bool>,
}
pub(crate) struct Task {
    activity: Weak<NativeActivity>,
    runtime: Weak<Mutex<DesktopRuntime>>,
    original: Uuid,
    connection: Uuid,
    generation: u64,
    configuration: GithubPublicationConfiguration,
    resources: Arc<Resources>,
    control: SetupControl,
    setup: Mutex<CredentialSetup>,
    handle: Mutex<Option<JoinHandle<()>>>,
    submitted: AtomicBool,
    attached: AtomicBool,
    released: AtomicBool,
    returned: AtomicBool,
}
pub(crate) fn prepare(
    activity: &Arc<NativeActivity>,
    configuration: GithubPublicationConfiguration,
    runtime: impl FnOnce() -> Result<Arc<Mutex<DesktopRuntime>>>,
) -> Result<View> {
    let allocation = NativeAllocation::new(configuration.clone()).map_err(|_| UNAVAILABLE)?;
    let original = allocation.original();
    let connection = allocation.connection();
    let control = allocation.control();
    let mut ticket = activity.admit(Family::GithubPublicationCredential, original)?;
    activity
        .github_publication_credential_controls
        .lock()
        .map_err(|_| UNAVAILABLE)?
        .insert(original, control.clone());
    let runtime = runtime()?;
    let resources = {
        let owner = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
        ticket.bind_original(
            &owner.service,
            &owner.execution_session,
            &owner.blobs,
            &owner._application_lock,
            Scope::GithubPublicationCredential {
                original,
                connection,
            },
        )?
    };
    ticket.begin()?;
    let setup = allocation
        .bind(resources.service(), resources.session())
        .map_err(|_| UNAVAILABLE)?;
    let task = Arc::new(Task {
        activity: Arc::downgrade(activity),
        runtime: Arc::downgrade(&runtime),
        original,
        connection,
        generation: ticket.generation,
        configuration,
        resources,
        control,
        setup: Mutex::new(setup),
        handle: Mutex::new(None),
        submitted: AtomicBool::new(false),
        attached: AtomicBool::new(false),
        released: AtomicBool::new(false),
        returned: AtomicBool::new(false),
    });
    {
        let mut inner = activity.lock()?;
        if inner.capture.is_some()
            || !ticket.exact(&mut inner)?.attempted
            || inner
                .github_publication_credential_tasks
                .contains_key(&original)
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        inner
            .github_publication_credential_tasks
            .insert(original, Arc::clone(&task));
    }
    ticket.returned = true;
    Ok(task.view())
}
pub(super) fn task(activity: &Arc<NativeActivity>, original: Uuid) -> Result<Arc<Task>> {
    activity
        .lock()?
        .github_publication_credential_tasks
        .get(&original)
        .cloned()
        .ok_or_else(|| UNAVAILABLE.into())
}
pub(crate) fn status(activity: &Arc<NativeActivity>, original: Uuid) -> Result<View> {
    Ok(task(activity, original)?.view())
}
pub(crate) fn list(activity: &Arc<NativeActivity>) -> Result<Vec<View>> {
    let tasks: Vec<_> = activity
        .lock()?
        .github_publication_credential_tasks
        .values()
        .cloned()
        .collect();
    Ok(tasks.iter().map(|task| task.view()).collect())
}
pub(crate) fn stop(activity: &Arc<NativeActivity>, original: Uuid) -> Result<()> {
    let control = activity
        .github_publication_credential_controls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&original)
        .cloned()
        .ok_or(UNAVAILABLE)?;
    control.stop();
    Ok(())
}
pub(crate) fn submit(
    activity: &Arc<NativeActivity>,
    original: Uuid,
    app: tauri::AppHandle,
) -> Result<View> {
    let task = task(activity, original)?;
    task.start(move |task, permit| {
        let (send, receive) = mpsc::sync_channel(1);
        let native_task = Arc::clone(task);
        app.run_on_main_thread(move || {
            let result = native_task.before_effect().and_then(|()| {
                crate::github_publication_credential_entry::enter(
                    &native_task.configuration,
                    permit,
                )
            });
            let _ = send.send(result);
        })
        .map_err(|_| UNAVAILABLE)?;
        receive.recv().map_err(|_| UNAVAILABLE)?
    })?;
    Ok(task.view())
}
impl Task {
    fn view(&self) -> View {
        let phase = self.control.phase();
        View {
            original: self.original,
            profile: codeswitch_orchestrator::external_connections::publication_profile::ADAPTER,
            connection: self.connection,
            owner: self.configuration.owner().into(),
            repository: self.configuration.repository().into(),
            phase,
            stopped: self.control.stopped(),
            thread_attached: self.attached.load(Ordering::Acquire),
            start_released: self.released.load(Ordering::Acquire),
            worker_returned: self.returned.load(Ordering::Acquire),
            registered_in_this_app: phase == SetupPhase::Registered && !self.control.stopped(),
            original_thread_joined: None,
        }
    }
    fn validate_sources(&self, runtime: &DesktopRuntime, inner: &Inner) -> Result<()> {
        if self.control.stopped() || self.returned.load(Ordering::Acquire) {
            return Err(UNAVAILABLE.into());
        }
        if !Arc::ptr_eq(self.resources.service(), &runtime.service)
            || !Arc::ptr_eq(self.resources.session(), &runtime.execution_session)
            || !Arc::ptr_eq(self.resources.blobs(), &runtime.blobs)
        {
            return Err(UNAVAILABLE.into());
        }
        super::runtime_inspection::same_leases(
            self.resources.application_lock(),
            &runtime._application_lock,
        )?;
        if inner.capture.is_some()
            || !inner
                .entries
                .get(&(Family::GithubPublicationCredential, self.original))
                .is_some_and(|e| {
                    e.generation == self.generation && e.attempted && e.state == State::Held
                })
            || !inner
                .resources
                .get(&(Family::GithubPublicationCredential, self.original))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
            || !inner
                .github_publication_credential_tasks
                .get(&self.original)
                .is_some_and(|t| std::ptr::eq(t.as_ref(), self))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    pub(super) fn validate_negative_sources(
        &self,
        runtime: &DesktopRuntime,
        inner: &Inner,
    ) -> Result<()> {
        if !Arc::ptr_eq(self.resources.service(), &runtime.service)
            || !Arc::ptr_eq(self.resources.session(), &runtime.execution_session)
            || !Arc::ptr_eq(self.resources.blobs(), &runtime.blobs)
        {
            return Err(UNAVAILABLE.into());
        }
        super::runtime_inspection::same_leases(
            self.resources.application_lock(),
            &runtime._application_lock,
        )?;
        if inner.capture.is_some()
            || !inner
                .entries
                .get(&(Family::GithubPublicationCredential, self.original))
                .is_some_and(|e| {
                    e.generation == self.generation
                        && e.attempted
                        && matches!(e.state, State::Held | State::ReturnedRecoveryRequired)
                })
            || !inner
                .resources
                .get(&(Family::GithubPublicationCredential, self.original))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
            || !inner
                .github_publication_credential_tasks
                .get(&self.original)
                .is_some_and(|t| std::ptr::eq(t.as_ref(), self))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    pub(super) fn consent_resources(
        &self,
        original: Uuid,
        project: Uuid,
    ) -> Result<(Weak<Mutex<DesktopRuntime>>, Arc<Resources>)> {
        Ok((
            self.runtime.clone(),
            self.resources
                .github_publication_consent(original, project)?,
        ))
    }
    pub(super) fn validate_consent_sources(
        &self,
        runtime: &DesktopRuntime,
        inner: &Inner,
    ) -> Result<()> {
        if self.control.stopped() || self.control.phase() != SetupPhase::Registered {
            return Err(UNAVAILABLE.into());
        }
        self.validate_negative_sources(runtime, inner)
    }
    pub(super) fn consent_source(
        &self,
    ) -> Result<codeswitch_orchestrator::external_connections::publication_setup::ConsentSource>
    {
        self.setup
            .lock()
            .map_err(|_| UNAVAILABLE)?
            .consent_source()
            .map_err(|_| UNAVAILABLE.into())
    }
    fn before_effect(&self) -> Result<()> {
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let runtime = runtime.lock().map_err(|_| UNAVAILABLE)?;
        let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
        let inner = activity.lock()?;
        self.validate_sources(&runtime, &inner)
    }
    fn add_native_credential(&self) -> Result<()> {
        // Runtime → setup → Store → activity. Never wait for the activity ledger
        // under Store: other workers may retain it while requesting Store access.
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let runtime = runtime.lock().map_err(|_| UNAVAILABLE)?;
        let mut setup = self.setup.lock().map_err(|_| UNAVAILABLE)?;
        let submission = setup.prepare_native_submission().map_err(|_| UNAVAILABLE)?;
        let activity = self.activity.upgrade().ok_or(UNAVAILABLE)?;
        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.validate_sources(&runtime, &inner)?;
        // All actual source, lease, Core, intent and closed-admission guards stay
        // held through this consuming fixed operation. Negative Stop is separate.
        submission.attempt().map_err(|_| UNAVAILABLE.into())
    }
    fn start(
        self: &Arc<Self>,
        entry: impl FnOnce(&Arc<Task>, EntryPermit) -> Result<EnteredCredential> + Send + 'static,
    ) -> Result<()> {
        if self.submitted.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        if let Err(error) = self.before_effect() {
            self.fail_before_thread();
            return Err(error);
        }
        let (release, wait) = mpsc::sync_channel(1);
        let task = Arc::clone(self);
        let handle = std::thread::Builder::new()
            .name("codeswitch-publication-credential".into())
            .spawn(move || {
                if wait.recv().is_err() {
                    task.finish(false);
                    return;
                }
                let success =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| task.run(entry)))
                        .is_ok_and(|r| r.is_ok());
                task.finish(success);
            })
            .map_err(|_| {
                self.fail_before_thread();
                UNAVAILABLE
            })?;
        *self.handle.lock().unwrap_or_else(|p| p.into_inner()) = Some(handle);
        self.attached.store(true, Ordering::Release);
        self.before_effect()?;
        self.released.store(true, Ordering::Release);
        release.send(()).map_err(|_| UNAVAILABLE)?;
        Ok(())
    }
    fn run(
        self: &Arc<Self>,
        entry: impl FnOnce(&Arc<Task>, EntryPermit) -> Result<EnteredCredential>,
    ) -> Result<()> {
        self.before_effect()?;
        let permit = self
            .setup
            .lock()
            .map_err(|_| UNAVAILABLE)?
            .begin_entry()
            .map_err(|_| UNAVAILABLE)?;
        self.before_effect()?;
        let entered = entry(self, permit)?;
        self.before_effect()?;
        self.setup
            .lock()
            .map_err(|_| UNAVAILABLE)?
            .retain_entry(entered)
            .map_err(|_| UNAVAILABLE)?;
        self.before_effect()?;
        self.add_native_credential()?;
        self.before_effect()?;
        self.setup
            .lock()
            .map_err(|_| UNAVAILABLE)?
            .register()
            .map_err(|_| UNAVAILABLE)?;
        self.before_effect()?;
        Ok(())
    }
    fn fail_before_thread(&self) {
        self.control.stop();
        if let Ok(setup) = self.setup.try_lock() {
            setup.recovery_required();
        }
        // There was no thread callback or join. Keep both observations false.
    }
    fn finish(&self, success: bool) {
        if !success {
            self.control.stop();
            if let Ok(setup) = self.setup.lock() {
                setup.recovery_required();
            }
        }
        self.returned.store(true, Ordering::Release);
        if let Some(activity) = self.activity.upgrade() {
            if let Ok(mut inner) = activity.lock() {
                if let Some(entry) = inner
                    .entries
                    .get_mut(&(Family::GithubPublicationCredential, self.original))
                {
                    if entry.generation == self.generation {
                        entry.state = State::ReturnedRecoveryRequired;
                    }
                }
                let _ = next(&mut inner);
            }
        }
        // No joins, OS settlement, erasure or slot reuse are inferred here.
    }
}
#[cfg(test)]
#[path = "native_activity_github_publication_credential_tests.rs"]
mod tests;

impl Task {
    pub(super) fn retain_publication_transport(&self,workflow:codeswitch_orchestrator::external_connections::publication_workflow::NativePublicationWorkflow)->Result<Arc<codeswitch_orchestrator::external_connections::publication_workflow::PublicationHttpOwner>>{
        let mut setup = self.setup.lock().map_err(|_| UNAVAILABLE)?;
        codeswitch_orchestrator::external_connections::publication_workflow::PublicationHttpOwner::retain(workflow,&mut setup).map_err(|_|UNAVAILABLE.into())
    }
}
