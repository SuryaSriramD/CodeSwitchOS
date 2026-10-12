//! Queue/lost-handoff and negative binding fixtures only. A synthetic status
//! below permits testing scheduling, never creates a signed native owner.
use super::*;
use crate::native_activity::resources::tests::Fixture;

struct Queued {
    _fixture: Fixture,
    slot: Arc<RetainedDownload>,
    receive: Receiver<Work>,
    exit: Option<SyncSender<()>>,
}
impl Queued {
    fn new() -> Self {
        let fixture = Fixture::new();
        let identity = RetainedIdentity::new(
            Uuid::new_v4(),
            Arc::clone(&fixture.service),
            Arc::clone(&fixture.session),
            Arc::clone(&fixture.blobs),
            fixture.lease.try_clone().unwrap(),
            ArtifactStageStop::default(),
        );
        let slot = RetainedDownload::new(
            Uuid::new_v4(),
            identity,
            Arc::clone(&fixture.service),
            Arc::clone(&fixture.session),
            Arc::clone(&fixture.blobs),
            fixture.lease.try_clone().unwrap(),
            ArtifactStageStop::default(),
        );
        // This actual retained waiting thread has no BundlePreparation or
        // transport. It lets the test inspect the one-command handoff itself.
        let (exit, wait) = mpsc::sync_channel(1);
        let handle = thread::spawn(move || {
            let _ = wait.recv();
        });
        {
            let mut state = slot.thread.lock().unwrap();
            state.attempted = true;
            state.original = Some(handle);
        }
        let (send, receive) = mpsc::sync_channel(1);
        *slot.commands.lock().unwrap() = Some(send);
        {
            let mut status = slot.status.lock().unwrap();
            status.stage = DownloadStage::StagedAwaitingVerification;
            status.receipt = Some(ArtifactStageReceipt {
                request_id: slot.request,
                revision: 2,
                intent_digest: "a".repeat(64),
                status: ArtifactStageStatus::Verified,
                expected_artifact_sha256: "b".repeat(64),
                expected_artifact_bytes: 1,
                bytes_acknowledged: 1,
                observed_sha256: Some("b".repeat(64)),
                file: Some(
                    codeswitch_orchestrator::release_update::StagedFileObservation {
                        device: 1,
                        inode: 2,
                        bytes: 1,
                    },
                ),
                observed_at_ms: 1,
                execution_available: false,
            });
        }
        Self {
            _fixture: fixture,
            slot,
            receive,
            exit: Some(exit),
        }
    }
}
impl Drop for Queued {
    fn drop(&mut self) {
        if let Some(exit) = self.exit.take() {
            let _ = exit.send(());
        }
        let handle = self.slot.thread.lock().unwrap().original.take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }
}
#[test]
fn repeated_prepare_click_only_enqueues_one_original_and_keeps_download_receipt() {
    let q = Queued::new();
    let receipt = q.slot.status.lock().unwrap().receipt.clone();
    q.slot.request_preparation().unwrap();
    for _ in 0..3 {
        q.slot.request_preparation().unwrap();
    }
    assert!(matches!(
        q.receive.try_recv().unwrap(),
        Work::PrepareOriginal
    ));
    assert!(q.receive.try_recv().is_err());
    let status = q.slot.status.lock().unwrap();
    assert_eq!(status.receipt, receipt);
    assert!(status.preparation.as_ref().unwrap().original_claimed);
    assert!(!status.preparation.as_ref().unwrap().execution_available);
    assert!(!status.installation_available && !status.activity_settled);
    // Even this fabricated success display cannot create the missing actual
    // installed verifier or transfer owner.
    drop(status);
    assert!(q.slot.prepare().is_err());
}
#[test]
fn lost_enqueue_is_spent_even_after_a_channel_becomes_available() {
    let q = Queued::new();
    q.slot.send(Work::RecoverOriginal).unwrap(); // Occupy the exact bounded queue.
    assert!(q.slot.request_preparation().is_err());
    assert!(matches!(
        q.receive.try_recv().unwrap(),
        Work::RecoverOriginal
    ));
    q.slot.request_preparation().unwrap(); // Read-only duplicate, no resend.
    assert!(q.receive.try_recv().is_err());
    let status = q.slot.status.lock().unwrap();
    let prep = status.preparation.as_ref().unwrap();
    assert!(prep.original_claimed);
    assert_eq!(prep.stage, PreparationStage::RecoveryRequired);
}
#[test]
fn wrong_receipt_or_negative_stop_never_enqueues_a_preparation() {
    for stopped in [false, true] {
        let q = Queued::new();
        if stopped {
            q.slot.stop.cancel();
        } else {
            q.slot
                .status
                .lock()
                .unwrap()
                .receipt
                .as_mut()
                .unwrap()
                .request_id = Uuid::new_v4();
        }
        assert!(q.slot.request_preparation().is_err());
        assert!(q.receive.try_recv().is_err());
        assert!(q.slot.status.lock().unwrap().preparation.is_none());
    }
}
#[test]
fn preparation_failure_preserves_frozen_transfer_and_foreign_observation_never_verifies() {
    let q = Queued::new();
    let original = q.slot.status.lock().unwrap().receipt.clone();
    q.slot.request_preparation().unwrap();
    let weak = Arc::downgrade(&q.slot);
    report(
        &weak,
        Ok(BundlePreparationReceipt {
            request_id: Uuid::new_v4(),
            revision: 2,
            intent_digest: "c".repeat(64),
            status: BundlePreparationStatus::Verified,
            tree: None,
            completed_checks: 6,
            failure: None,
            observed_at_ms: 2,
            execution_available: false,
        }),
    );
    let status = q.slot.status.lock().unwrap();
    assert_eq!(status.receipt, original);
    let prep = status.preparation.as_ref().unwrap();
    assert_eq!(prep.stage, PreparationStage::RecoveryRequired);
    assert!(prep.receipt.is_none());
    drop(status);
    assert!(q.slot.prepare().is_err());
}
#[test]
fn preparation_request_before_native_download_and_foreign_id_cannot_extract_runtime() {
    let activity = NativeActivity::new();
    let broker = ReleaseUpdateBroker::new(Arc::clone(&activity));
    assert!(broker.prepare_download(Uuid::new_v4()).is_err());
    assert!(broker.prepare_download(broker.download_request).is_err());
    let status = broker.inspect_download().unwrap();
    assert_eq!(status.stage, DownloadStage::NotStarted);
    assert!(status.preparation.is_none());
    assert!(activity
        .collect()
        .unwrap()
        .observe()
        .unwrap()
        .entries()
        .is_empty());
}
#[test]
fn actual_worker_panic_cannot_leave_preparation_displayed_as_running_or_fresh() {
    let mut q = Queued::new();
    q.slot.request_preparation().unwrap();
    q.exit.take().unwrap().send(()).unwrap();
    q.slot
        .thread
        .lock()
        .unwrap()
        .original
        .take()
        .unwrap()
        .join()
        .unwrap();
    let handle = thread::spawn(|| panic!("disposable original worker panic"));
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while !handle.is_finished() && std::time::Instant::now() < deadline {
        thread::yield_now();
    }
    let finished = handle.is_finished();
    q.slot.thread.lock().unwrap().original = Some(handle);
    let observation = loop {
        let observation = q.slot.inspect().unwrap();
        if observation.original_thread_joined {
            break observation;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "original panic join must complete within the original deadline"
        );
        thread::yield_now();
    };
    assert!(finished && observation.original_thread_joined);
    assert_eq!(
        observation.preparation.unwrap().stage,
        PreparationStage::RecoveryRequired
    );
    assert!(q.slot.stop.is_cancelled());
    assert!(q.slot.request_preparation().is_err());
    assert!(!observation.activity_settled && !observation.installation_available);
}
