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
    validate_id(primary)?;
    validate_id(command)?;
    validate_id(companion)?;
    if primary == companion
        || private_key(primary)
        || private_key(companion)
        || private_command(command)
    {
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
    let write = footprint
        .writes
        .iter()
        .find(|write| write.key == companion)
        .ok_or(Error::IntegrityFailed)?;
    if write.primary
        || write.after_revision != projection.revision
        || write.value_digest != footprint::value_digest(&projection.value)?
    {
        return Err(Error::IntegrityFailed);
    }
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
    charge(0)
}
