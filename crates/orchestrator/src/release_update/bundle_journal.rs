//! Inventory-authenticated original preparation intent/result; bounded spent IDs.
use super::bundle::{
    BundlePreparationReceipt as Receipt, BundlePreparationStatus as Status,
    PreparationIntent as Intent,
};
use super::{persist, refusal, NativeReleaseTrust};
use crate::Result;
use codeswitch_storage::{
    CommitInventory, DispatchGuard, InventoryAttribution, InventoryOwnership, NewEvent, Store,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;
const KEY: &str = "application.release-bundle-preparation.v1";
pub(super) const MAX_RETAINED: usize = 64;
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
pub(super) struct Record {
    pub intent: Intent,
    pub receipt: Receipt,
    pub retained: Vec<Seen>,
}
pub(super) fn digest(intent: &Intent) -> Result<String> {
    let mut hash = Sha256::new();
    hash.update(b"CodeSwitchOS\0bundle-preparation-intent\0v1\0");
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
    refusal("original bundle preparation evidence requires reconciliation")
}
fn command(id: Uuid, done: bool) -> String {
    format!(
        "release-preparation:{id}:{}",
        if done { "terminal" } else { "intent" }
    )
}
pub(super) fn terminal(status: Status) -> bool {
    status != Status::Claimed
}
fn hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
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
    let i = &record.intent;
    let r = &record.receipt;
    let source =
        super::staging_journal::original(store, trust, i.request_id)?.ok_or_else(invalid)?;
    let manifest = super::storage::original_manifest(store, trust, &i.manifest)?;
    if i.request_id.is_nil()
        || i.owner_nonce.is_nil()
        || i.claimed_at_ms == 0
        || i.core_instance.is_nil()
        || i.core_generation == 0
        || i.stage != source.receipt
        || source.receipt.status != super::ArtifactStageStatus::Verified
        || i.manifest != source.intent.manifest
        || i.directory != source.intent.directory
        || i.version != manifest.envelope.payload.version
        || r.request_id != i.request_id
        || r.revision != revision
        || r.intent_digest != digest(i)?
        || r.execution_available
        || r.observed_at_ms == 0
        || record.retained.is_empty()
        || record.retained.len() > MAX_RETAINED
        || serde_json::to_vec(&record).map_err(persist)?.len() > 64 * 1024
    {
        return Err(invalid());
    }
    i.publisher.validate()?;
    super::bundle_commands::validate_measurements(&i.helper, &i.tools)?;
    let mut ids = std::collections::BTreeSet::new();
    for (index, seen) in record.retained.iter().enumerate() {
        let first = index as u64 * 2 + 1;
        let current = index + 1 == record.retained.len();
        if seen.request_id.is_nil()
            || !ids.insert(seen.request_id)
            || !hash(&seen.intent_digest)
            || seen.intent_revision != first
            || seen.terminal_revision
                != if current && !terminal(r.status) {
                    None
                } else {
                    Some(first + 1)
                }
        {
            return Err(invalid());
        }
    }
    let seen = record.retained.last().ok_or_else(invalid)?;
    if seen.request_id != i.request_id
        || seen.intent_digest != r.intent_digest
        || revision != seen.intent_revision + u64::from(terminal(r.status))
    {
        return Err(invalid());
    }
    let shape = match r.status {
        Status::Claimed => r.tree.is_none() && r.completed_checks == 0 && r.failure.is_none(),
        Status::Verified => {
            r.tree.as_ref().is_some_and(|tree| {
                tree.entries > 0
                    && tree.entries <= super::bundle_policy::MAX_ENTRIES as u64
                    && tree.bytes <= super::bundle_policy::MAX_BYTES
                    && hash(&tree.inventory_sha256)
            }) && r.completed_checks == super::bundle_commands::CHECKS
                && r.failure.is_none()
        }
        Status::RecoveryRequired => {
            r.tree.is_none()
                && r.completed_checks <= super::bundle_commands::CHECKS
                && r.failure.is_some()
        }
    };
    if !shape {
        return Err(invalid());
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
                "releaseBundlePreparationObserved",
                serde_json::to_value(&record.receipt).map_err(persist)?,
            )],
            &[],
            &[],
            &inventory,
        )
        .map_err(persist)?;
    Ok(())
}
