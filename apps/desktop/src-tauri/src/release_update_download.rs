//! Original candidate transfer only. This worker keeps the borrowed native
//! transfer on its stack for exact terminal recovery; no install/launch exists.
use super::*;
use codeswitch_orchestrator::release_update::{
    ArtifactStageReceipt, ArtifactStageStatus, OriginalReleaseDownload,
};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
#[path = "release_update_preparation.rs"]
pub(crate) mod preparation;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum DownloadStage {
    NotStarted,
    Preparing,
    Downloading,
    StagedAwaitingVerification,
    StopRequested,
    RecoveryRequired,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DownloadStatus {
    request_id: Uuid,
    stage: DownloadStage,
    receipt: Option<ArtifactStageReceipt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    preparation: Option<preparation::PreparationStatus>,
    original_thread_joined: bool,
    observation_is_historical: bool,
    activity_settled: bool,
    installation_available: bool,
}
impl DownloadStatus {
    fn new(request: Uuid, stage: DownloadStage) -> Self {
        Self {
            request_id: request,
            stage,
            receipt: None,
            preparation: None,
            original_thread_joined: false,
            observation_is_historical: true,
            activity_settled: false,
            installation_available: false,
        }
    }
}
enum Work {
    PrepareOriginal,
    RecoverOriginal,
    NegativeCleanup,
}

/// Resources retain this before spawn. No activity/runtime/controller backlink.
/// The worker retains actual native contexts without holding a strong Self Arc.
pub(crate) struct RetainedDownload {
    request: Uuid,
    identity: Arc<RetainedIdentity>,
    service: Arc<CoordinatorService>,
    core: Arc<CoreSession>,
    blobs: Arc<BlobStore>,
    application_lock: ApplicationLockLease,
    stop: ArtifactStageStop,
    thread: Mutex<ThreadState>,
    commands: Mutex<Option<SyncSender<Work>>>,
    status: Mutex<DownloadStatus>,
}
impl RetainedDownload {
    pub(crate) fn new(
        request: Uuid,
        identity: Arc<RetainedIdentity>,
        service: Arc<CoordinatorService>,
        core: Arc<CoreSession>,
        blobs: Arc<BlobStore>,
        application_lock: ApplicationLockLease,
        stop: ArtifactStageStop,
    ) -> Arc<Self> {
        Arc::new(Self {
            request,
            identity,
            service,
            core,
            blobs,
            application_lock,
            stop,
            thread: Mutex::new(ThreadState::default()),
            commands: Mutex::new(None),
            status: Mutex::new(DownloadStatus::new(request, DownloadStage::Preparing)),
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
            && Arc::ptr_eq(&self.blobs, blobs)
            && self.identity.matches_sources(service, core, blobs)
    }
    fn start(self: &Arc<Self>) -> Result<()> {
        let mut thread = self.thread.lock().map_err(|_| UNAVAILABLE)?;
        if thread.attempted {
            return Err(UNAVAILABLE.into());
        }
        thread.attempted = true;
        let (send, receive) = mpsc::sync_channel(1);
        *self.commands.lock().map_err(|_| UNAVAILABLE)? = Some(send);
        let (permit, begin) = mpsc::sync_channel(0);
        let weak = Arc::downgrade(self);
        let handle = thread::Builder::new()
            .name("release-download-original".into())
            .spawn(move || {
                if begin.recv().is_ok() {
                    Self::work(weak, receive);
                }
            })
            .map_err(|_| {
                thread.failed = true;
                UNAVAILABLE
            })?;
        thread.original = Some(handle); // Actual handle retained before worker entry.
        if permit.send(()).is_err() {
            thread.failed = true;
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn report(weak: &Weak<Self>, stage: DownloadStage, receipt: Option<ArtifactStageReceipt>) {
        let Some(owner) = weak.upgrade() else {
            return;
        };
        let Ok(mut status) = owner.status.lock() else {
            return;
        };
        status.stage = stage;
        status.receipt = receipt;
    }
    fn outcome(weak: &Weak<Self>, result: codeswitch_orchestrator::Result<ArtifactStageReceipt>) {
        match result {
            Ok(receipt) => {
                let stage = if receipt.status == ArtifactStageStatus::Verified {
                    DownloadStage::StagedAwaitingVerification
                } else {
                    DownloadStage::RecoveryRequired
                };
                Self::report(weak, stage, Some(receipt));
            }
            Err(_) => Self::report(weak, DownloadStage::RecoveryRequired, None),
        }
    }
    fn work(weak: Weak<Self>, receive: Receiver<Work>) {
        let Some(slot) = weak.upgrade() else {
            return;
        };
        // Keep the original blob and paired lock owners through the whole native
        // scope too. They are custody, never a quiescence or rollout assertion.
        let _blobs = Arc::clone(&slot.blobs);
        let _locks = match slot.application_lock.try_clone() {
            Ok(value) => value,
            Err(_) => {
                Self::report(&weak, DownloadStage::RecoveryRequired, None);
                return;
            }
        };
        let prepared = slot.prepare();
        drop(slot); // Task -> JoinHandle -> worker has no strong Task cycle.
        let Ok(mut context) = prepared else {
            Self::report(&weak, DownloadStage::RecoveryRequired, None);
            return;
        };
        let result = context.with_original_owner(|original| {
            Self::report(&weak, DownloadStage::Downloading, None);
            let first = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| original.run()));
            match first {
                Ok(value) => Self::outcome(&weak, value),
                Err(_) => {
                    original.stop_handle().cancel();
                    Self::report(&weak, DownloadStage::RecoveryRequired, None);
                }
            }
            // No second run. Only this same retained owner can reconcile its
            // frozen terminal bytes or cancel/poll its original DNS child.
            while let Ok(work) = receive.recv() {
                if matches!(work, Work::PrepareOriginal) {
                    // This nested scope retains the actual borrowed preparation.
                    // No later command can return to the transfer or remint it.
                    preparation::retain_original(&weak, original, &receive);
                    break;
                }
                let value = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match work {
                    Work::PrepareOriginal => unreachable!("handled above"),
                    Work::RecoverOriginal => original.recover_original_result(),
                    Work::NegativeCleanup => {
                        let value = original.stop();
                        let _ = original.poll_cleanup();
                        value
                    }
                }));
                match value {
                    Ok(value) => Self::outcome(&weak, value),
                    Err(_) => {
                        original.stop_handle().cancel();
                        Self::report(&weak, DownloadStage::RecoveryRequired, None);
                    }
                }
            }
            original.stop_handle().cancel();
        });
        if result.is_err() {
            Self::report(&weak, DownloadStage::RecoveryRequired, None);
        }
    }
    fn prepare(&self) -> Result<OriginalReleaseDownload> {
        // Observation alone is insufficient: verify actual original handle join.
        self.identity.inspect()?;
        {
            let thread = self.identity.thread.lock().map_err(|_| UNAVAILABLE)?;
            if !thread.attempted || !thread.joined || thread.failed || thread.original.is_some() {
                return Err(UNAVAILABLE.into());
            }
        }
        if self.stop.is_cancelled() || !self.matches_sources(&self.service, &self.core, &self.blobs)
        {
            return Err(UNAVAILABLE.into());
        }
        let ApplicationLockLease::Retained {
            base,
            selected: None,
        } = &self.application_lock
        else {
            return Err(UNAVAILABLE.into());
        };
        let verifier = self
            .identity
            .verification
            .lock()
            .map_err(|_| UNAVAILABLE)?
            .original
            .as_ref()
            .cloned()
            .ok_or(UNAVAILABLE)?;
        OriginalReleaseDownload::prepare(
            Arc::clone(&self.service),
            Arc::clone(&self.core),
            base.try_clone().map_err(|_| UNAVAILABLE)?,
            verifier,
            self.request,
            self.stop.clone(),
        )
        .map_err(|_| UNAVAILABLE.into())
    }
    fn send(&self, work: Work) -> Result<()> {
        let commands = self.commands.try_lock().map_err(|_| UNAVAILABLE)?;
        match commands.as_ref().ok_or(UNAVAILABLE)?.try_send(work) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => Err(UNAVAILABLE.into()),
        }
    }
    fn inspect(&self) -> Result<DownloadStatus> {
        let mut thread = self.thread.lock().map_err(|_| UNAVAILABLE)?;
        if thread
            .original
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
        {
            let original = thread.original.take().ok_or(UNAVAILABLE)?;
            thread.joined = true;
            if original.join().is_err() {
                thread.failed = true;
                self.stop.cancel();
            }
        }
        let mut value = self.status.lock().map_err(|_| UNAVAILABLE)?.clone();
        value.original_thread_joined = thread.joined;
        if thread.failed || (thread.attempted && !thread.joined && thread.original.is_none()) {
            value.stage = DownloadStage::RecoveryRequired;
            if let Some(preparation) = value.preparation.as_mut() {
                preparation.original_thread_unavailable();
            }
        }
        if self.stop.is_cancelled() {
            value.stage = DownloadStage::StopRequested;
        }
        Ok(value)
    }
}

#[derive(Default)]
pub(super) struct DownloadState {
    attempted: bool,
    original: Option<crate::native_activity::release_download::Original>,
}
impl ReleaseUpdateBroker {
    fn begin_download(
        &self,
        runtime: &Arc<Mutex<crate::DesktopRuntime>>,
    ) -> Result<DownloadStatus> {
        let mut download = self.download.lock().map_err(|_| UNAVAILABLE)?;
        if !download.attempted {
            download.attempted = true;
            let state = self.state.lock().map_err(|_| UNAVAILABLE)?;
            let identity = state.original.as_ref().ok_or(UNAVAILABLE)?.slot();
            let original = crate::native_activity::release_download::Original::retain(
                &self.activity,
                self.download_request,
                runtime,
                identity,
                self.download_stop.clone(),
            )?;
            download.original = Some(original);
            download
                .original
                .as_ref()
                .ok_or(UNAVAILABLE)?
                .slot()
                .start()?;
        }
        drop(download);
        self.inspect_download()
    }
    pub(super) fn request_download_cleanup(&self) {
        let state = match self.download.try_lock() {
            Ok(state) => state,
            Err(TryLockError::Poisoned(error)) => error.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        if let Some(original) = &state.original {
            let _ = original.slot().send(Work::NegativeCleanup);
        }
    }
    fn inspect_download(&self) -> Result<DownloadStatus> {
        let state = self.download.lock().map_err(|_| UNAVAILABLE)?;
        match &state.original {
            Some(original) => original.slot().inspect(),
            None => Ok(DownloadStatus::new(
                self.download_request,
                if state.attempted {
                    DownloadStage::RecoveryRequired
                } else {
                    DownloadStage::NotStarted
                },
            )),
        }
    }
    fn stop_download(&self, request: Uuid) -> Result<DownloadStatus> {
        if request != self.download_request {
            return Err(UNAVAILABLE.into());
        }
        self.download_stop.cancel(); // No runtime/dispatch/status lock can delay Stop.
        self.request_download_cleanup();
        Ok(DownloadStatus::new(request, DownloadStage::StopRequested))
    }
    fn recover_download(&self, request: Uuid) -> Result<DownloadStatus> {
        if request != self.download_request {
            return Err(UNAVAILABLE.into());
        }
        let state = self.download.lock().map_err(|_| UNAVAILABLE)?;
        state
            .original
            .as_ref()
            .ok_or(UNAVAILABLE)?
            .slot()
            .send(Work::RecoverOriginal)?;
        drop(state);
        self.inspect_download()
    }
}

#[tauri::command]
pub(crate) async fn begin_release_candidate_download(
    state: tauri::State<'_, crate::DesktopState>,
    request_id: Uuid,
) -> Result<DownloadStatus> {
    if request_id != state.release_updates.download_request {
        return Err(UNAVAILABLE.into());
    }
    let runtime = state.startup.runtime()?;
    state.release_updates.begin_download(&runtime)
}
#[tauri::command]
pub(crate) fn get_release_candidate_download(
    state: tauri::State<'_, crate::DesktopState>,
) -> Result<DownloadStatus> {
    state.release_updates.inspect_download()
}
#[tauri::command]
pub(crate) fn stop_release_candidate_download(
    state: tauri::State<'_, crate::DesktopState>,
    request_id: Uuid,
) -> Result<DownloadStatus> {
    state.release_updates.stop_download(request_id)
}
#[tauri::command]
pub(crate) fn recover_release_candidate_download(
    state: tauri::State<'_, crate::DesktopState>,
    request_id: Uuid,
) -> Result<DownloadStatus> {
    state.release_updates.recover_download(request_id)
}

#[cfg(test)]
#[path = "release_update_download_tests.rs"]
mod tests;
