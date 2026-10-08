//! Authenticated inert acknowledgment; never a persisted install capability.
use super::*;
use crate::release_update::NativeReleaseTrust;
use codeswitch_storage::{CommitInventory, DispatchGuard, InventoryOwnership, NewEvent, Store};
const KEY: &str = "application.release-install-intent.v1";
pub(super) const MAX_RETAINED: usize = 64;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Seen {
    pub request_id: Uuid,
    pub revision: u64,
    pub preview_digest: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Record {
    pub preview: InstallIntentPreview,
    pub receipt: InstallIntentReceipt,
    pub retained: Vec<Seen>,
}
fn command(id: Uuid) -> String {
    format!("release-install-intent:{id}:acknowledged")
}
fn owner() -> InventoryOwnership {
    InventoryOwnership {
        application: true,
        projects: vec![],
    }
}
fn invalid() -> crate::Error {
    refusal("original inert install intent requires reconciliation")
}
fn hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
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
    let p = &record.preview;
    let r = &record.receipt;
    let original =
        super::super::journal::original(store, trust, p.request_id)?.ok_or_else(invalid)?;
    let stage = crate::release_update::staging_journal::original(store, trust, p.request_id)?
        .ok_or_else(invalid)?;
    let manifest = storage::original_manifest(store, trust, &p.manifest)?;
    if p.request_id.is_nil()
        || p.preview_id.is_nil()
        || !hash(&p.preview_digest)
        || digest(p)? != p.preview_digest
        || p.preparation != original.receipt
        || original.receipt.status != BundlePreparationStatus::Verified
        || p.manifest != original.intent.manifest
        || p.candidate_version != manifest.envelope.payload.version
        || p.rollback_references != stage.intent.rollback
        || p.execution_available
        || p.previous_release_sequence == 0
        || p.previous_release_sequence >= manifest.envelope.payload.release_sequence
        || p.previous_version > p.candidate_version
        || p.running_schema == 0
        || !manifest
            .envelope
            .payload
            .artifact
            .data_schema
            .reads(p.running_schema)
        || p.candidate_schema != manifest.envelope.payload.artifact.data_schema.writes
        || p.candidate_schema < p.running_schema
        || p.requires_pre_upgrade_restore != (p.candidate_schema > p.running_schema)
        || p.recovery_backup.request_id.is_nil()
        || p.recovery_backup.schema_version == 0
        || p.recovery_backup.database_bytes == 0
        || !hash(&p.recovery_backup.database_sha256)
        || p.recovery_backup.execution_available
        || p.blockers != blockers(&p.recovery_backup, p.running_schema)
        || p.expires_at_ms == 0
        || r.request_id != p.request_id
        || r.preview_digest != p.preview_digest
        || r.acknowledged_at_ms == 0
        || r.acknowledged_at_ms >= p.expires_at_ms
        || r.revision != revision
        || r.execution_available
        || record.retained.is_empty()
        || record.retained.len() > MAX_RETAINED
        || serde_json::to_vec(&record).map_err(persist)?.len() > 128 * 1024
    {
        return Err(invalid());
    }
    let mut ids = std::collections::BTreeSet::new();
    for (index, item) in record.retained.iter().enumerate() {
        if item.request_id.is_nil()
            || !ids.insert(item.request_id)
            || item.revision != index as u64 + 1
            || !hash(&item.preview_digest)
        {
            return Err(invalid());
        }
    }
    let last = record.retained.last().ok_or_else(invalid)?;
    if last.request_id != p.request_id
        || last.revision != revision
        || last.preview_digest != p.preview_digest
    {
        return Err(invalid());
    }
    Ok(record)
}
pub(super) fn latest(store: &Store, trust: NativeReleaseTrust) -> Result<Option<Record>> {
    store
        .authenticated_latest_projection(KEY)
        .map_err(persist)?
        .map(|proof| {
            let r = decode(
                store,
                trust,
                proof.projection,
                proof.result.revision,
                proof.ownership,
            )?;
            if proof.command_id != command(r.receipt.request_id) {
                return Err(invalid());
            }
            Ok(r)
        })
        .transpose()
}
pub(super) fn original(
    store: &Store,
    trust: NativeReleaseTrust,
    id: Uuid,
) -> Result<Option<Record>> {
    let head = latest(store, trust)?;
    let entry = head
        .as_ref()
        .and_then(|v| v.retained.iter().find(|r| r.request_id == id));
    let exact = store
        .authenticated_command_projection(KEY, &command(id))
        .map_err(persist)?;
    match (entry, exact) {
        (None, None) => Ok(None),
        (Some(seen), Some(proof)) => {
            let value = decode(
                store,
                trust,
                proof.projection,
                proof.result.revision,
                proof.ownership,
            )?;
            if value.receipt.request_id != id
                || value.receipt.revision != seen.revision
                || value.preview.preview_digest != seen.preview_digest
            {
                return Err(invalid());
            }
            Ok(Some(value))
        }
        _ => Err(invalid()),
    }
}
pub(super) fn commit(store: &Store, gate: &DispatchGuard<'_>, record: &Record) -> Result<()> {
    if serde_json::to_vec(record).map_err(persist)?.len() > 128 * 1024 {
        return Err(invalid());
    }
    let attribution = codeswitch_storage::InventoryAttribution {
        ownership: owner(),
        resources: vec![],
    };
    store
        .commit_with_inventory_with_dispatch(
            gate,
            KEY,
            record.receipt.revision - 1,
            &command(record.receipt.request_id),
            &serde_json::to_value(record).map_err(persist)?,
            &[NewEvent::new(
                "application",
                "inertReleaseInstallIntentRecorded",
                serde_json::to_value(&record.receipt).map_err(persist)?,
            )],
            &[],
            &[],
            &CommitInventory {
                primary: attribution.clone(),
                command: attribution.clone(),
                companions: Default::default(),
                events: vec![attribution],
            },
        )
        .map_err(persist)?;
    Ok(())
}
