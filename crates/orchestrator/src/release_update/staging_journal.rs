use super::{
    persist, refusal, storage, NativeReleaseTrust, ReleaseArtifact, ReleaseReceipt,
    StagedFileObservation, StagingDirectoryObservation,
};
use crate::Result;
use codeswitch_storage::{
    CommitInventory, DispatchGuard, InventoryAttribution, InventoryOwnership, NewEvent, Store,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const KEY: &str = "application.release-artifact-staging.v1";
pub(super) const MAX_RETAINED: usize = 64;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactStageStatus {
    Claimed,
    Verified,
    Rejected,
    RecoveryRequired,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Intent {
    pub request_id: Uuid,
    pub owner_nonce: Uuid,
    pub manifest: ReleaseReceipt,
    pub artifact: ReleaseArtifact,
    pub directory: StagingDirectoryObservation,
    pub rollback: super::staging::RollbackReferenceObservation,
    pub claimed_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download: Option<super::ReleaseDownloadProvenance>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Seen {
    pub request_id: Uuid,
    pub intent_digest: String,
    pub intent_revision: u64,
    pub terminal_revision: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactStageReceipt {
    pub request_id: Uuid,
    pub revision: u64,
    pub intent_digest: String,
    pub status: ArtifactStageStatus,
    pub expected_artifact_sha256: String,
    pub expected_artifact_bytes: u64,
    pub bytes_acknowledged: u64,
    pub observed_sha256: Option<String>,
    pub file: Option<StagedFileObservation>,
    pub observed_at_ms: u64,
    pub execution_available: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Record {
    pub intent: Intent,
    pub receipt: ArtifactStageReceipt,
    pub retained: Vec<Seen>,
}
pub(super) fn digest(intent: &Intent) -> Result<String> {
    let mut hash = Sha256::new();
    hash.update(b"CodeSwitchOS\0release-staging-intent\0v1\0");
    hash.update(serde_json::to_vec(intent).map_err(persist)?);
    Ok(format!("{:x}", hash.finalize()))
}
fn owner() -> InventoryOwnership {
    InventoryOwnership {
        application: true,
        projects: vec![],
    }
}
fn invalid() -> crate::Error {
    refusal("original artifact staging evidence requires reconciliation")
}
fn command(id: Uuid, terminal: bool) -> String {
    format!(
        "release-staging:{id}:{}",
        if terminal { "terminal" } else { "intent" }
    )
}
pub(super) fn terminal(status: ArtifactStageStatus) -> bool {
    status != ArtifactStageStatus::Claimed
}
fn valid_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn decode(
    store: &Store,
    trust: NativeReleaseTrust,
    value: serde_json::Value,
    revision: u64,
    ownership: InventoryOwnership,
) -> Result<Record> {
    if ownership != owner() {
        return Err(invalid());
    }
    let record: Record = serde_json::from_value(value).map_err(|_| invalid())?;
    let intent = &record.intent;
    let receipt = &record.receipt;
    let manifest = storage::original_manifest(store, trust, &intent.manifest)?;
    if intent.request_id.is_nil()
        || intent.owner_nonce.is_nil()
        || intent.claimed_at_ms == 0
        || intent.artifact != manifest.envelope.payload.artifact
        || receipt.request_id != intent.request_id
        || receipt.revision != revision
        || receipt.intent_digest != digest(intent)?
        || receipt.execution_available
        || receipt.expected_artifact_sha256 != intent.artifact.sha256
        || receipt.expected_artifact_bytes != intent.artifact.size_bytes
        || receipt.bytes_acknowledged > intent.artifact.size_bytes
        || receipt.observed_at_ms == 0
        || receipt
            .observed_sha256
            .as_ref()
            .is_some_and(|h| !valid_hash(h))
        || record.retained.is_empty()
        || record.retained.len() > MAX_RETAINED
        || serde_json::to_vec(&record).map_err(persist)?.len() > 64 * 1024
    {
        return Err(invalid());
    }
    intent.rollback.validate()?;
    if let Some(download) = &intent.download {
        download.validate()?;
        if manifest.envelope.payload.download.as_ref() != Some(&download.source) {
            return Err(invalid());
        }
    }
    let mut ids = std::collections::BTreeSet::new();
    for (index, seen) in record.retained.iter().enumerate() {
        let first = index as u64 * 2 + 1;
        let is_current = index + 1 == record.retained.len();
        if seen.request_id.is_nil()
            || !ids.insert(seen.request_id)
            || !valid_hash(&seen.intent_digest)
            || seen.intent_revision != first
            || seen.terminal_revision
                != if is_current && !terminal(receipt.status) {
                    None
                } else {
                    Some(first + 1)
                }
        {
            return Err(invalid());
        }
    }
    let seen = record.retained.last().ok_or_else(invalid)?;
    if seen.request_id != intent.request_id
        || seen.intent_digest != receipt.intent_digest
        || revision != seen.intent_revision + u64::from(terminal(receipt.status))
    {
        return Err(invalid());
    }
    match receipt.status {
        ArtifactStageStatus::Claimed
            if receipt.file.is_none()
                && receipt.observed_sha256.is_none()
                && receipt.bytes_acknowledged == 0 => {}
        ArtifactStageStatus::Verified
            if receipt.observed_sha256.as_ref() == Some(&intent.artifact.sha256)
                && receipt.bytes_acknowledged == intent.artifact.size_bytes
                && receipt
                    .file
                    .as_ref()
                    .is_some_and(|file| file.bytes == intent.artifact.size_bytes) => {}
        ArtifactStageStatus::Rejected
            if receipt
                .observed_sha256
                .as_ref()
                .is_some_and(|hash| hash != &intent.artifact.sha256)
                && receipt.bytes_acknowledged == intent.artifact.size_bytes
                && receipt
                    .file
                    .as_ref()
                    .is_some_and(|file| file.bytes == intent.artifact.size_bytes) => {}
        ArtifactStageStatus::RecoveryRequired
            if receipt.file.is_none() && receipt.observed_sha256.is_none() => {}
        _ => return Err(invalid()),
    }
    Ok(record)
}
pub(super) fn latest(store: &Store, trust: NativeReleaseTrust) -> Result<Option<Record>> {
    store
        .authenticated_latest_projection(KEY)
        .map_err(persist)?
        .map(|proof| {
            let record = decode(
                store,
                trust,
                proof.projection,
                proof.result.revision,
                proof.ownership,
            )?;
            if proof.command_id
                != command(record.intent.request_id, terminal(record.receipt.status))
            {
                return Err(invalid());
            }
            Ok(record)
        })
        .transpose()
}
fn exact(store: &Store, trust: NativeReleaseTrust, id: Uuid, done: bool) -> Result<Option<Record>> {
    store
        .authenticated_command_projection(KEY, &command(id, done))
        .map_err(persist)?
        .map(|proof| {
            let record = decode(
                store,
                trust,
                proof.projection,
                proof.result.revision,
                proof.ownership,
            )?;
            if record.intent.request_id != id || terminal(record.receipt.status) != done {
                return Err(invalid());
            }
            Ok(record)
        })
        .transpose()
}
/// The current authenticated bounded spent-ID index is an independent anchor.
/// Missing old command bodies cannot make a previously used UUID look fresh.
pub(super) fn original(
    store: &Store,
    trust: NativeReleaseTrust,
    id: Uuid,
) -> Result<Option<Record>> {
    let head = latest(store, trust)?;
    let entry = head
        .as_ref()
        .and_then(|head| head.retained.iter().find(|seen| seen.request_id == id));
    let intent = exact(store, trust, id, false)?;
    let terminal = exact(store, trust, id, true)?;
    match (entry, intent, terminal) {
        (None, None, None) => Ok(None),
        (Some(entry), Some(intent), terminal) => {
            if intent.receipt.revision != entry.intent_revision
                || intent.receipt.intent_digest != entry.intent_digest
            {
                return Err(invalid());
            }
            match (entry.terminal_revision, terminal) {
                (None, None) => Ok(Some(intent)),
                (Some(revision), Some(terminal))
                    if terminal.receipt.revision == revision
                        && terminal.intent == intent.intent =>
                {
                    Ok(Some(terminal))
                }
                _ => Err(invalid()),
            }
        }
        _ => Err(invalid()),
    }
}
pub(super) fn commit(store: &Store, gate: &DispatchGuard<'_>, record: &Record) -> Result<()> {
    let attribution = InventoryAttribution {
        ownership: owner(),
        resources: vec![],
    };
    let inventory = CommitInventory {
        primary: attribution.clone(),
        companions: Default::default(),
        command: attribution.clone(),
        events: vec![attribution],
    };
    store
        .commit_with_inventory_with_dispatch(
            gate,
            KEY,
            record.receipt.revision - 1,
            &command(record.intent.request_id, terminal(record.receipt.status)),
            &serde_json::to_value(record).map_err(persist)?,
            &[NewEvent::new(
                "application",
                "releaseArtifactStagingObserved",
                serde_json::to_value(&record.receipt).map_err(persist)?,
            )],
            &[],
            &[],
            &inventory,
        )
        .map_err(persist)?;
    Ok(())
}
