//! Original installed identity and its retained candidate-download child.
//! No enrollment, manifest acceptance, backup, replacement or launch authority.
use crate::{
    application_lock::ApplicationLockLease,
    native_activity::{release_update::Original, NativeActivity},
};
use codeswitch_orchestrator::{
    execution::CoreSession,
    release_update::{ArtifactStageStop, InstalledIdentityVerifier, InstalledReleaseObservation},
    service::CoordinatorService,
};
use codeswitch_storage::BlobStore;
use serde::Serialize;
use std::{
    sync::{Arc, Mutex, TryLockError, Weak},
    thread::{self, JoinHandle},
    time::Duration,
};
use uuid::Uuid;

#[path = "release_update_planning.rs"]
pub(crate) mod planning;

#[path = "release_update_download.rs"]
pub(crate) mod download;

type Result<T> = std::result::Result<T, String>;
const UNAVAILABLE: &str =
    "The original release verification is unavailable; its retained scope requires recovery.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Stage {
    NotStarted,
    Verifying,
    PublisherUnprovisioned,
    VerifiedAwaitingRollout,
    StoppedRecoveryRequired,
    RecoveryRequired,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    pub request_id: Uuid,
    pub stage: Stage,
    pub original_thread_joined: bool,
    pub observation: Option<InstalledReleaseObservation>,
    pub observation_is_historical: bool,
    pub activity_settled: bool,
    pub download_available: bool,
    pub installation_available: bool,
}
impl Status {
    fn new(request_id: Uuid, stage: Stage) -> Self {
        Self {
            request_id,
            stage,
            original_thread_joined: false,
            observation: None,
            observation_is_historical: true,
            activity_settled: false,
            download_available: false,
            installation_available: false,
        }
    }
}
#[derive(Default)]
struct ThreadState {
    attempted: bool,
    original: Option<JoinHandle<()>>,
    joined: bool,
    joining: bool,
    join_owner: Option<Arc<worker::JoinOwner>>,
    join_observer: Option<tauri::async_runtime::JoinHandle<()>>,
    failed: bool,
}
#[derive(Default)]
struct VerificationState {
    attempted: bool,
    original: Option<Arc<Mutex<InstalledIdentityVerifier<'static>>>>,
}
/// Retained independently by the activity Resources before the worker exists.
/// Exact service/Core/blob/paired lease owners have no backlink to this slot.
/// Poison does not remove the verifier or original thread handle.
pub(crate) struct RetainedIdentity {
    request: Uuid,
    service: Arc<CoordinatorService>,
    core: Arc<CoreSession>,
    _blobs: Arc<BlobStore>,
    _application_lock: ApplicationLockLease,
    stop: ArtifactStageStop,
    thread: Mutex<ThreadState>,
    verification: Mutex<VerificationState>,
    status: Mutex<Status>,
}
impl RetainedIdentity {
    pub(crate) fn new(
        request: Uuid,
        service: Arc<CoordinatorService>,
        core: Arc<CoreSession>,
        blobs: Arc<BlobStore>,
        application_lock: ApplicationLockLease,
        stop: ArtifactStageStop,
    ) -> Arc<Self> {
        Arc::new(Self {
            request,
            service,
            core,
            _blobs: blobs,
            _application_lock: application_lock,
            stop,
            thread: Mutex::new(ThreadState::default()),
            verification: Mutex::new(VerificationState::default()),
            status: Mutex::new(Status::new(request, Stage::Verifying)),
        })
    }
    pub(crate) fn request_id(&self) -> Uuid {
        self.request
    }
    pub(crate) fn matches_sources(
        &self,
        service: &Arc<CoordinatorService>,
        core: &Arc<CoreSession>,
        blobs: &Arc<BlobStore>,
    ) -> bool {
        Arc::ptr_eq(&self.service, service)
            && Arc::ptr_eq(&self.core, core)
            && Arc::ptr_eq(&self._blobs, blobs)
    }
    pub(crate) fn start(self: &Arc<Self>) -> Result<()> {
        let mut thread = self.thread.lock().map_err(|_| UNAVAILABLE)?;
        if thread.attempted {
            return Err(UNAVAILABLE.into());
        }
        thread.attempted = true; // Before queue/spawn; no lost handoff can retry.
        let original = Arc::downgrade(self);
        let (release, wait) = std::sync::mpsc::sync_channel(0);
        match thread::Builder::new()
            .name("release-identity-original".into())
            .spawn(move || {
                if wait.recv().is_ok() {
                    Self::work(original);
                }
            }) {
            Ok(handle) => thread.original = Some(handle),
            Err(_) => {
                thread.failed = true;
                return Err(UNAVAILABLE.into());
            }
        }
        // Caller retains the original activity gate through this latch. Store
        // and runtime guards are absent; native verification has not run yet.
        worker::before_release(&thread);
        if release.send(()).is_err() {
            thread.failed = true;
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn work(original: Weak<Self>) {
        let Some(slot) = original.upgrade() else {
            return;
        };
        let _panic_stop = PanicStop(Arc::downgrade(&slot));
        // The slot is already kept by activity Resources. No strong backlink
        // to the broker/ledger or self-referential Store borrow is introduced.
        loop {
            let result = slot.step();
            // After step releases its mutex, this closes the race with a Stop
            // that set the atomic token while its try_lock could not enter.
            slot.cancel_original_if_requested();
            match result {
                Ok(Some(observation)) => {
                    slot.report(Stage::VerifiedAwaitingRollout, Some(observation));
                    return;
                }
                Ok(None) => thread::sleep(Duration::from_millis(20)),
                Err(stage) => {
                    slot.stop.cancel();
                    slot.cancel_original_if_requested();
                    slot.report(stage, None);
                    return;
                }
            }
        }
    }
    fn step(&self) -> std::result::Result<Option<InstalledReleaseObservation>, Stage> {
        if self.stop.is_cancelled() {
            return Err(Stage::StoppedRecoveryRequired);
        }
        let mut state = self
            .verification
            .lock()
            .map_err(|_| Stage::RecoveryRequired)?;
        if !state.attempted {
            state.attempted = true;
            // A readiness reason is display only; the actual constructor still
            // uses fixed production trust and refuses before app inspection.
            let publisher = InstalledIdentityVerifier::production_publisher_provisioned();
            state.original = Some(Arc::new(Mutex::new(
                InstalledIdentityVerifier::prepare_owned(
                    Arc::clone(&self.service),
                    &self.core,
                    self.request,
                    self.stop.clone(),
                )
                .map_err(|_| {
                    if publisher {
                        Stage::RecoveryRequired
                    } else {
                        Stage::PublisherUnprovisioned
                    }
                })?,
            )));
        }
        let mut original = state
            .original
            .as_ref()
            .ok_or(Stage::RecoveryRequired)?
            .lock()
            .map_err(|_| Stage::RecoveryRequired)?;
        if !original.step().map_err(|_| Stage::RecoveryRequired)? {
            return Ok(None);
        }
        let observed = original
            .verified()
            .map_err(|_| Stage::RecoveryRequired)?
            .observation()
            .map_err(|_| Stage::RecoveryRequired)?;
        Ok(Some(observed))
    }
    fn report(&self, stage: Stage, observation: Option<InstalledReleaseObservation>) {
        if let Ok(mut status) = self.status.lock() {
            status.stage = stage;
            status.observation = observation;
        }
    }
    fn cancel_original_if_requested(&self) {
        if !self.stop.is_cancelled() {
            return;
        }
        let original = {
            let state = match self.verification.try_lock() {
                Ok(state) => state,
                Err(TryLockError::Poisoned(error)) => error.into_inner(),
                Err(TryLockError::WouldBlock) => return,
            };
            state.original.as_ref().cloned()
        };
        // Poison is allowed only for original negative cancellation. It never
        // reopens verification, reports success or releases any activity owner.
        // Each explicit Stop/worker cancellation makes one nonblocking cleanup
        // observation of the same retained children. No constructor, replay,
        // wait loop or outcome/settlement promotion follows this observation.
        if let Some(original) = original {
            let mut original = match original.try_lock() {
                Ok(original) => original,
                Err(TryLockError::Poisoned(error)) => error.into_inner(),
                Err(TryLockError::WouldBlock) => return,
            };
            original.stop();
            let _ = original.poll_cleanup(); // Errors keep exact owners unresolved.
        }
    }
    fn inspect(&self) -> Result<Status> {
        // Completion metadata cannot substitute for the actual retained handle.
        // Status polls the retained observer; even finished workers may run TLS cleanup.
        let thread = worker::observe(&self.thread)?;
        if thread.failed {
            self.stop.cancel();
        }
        let mut status = self.status.lock().map_err(|_| UNAVAILABLE)?.clone();
        status.original_thread_joined = thread.joined;
        if !thread.attempted || thread.failed || (!thread.present && !thread.joined) {
            status.stage = Stage::RecoveryRequired;
            status.observation = None;
        } else if !thread.joined {
            status.stage = if self.stop.is_cancelled() {
                Stage::StoppedRecoveryRequired
            } else {
                Stage::Verifying
            };
            status.observation = None;
        } else if self.stop.is_cancelled() && status.stage == Stage::VerifiedAwaitingRollout {
            status.stage = Stage::StoppedRecoveryRequired;
            status.observation = None;
        }
        Ok(status)
    }
}
struct PanicStop(Weak<RetainedIdentity>);
impl Drop for PanicStop {
    fn drop(&mut self) {
        if thread::panicking() {
            if let Some(original) = self.0.upgrade() {
                original.stop.cancel();
                original.cancel_original_if_requested();
            }
        }
    }
}

struct BrokerState {
    attempted: bool,
    original: Option<Original>,
}
pub(crate) struct ReleaseUpdateBroker {
    request: Uuid,
    activity: Arc<NativeActivity>,
    stop: ArtifactStageStop,
    state: Mutex<BrokerState>,
    download_request: Uuid,
    download_stop: ArtifactStageStop,
    download: Mutex<download::DownloadState>,
}
impl ReleaseUpdateBroker {
    /// Native app setup mints this UUID once. Renderer input cannot select it.
    pub(crate) fn new(activity: Arc<NativeActivity>) -> Self {
        Self {
            request: Uuid::new_v4(),
            download_request: Uuid::new_v4(),
            download_stop: ArtifactStageStop::default(),
            download: Mutex::new(download::DownloadState::default()),
            activity,
            stop: ArtifactStageStop::default(),
            state: Mutex::new(BrokerState {
                attempted: false,
                original: None,
            }),
        }
    }
    fn begin(&self, runtime: &Arc<Mutex<crate::DesktopRuntime>>) -> Result<Status> {
        let mut state = self.state.lock().map_err(|_| UNAVAILABLE)?;
        if !state.attempted {
            state.attempted = true;
            state.original = Some(Original::retain(
                &self.activity,
                self.request,
                runtime,
                self.stop.clone(),
            )?);
            state.original.as_ref().ok_or(UNAVAILABLE)?.start()?;
        }
        drop(state);
        self.inspect()
    }
    fn inspect(&self) -> Result<Status> {
        let (slot, attempted) = {
            let state = self.state.lock().map_err(|_| UNAVAILABLE)?;
            (
                state
                    .original
                    .as_ref()
                    .map(|original| Arc::clone(original.slot())),
                state.attempted,
            )
        };
        match slot {
            Some(slot) => slot.inspect(),
            None => Ok(Status::new(
                self.request,
                if attempted {
                    Stage::RecoveryRequired
                } else {
                    Stage::NotStarted
                },
            )),
        }
    }
    fn cancel(&self, request: Uuid) -> Result<Status> {
        if request != self.request {
            return Err(UNAVAILABLE.into());
        }
        self.stop.cancel(); // Independent from runtime/Store/verifier locks.
        match self.state.try_lock() {
            Ok(state) => {
                if let Some(original) = &state.original {
                    original.slot().cancel_original_if_requested();
                }
            }
            Err(TryLockError::Poisoned(error)) => {
                if let Some(original) = &error.into_inner().original {
                    original.slot().cancel_original_if_requested();
                }
            }
            Err(TryLockError::WouldBlock) => {}
        }
        // The Stop acknowledgment is requested-only. Do not call inspect here:
        // begin may hold the broker mutex while waiting on the native runtime,
        // and neither status locks nor an original join may delay cancellation.
        Ok(Status::new(self.request, Stage::StoppedRecoveryRequired))
    }
}
impl Drop for ReleaseUpdateBroker {
    fn drop(&mut self) {
        self.download_stop.cancel();
        self.request_download_cleanup();
        self.stop.cancel();
        let state = self
            .state
            .get_mut()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(original) = &state.original {
            original.slot().cancel_original_if_requested();
        }
    }
}

#[tauri::command]
pub(crate) async fn begin_release_identity_verification(
    state: tauri::State<'_, crate::DesktopState>,
) -> Result<Status> {
    let runtime = state.startup.runtime()?;
    state.release_updates.begin(&runtime)
}
#[tauri::command]
pub(crate) fn get_release_identity_verification(
    state: tauri::State<'_, crate::DesktopState>,
) -> Result<Status> {
    state.release_updates.inspect()
}
#[tauri::command]
pub(crate) fn stop_release_identity_verification(
    state: tauri::State<'_, crate::DesktopState>,
    request_id: Uuid,
) -> Result<Status> {
    state.release_updates.cancel(request_id)
}

#[cfg(test)]
#[path = "release_update_broker_tests.rs"]
mod tests;

#[path = "release_update_worker.rs"]
mod worker;

#[cfg(test)]
#[path = "release_update_cleanup_tests.rs"]
mod cleanup_tests;
