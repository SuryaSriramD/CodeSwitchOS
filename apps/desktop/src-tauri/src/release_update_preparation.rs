//! Original extraction and fixed verification on the existing download thread.
//! Receipts/status are historical. No install, launch, approval or new worker.
use super::*;
use codeswitch_orchestrator::release_update::{
    BundlePreparationReceipt, BundlePreparationStatus, ReleaseDownload,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum PreparationStage {
    Preparing,
    Verified,
    RecoveryRequired,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PreparationStatus {
    stage: PreparationStage,
    receipt: Option<BundlePreparationReceipt>,
    // The presence of this original claim is sticky even when no command was
    // delivered. It is not permission to retry enqueue or construct an owner.
    original_claimed: bool,
    execution_available: bool,
}
impl PreparationStatus {
    pub(super) fn original_thread_unavailable(&mut self) {
        self.stage = PreparationStage::RecoveryRequired;
    }

    fn claimed() -> Self {
        Self {
            stage: PreparationStage::Preparing,
            receipt: None,
            original_claimed: true,
            execution_available: false,
        }
    }
}
fn report(
    weak: &Weak<RetainedDownload>,
    result: codeswitch_orchestrator::Result<BundlePreparationReceipt>,
) {
    let Some(slot) = weak.upgrade() else { return };
    let Ok(mut status) = slot.status.lock() else {
        return;
    };
    let Some(preparation) = status.preparation.as_mut() else {
        return;
    };
    match result {
        Ok(receipt) if receipt.request_id == slot.request && !receipt.execution_available => {
            preparation.stage = if receipt.status == BundlePreparationStatus::Verified {
                PreparationStage::Verified
            } else {
                PreparationStage::RecoveryRequired
            };
            preparation.receipt = Some(receipt);
        }
        _ => preparation.stage = PreparationStage::RecoveryRequired,
    }
    // The original download receipt is deliberately retained unchanged. A new
    // preparation failure cannot rewrite the historical transfer observation.
}
fn refused() -> codeswitch_orchestrator::Error {
    codeswitch_orchestrator::Error::Permission(UNAVAILABLE.into())
}

pub(super) fn retain_original(
    weak: &Weak<RetainedDownload>,
    download: &mut ReleaseDownload<'_>,
    receive: &Receiver<Work>,
) {
    // Claim/enqueue happened on the original slot. Missing production trust or
    // a constructor failure consumes it permanently; neither permits a retry.
    let mut preparation = match download.prepare_original_bundle() {
        Ok(value) => value,
        Err(error) => {
            report(weak, Err(error));
            return;
        }
    };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| preparation.run()));
    match result {
        Ok(value) => report(weak, value),
        Err(_) => {
            preparation.stop_handle().cancel();
            report(weak, Err(refused()));
        }
    }
    while let Ok(work) = receive.recv() {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match work {
            Work::PrepareOriginal => Err(refused()), // Never a second run/constructor.
            Work::RecoverOriginal => preparation.recover_original_result(),
            Work::NegativeCleanup => {
                let receipt = preparation.stop();
                let _ = preparation.poll_cleanup();
                receipt
            }
        }));
        match result {
            Ok(value) => report(weak, value),
            Err(_) => {
                preparation.stop_handle().cancel();
                report(weak, Err(refused()));
            }
        }
    }
    preparation.stop_handle().cancel();
}
impl RetainedDownload {
    fn request_preparation(&self) -> Result<()> {
        if self.stop.is_cancelled() {
            return Err(UNAVAILABLE.into());
        }
        let thread = self.thread.try_lock().map_err(|_| UNAVAILABLE)?;
        if !thread.attempted
            || thread.joined
            || thread.failed
            || thread.original.as_ref().is_none_or(JoinHandle::is_finished)
        {
            return Err(UNAVAILABLE.into());
        }
        let mut status = self.status.try_lock().map_err(|_| UNAVAILABLE)?;
        if status.preparation.is_some() {
            return Ok(()); // Exact original duplicate is status-only, no enqueue.
        }
        if status.stage != DownloadStage::StagedAwaitingVerification
            || !status.receipt.as_ref().is_some_and(|r| {
                r.request_id == self.request
                    && r.status == ArtifactStageStatus::Verified
                    && !r.execution_available
            })
        {
            return Err(UNAVAILABLE.into());
        }
        status.preparation = Some(PreparationStatus::claimed()); // Before enqueue.
        if self.send(Work::PrepareOriginal).is_err() {
            status
                .preparation
                .as_mut()
                .expect("original preparation claim")
                .stage = PreparationStage::RecoveryRequired;
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
}
impl ReleaseUpdateBroker {
    fn prepare_download(&self, request: Uuid) -> Result<DownloadStatus> {
        if request != self.download_request {
            return Err(UNAVAILABLE.into());
        }
        let state = self.download.lock().map_err(|_| UNAVAILABLE)?;
        state
            .original
            .as_ref()
            .ok_or(UNAVAILABLE)?
            .slot()
            .request_preparation()?;
        drop(state);
        self.inspect_download()
    }
}
#[tauri::command]
pub(crate) fn prepare_release_candidate_bundle(
    state: tauri::State<'_, crate::DesktopState>,
    request_id: Uuid,
) -> Result<DownloadStatus> {
    state.release_updates.prepare_download(request_id)
}

#[cfg(test)]
#[path = "release_update_preparation_tests.rs"]
mod tests;
