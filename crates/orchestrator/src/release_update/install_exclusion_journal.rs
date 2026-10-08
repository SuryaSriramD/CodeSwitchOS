//! One durable application-wide unresolved claim; no deletion/reset/settlement.
use super::*;
use codeswitch_storage::{CommitInventory, InventoryAttribution, InventoryOwnership, NewEvent};
const KEY: &str = "application.release-install-exclusion.v1";
// There is no settled successor in this version. One fixed immutable original
// makes surviving command-inventory/commit anchors discoverable even when all
// mutable head and primary command bodies are lost, regardless of a new UUID.
const COMMAND: &str = "release-install-exclusion-original.v1";
fn owner() -> InventoryOwnership {
    InventoryOwnership {
        application: true,
        projects: vec![],
    }
}
fn invalid() -> crate::Error {
    refusal("global original install evidence requires recovery")
}
fn hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
}
pub(super) fn digest(record: &Record) -> Result<String> {
    let mut value = record.clone();
    value.intent_digest.clear();
    let bytes = serde_json::to_vec(&value).map_err(persist)?;
    if bytes.len() > 64 * 1024 {
        return Err(invalid());
    }
    let mut hash = Sha256::new();
    hash.update(b"CodeSwitchOS/global-install-exclusion/v1\0");
    hash.update(bytes);
    Ok(format!("{:x}", hash.finalize()))
}
pub(super) fn validate_shape(r: &Record) -> Result<()> {
    if r.format != 1
        || r.owner.request_id.is_nil()
        || r.operation.is_nil()
        || r.owner.core_instance.is_nil()
        || r.owner.core_generation == 0
        || r.owner.preparation_nonce.is_nil()
        || r.owner.preservation_nonce.is_nil()
        || !hash(&r.owner.artifact_sha256)
        || !hash(&r.manifest.digest)
        || r.preparation.request_id != r.owner.request_id
        || r.preservation.request_id != r.owner.request_id
        || r.preparation.status != BundlePreparationStatus::Verified
        || r.preservation.status != PreviousBundleStatus::Preserved
        || r.preparation.execution_available
        || r.preservation.execution_available
        || r.preparation
            .tree
            .as_ref()
            .is_none_or(|t| !hash(&t.inventory_sha256))
        || r.preservation
            .tree
            .as_ref()
            .is_none_or(|t| !hash(&t.inventory_sha256))
        || !hash(&r.preservation.source.inventory_sha256)
        || !hash(&r.preservation.source.executable_sha256)
        || !r.directory.path.is_absolute()
        || r.directory.path.as_os_str().len() > 4096
        || r.directory.inode == 0
        || r.intent_digest != digest(r)?
    {
        return Err(invalid());
    }
    Ok(())
}
fn decode(
    value: serde_json::Value,
    revision: u64,
    ownership: InventoryOwnership,
) -> Result<Record> {
    if revision != 1 || ownership != owner() {
        return Err(invalid());
    }
    let record: Record = serde_json::from_value(value).map_err(|_| invalid())?;
    validate_shape(&record)?;
    Ok(record)
}
fn anchors(
    store: &Store,
    trust: crate::release_update::NativeReleaseTrust,
    r: &Record,
) -> Result<()> {
    let preserved = crate::release_update::bundle::preservation::log::original(
        store,
        trust,
        r.owner.request_id,
    )?
    .ok_or_else(invalid)?;
    let prepared =
        crate::release_update::bundle_journal::original(store, trust, r.owner.request_id)?
            .ok_or_else(invalid)?;
    let manifest = storage::original_manifest(store, trust, &r.manifest)?;
    if preserved.receipt != r.preservation
        || prepared.receipt != r.preparation
        || preserved.intent.owner_nonce != r.owner.preservation_nonce
        || prepared.intent.owner_nonce != r.owner.preparation_nonce
        || (
            preserved.intent.core_instance,
            preserved.intent.core_generation,
        ) != (r.owner.core_instance, r.owner.core_generation)
        || prepared.intent.manifest != r.manifest
        || preserved.intent.manifest != r.manifest
        || manifest.envelope.payload.artifact.sha256 != r.owner.artifact_sha256
    {
        return Err(invalid());
    }
    Ok(())
}
fn structural_latest(store: &Store) -> Result<Option<Record>> {
    store
        .authenticated_latest_projection(KEY)
        .map_err(persist)?
        .map(|proof| {
            let record = decode(proof.projection, proof.result.revision, proof.ownership)?;
            if proof.command_id != COMMAND {
                return Err(invalid());
            }
            Ok(record)
        })
        .transpose()
}
fn structural_original(store: &Store) -> Result<Option<Record>> {
    store
        .authenticated_command_projection(KEY, COMMAND)
        .map_err(persist)?
        .map(|proof| decode(proof.projection, proof.result.revision, proof.ownership))
        .transpose()
}
pub(super) fn pair(current: Option<Record>, original: Option<Record>) -> Result<Option<Record>> {
    if current != original {
        return Err(invalid());
    }
    Ok(current)
}
fn structural_pair(store: &Store) -> Result<Option<Record>> {
    // Do not skip the fixed-original reader when the latest head is absent.
    // Its absent-command branch also rejects retained inventory/commit-only
    // anchors; None is accepted only after both authenticated reads succeeded.
    let original = structural_original(store)?;
    pair(structural_latest(store)?, original)
}
pub(super) fn latest(
    store: &Store,
    trust: crate::release_update::NativeReleaseTrust,
) -> Result<Option<Record>> {
    let value = structural_pair(store)?;
    if let Some(r) = &value {
        anchors(store, trust, r)?;
    }
    Ok(value)
}
pub(super) fn original(
    store: &Store,
    trust: crate::release_update::NativeReleaseTrust,
    request: Uuid,
) -> Result<Option<Record>> {
    Ok(latest(store, trust)?.filter(|record| record.owner.request_id == request))
}
pub(super) fn inspect(store: &Store) -> Result<Option<Record>> {
    structural_pair(store)
}
pub(super) fn commit(store: &Store, dispatch: &DispatchGuard<'_>, record: &Record) -> Result<()> {
    validate_shape(record)?;
    commit_fault(1)?;
    let attribution = InventoryAttribution {
        ownership: owner(),
        resources: vec![],
    };
    let inventory = CommitInventory {
        primary: attribution.clone(),
        command: attribution.clone(),
        companions: Default::default(),
        events: vec![attribution],
    };
    store
        .commit_with_inventory_with_dispatch(
            dispatch,
            KEY,
            0,
            COMMAND,
            &serde_json::to_value(record).map_err(persist)?,
            &[NewEvent::new(
                "application",
                "releaseInstallExclusionClaimed",
                serde_json::to_value(record.receipt()).map_err(persist)?,
            )],
            &[],
            &[],
            &inventory,
        )
        .map_err(persist)?;
    commit_fault(2)?;
    Ok(())
}
#[cfg(not(test))]
fn commit_fault(_: u8) -> Result<()> {
    Ok(())
}
#[cfg(test)]
thread_local! {
    pub(super) static FAULT: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}
#[cfg(test)]
fn commit_fault(boundary: u8) -> Result<()> {
    if FAULT.get() == boundary {
        FAULT.set(0);
        return Err(crate::Error::Persistence(
            "synthetic install claim reply failure".into(),
        ));
    }
    Ok(())
}
