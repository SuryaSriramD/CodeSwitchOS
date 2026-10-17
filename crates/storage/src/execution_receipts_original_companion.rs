//! Exact original P/Q/footprint join for a retained companion. Historical
//! execution is authenticated as original content, never compared to today's
//! execution head or interpreted as native authority.
use super::*;

pub(crate) fn authenticate(
    c: &Connection,
    key: &[u8; 32],
    primary: &str,
    command: &str,
    companion: &str,
    projection: &Projection,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    authenticate_write(
        c,
        key,
        primary,
        command,
        (companion, false),
        projection,
        charge,
    )
    .map(|_| ())
}

/// Fixed native census read only. The selected primary must itself be present
/// in the protected original's complete write footprint. No recipe/writer is
/// constructed, and no baseline or inventory-only fallback is accepted.
pub(crate) fn authenticate_primary(
    c: &Connection,
    key: &[u8; 32],
    primary: &str,
    command: &str,
    projection: &Projection,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    authenticate_primary_receipt(c, key, primary, command, projection, charge).map(|_| ())
}

/// Return only this invocation's fully authenticated historical Q for a fixed
/// reader's guard-recipe checks in the same transaction. It is not a current
/// source proof, retained cache, or execution authority.
pub(super) fn authenticate_primary_receipt(
    c: &Connection,
    key: &[u8; 32],
    primary: &str,
    command: &str,
    projection: &Projection,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Receipt> {
    authenticate_write(
        c,
        key,
        primary,
        command,
        (primary, true),
        projection,
        charge,
    )
}

/// One fixed intent-one primary and mandatory index, in the original read
/// transaction. The complete proof stays local; only historical Q is returned.
pub(super) fn authenticate_intent_one(
    tx: &rusqlite::Transaction<'_>,
    key: &[u8; 32],
    experiment: Uuid,
    projection: &Projection,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Receipt> {
    if experiment.is_nil() || projection.revision != 1 {
        return Err(Error::InvalidInput);
    }
    let primary = format!("qualification.experiment.execution-intent.v1.{experiment}");
    let command = format!("experiment-execution-intent:{experiment}:1");
    let proof = authenticate_original_proof(tx, key, &primary, &command, charge)?;
    authenticate_selected(&proof, &primary, (&primary, true), projection)?;
    let value = &projection.value;
    if value.get("revision").and_then(Value::as_u64) != Some(1)
        || intent_uuid(value.pointer("/binding/context/identity/experimentId"))? != experiment
    {
        return Err(Error::IntegrityFailed);
    }
    let request = value
        .pointer("/binding/context/request")
        .ok_or(Error::IntegrityFailed)?;
    let request_command = intent_uuid(request.get("commandId"))?;
    let attempt = intent_uuid(request.get("attemptId"))?;
    let binding = value
        .pointer("/binding/bindingDigest")
        .and_then(Value::as_str)
        .filter(|value| hash(value))
        .ok_or(Error::IntegrityFailed)?;
    if request_command == attempt {
        return Err(Error::IntegrityFailed);
    }
    // Canonical UUIDs and the fixed digest bound the derived index. Account
    // for its bounded serialization/hash scratch before constructing it.
    charge(1024)?;
    let index = serde_json::json!({"commandId":request_command,"attemptId":attempt,"bindingDigest":binding});
    if serde_json::to_vec(&index)?.len() > 256 {
        return Err(Error::InvalidInput);
    }
    let index_key = format!("qualification.experiment.execution-intent-index.v1.{experiment}");
    authenticate_selected(
        &proof,
        &primary,
        (&index_key, false),
        &Projection {
            revision: 1,
            value: index,
        },
    )?;
    finish_original_proof(tx, &command, proof, charge)
}

fn intent_uuid(value: Option<&Value>) -> Result<Uuid> {
    let text = value
        .and_then(Value::as_str)
        .ok_or(Error::IntegrityFailed)?;
    let id = Uuid::parse_str(text).map_err(|_| Error::IntegrityFailed)?;
    if id.is_nil() || id.to_string() != text {
        return Err(Error::IntegrityFailed);
    }
    Ok(id)
}

/// Preflight the exact original/inventory rows used by a historical read.
/// This is byte accounting only; it neither authenticates the original nor
/// requires its primary to remain the current projection.
pub(crate) fn charge_original(
    c: &Connection,
    primary: &str,
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    archive_exclusion::charge_private(c, primary, command, false, charge)
}

fn authenticate_write(
    c: &Connection,
    key: &[u8; 32],
    primary: &str,
    command: &str,
    selected: (&str, bool),
    projection: &Projection,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Receipt> {
    let (companion, is_primary) = selected;
    validate_id(primary)?;
    validate_id(command)?;
    validate_id(companion)?;
    if (primary == companion) != is_primary
        || private_key(primary)
        || private_key(companion)
        || private_command(command)
    {
        return Err(Error::InvalidInput);
    }
    let proof = authenticate_original_proof(c, key, primary, command, charge)?;
    authenticate_selected(&proof, primary, selected, projection)?;
    finish_original_proof(c, command, proof, charge)
}

// Never returned outside this module, cloned, serialized or retained. All
// callers finish their selected checks and content proof in one invocation.
struct OriginalProof {
    receipt: Receipt,
    footprint: footprint::Content,
}

fn authenticate_original_proof(
    c: &Connection,
    key: &[u8; 32],
    primary: &str,
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<OriginalProof> {
    validate_id(primary)?;
    validate_id(command)?;
    if private_key(primary) || private_command(command) {
        return Err(Error::InvalidInput);
    }
    let original = original_charged(c, command, charge)?.ok_or(Error::IntegrityFailed)?;
    if original.key != primary {
        return Err(Error::IntegrityFailed);
    }
    archive_exclusion::charge_private(c, ANCHOR, ANCHOR_COMMAND, true, charge)?;
    let (_, anchor_digest) = anchor(c, key)?;
    let receipt_command = receipt_command(command);
    archive_exclusion::charge_private(c, HEAD, &receipt_command, false, charge)?;
    #[cfg(test)]
    q_read_counts::record(&receipt_command);
    let proof = inventory::authenticated_command_projection_in(c, HEAD, &receipt_command)?
        .ok_or(Error::IntegrityFailed)?;
    if proof.ownership != application()
        || proof.result.first_sequence.is_some()
        || proof.result.last_sequence.is_some()
    {
        return Err(Error::IntegrityFailed);
    }
    let receipt: Receipt = serde_json::from_value(proof.projection)?;
    validate_receipt(&receipt, &receipt_command, proof.result.revision, key)?;
    if receipt.anchor_digest != anchor_digest
        || receipt.original.command_id != command
        || receipt.original.primary_key != primary
        || receipt.original.request_fingerprint != original.fingerprint
        || receipt.original.content_digest != original_digest(&original)?
    {
        return Err(Error::IntegrityFailed);
    }
    archive_exclusion::charge_private(
        c,
        &receipt.footprint.key,
        &receipt.footprint.command,
        true,
        charge,
    )?;
    let footprint = footprint::read(c, &receipt)?.ok_or(Error::IntegrityFailed)?;
    footprint::validate_original(&footprint, &original)?;
    Ok(OriginalProof { receipt, footprint })
}

fn authenticate_selected(
    proof: &OriginalProof,
    primary: &str,
    selected: (&str, bool),
    projection: &Projection,
) -> Result<()> {
    let (companion, is_primary) = selected;
    validate_id(companion)?;
    if (primary == companion) != is_primary || private_key(companion) {
        return Err(Error::InvalidInput);
    }
    let write = proof
        .footprint
        .writes
        .iter()
        .find(|write| write.key == companion)
        .ok_or(Error::IntegrityFailed)?;
    if write.primary != is_primary
        || write.after_revision != projection.revision
        || write.value_digest != footprint::value_digest(&projection.value)?
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}

fn finish_original_proof(
    c: &Connection,
    command: &str,
    proof: OriginalProof,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Receipt> {
    let OriginalProof { receipt, footprint } = proof;
    let receipt_command = receipt_command(command);
    if let Some(reference) = &receipt.content {
        archive_exclusion::charge_private(c, &reference.key, &reference.command, true, charge)?;
        let proof = fixed(c, &reference.key, &reference.command)?.ok_or(Error::IntegrityFailed)?;
        let content: SnapshotContent = serde_json::from_value(proof.projection)?;
        if content.format != FORMAT || content.receipt_command != receipt_command
            || content.attribution != "applicationSharedUnresolved"
            || state(Some(&content.execution))? != receipt.after
            || content_ref(command, &content)? != *reference
        {
            return Err(Error::IntegrityFailed);
        }
        footprint::validate_execution(&footprint, &content.execution)?;
    } else if c.query_row(
        "SELECT EXISTS(SELECT 1 FROM commands WHERE command_id=?1) OR EXISTS(SELECT 1 FROM projections WHERE projection_key=?2) OR EXISTS(SELECT 1 FROM data_inventory_records WHERE (record_kind='command' AND record_id=?1) OR (record_kind='projection' AND record_id=?2)) OR EXISTS(SELECT 1 FROM data_inventory_commits WHERE command_id=?1)",
        params![content_command(command),content_key(command)], |r| r.get::<_,bool>(0),
    )? {
        return Err(Error::IntegrityFailed);
    }
    charge(0)?;
    Ok(receipt)
}

#[cfg(test)]
#[path = "execution_receipts_q_read_counts.rs"]
pub(super) mod q_read_counts;
