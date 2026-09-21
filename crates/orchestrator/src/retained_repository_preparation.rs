//! Private common mechanics for original retained repository preparations.
//! Domain records, source eligibility and effect ownership stay in their services.
use super::*;
use crate::workspace_lifecycle::{LifecyclePhase, LifecycleRecord};
use std::{sync::mpsc, thread, time::Instant};

pub(super) struct Budget {
    deadline: Instant,
    pub(super) options: VolumeOperationOptions,
    wake: mpsc::SyncSender<()>,
    _worker: thread::JoinHandle<()>,
}
impl Budget {
    pub(super) fn new(options: VolumeOperationOptions) -> Result<Self> {
        validate_options(&options)?;
        let deadline = Instant::now() + options.timeout;
        let (wake, wait) = mpsc::sync_channel(1);
        let stop = options.cancellation.clone();
        let worker = thread::Builder::new()
            .name("validation-preparation-deadline".into())
            .spawn(move || {
                if matches!(
                    wait.recv_timeout(deadline.saturating_duration_since(Instant::now())),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    stop.cancel();
                }
            })
            .map_err(|_| unavailable("Validation deadline owner could not start"))?;
        Ok(Self {
            deadline,
            options,
            wake,
            _worker: worker,
        })
    }
    pub(super) fn check(&self) -> Result<()> {
        if self.options.cancellation.is_cancelled() {
            return Err(unavailable("Validation preparation was stopped"));
        }
        if Instant::now() >= self.deadline {
            self.options.cancellation.cancel();
            return Err(unavailable("Validation preparation deadline expired"));
        }
        Ok(())
    }
    pub(super) fn options(&self) -> Result<VolumeOperationOptions> {
        self.check()?;
        let mut options = self.options.clone();
        options.timeout = self.deadline.saturating_duration_since(Instant::now());
        if options.timeout.is_zero() {
            self.options.cancellation.cancel();
            return Err(unavailable("Validation preparation deadline expired"));
        }
        Ok(options)
    }
}

impl Drop for Budget {
    fn drop(&mut self) {
        let _ = self.wake.try_send(());
    }
}

pub(super) fn enrollment_snapshot<M: HeldWorkspaceMount>(
    volume: &ManagedVolume<'_, M>,
) -> Result<WorkspaceStorageSnapshot> {
    // The original mount constructor retained this snapshot at its existing
    // verified-key boundary. No new key-vault/volume/path constructor runs here.
    let snapshot = &volume.enrollment;
    let mount = &volume.snapshot;
    let p = volume
        .store
        .load_projection(&format!("workspace.storage.volume.v1:{}", mount.volume_id))
        .map_err(persistence)?
        .ok_or_else(integrity)?;
    if p.revision != mount.enrollment_revision
        || p.value.get("snapshot") != Some(&value(snapshot)?)
        || snapshot.revision != p.revision
        || snapshot.volume_id != mount.volume_id
        || snapshot.app_owned_root != mount.app_owned_root
        || snapshot.volume_uuid != mount.volume_uuid
        || snapshot.phase != WorkspaceStoragePhase::Ready
        || snapshot.blockage.is_some()
        || !snapshot.key_enrolled
        || snapshot.execution_eligible
        || !(128..=1_048_576).contains(&snapshot.size_mib)
    {
        return Err(integrity());
    }
    Ok(snapshot.clone())
}
pub(super) fn authenticate_settlement(store: &Store, record: &LifecycleRecord) -> Result<u64> {
    // Lifecycle keeps its claim private. Parse only the already-observed fixed
    // correlation field to address the exact original receipt, never a permit.
    let serialized = value(record)?;
    let claim = serialized
        .get("claimId")
        .and_then(serde_json::Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
        .filter(|id| !id.is_nil())
        .ok_or_else(integrity)?;
    let e = store
        .load_command_evidence(
            &format!("workspace.lifecycle-operation.v1.{}", record.operation_id),
            &format!("lifecycle-{}-{}-Settled", record.operation_id, claim),
        )
        .map_err(persistence)?
        .ok_or_else(integrity)?;
    if record.phase != LifecyclePhase::Settled
        || record.revision != 3
        || e.result.revision != record.revision
        || e.events.len() != 1
        || e.projection != value(record)?
        || e.events[0].project_id != "application:workspace"
        || e.events[0].kind != "lifecycleObserved"
        || e.events[0].payload != e.projection
    {
        return Err(integrity());
    }
    Ok(e.events[0].sequence)
}
fn value(value: &impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(persistence)
}
fn integrity() -> Error {
    unavailable("Validation workspace evidence or retained binding is inconsistent")
}
fn unavailable(message: &str) -> Error {
    Error::InvalidState(message.into())
}
