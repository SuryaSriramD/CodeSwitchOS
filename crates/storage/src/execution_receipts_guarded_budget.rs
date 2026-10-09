//! Budgeted same-transaction inventoried original recipe authentication for fixed native
//! control census readers. It returns no writer or continuity qualification.
use super::*;
pub(crate) fn authenticate_guarded_witness_charged(
    c: &Connection,
    key: &[u8; 32],
    prepared: &PreparedCommit<'_>,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    original_charged(c, prepared.command_id, charge)?.ok_or(Error::IntegrityFailed)?;
    archive_exclusion::charge_private(c, prepared.key, prepared.command_id, false, charge)?;
    archive_exclusion::charge_private(c, ANCHOR, ANCHOR_COMMAND, true, charge)?;
    let command = receipt_command(prepared.command_id);
    archive_exclusion::charge_private(c, HEAD, &command, false, charge)?;
    let proof = inventory::authenticated_command_projection_in(c, HEAD, &command)?
        .ok_or(Error::IntegrityFailed)?;
    let receipt: Receipt = serde_json::from_value(proof.projection)?;
    validate_receipt(&receipt, &command, proof.result.revision, key)?;
    archive_exclusion::charge_private(
        c,
        &receipt.footprint.key,
        &receipt.footprint.command,
        true,
        charge,
    )?;
    if let Some(content) = &receipt.content {
        archive_exclusion::charge_private(c, &content.key, &content.command, true, charge)?;
    }
    authenticate_guarded_witness(c, key, prepared)?;
    charge(0)
}

/// Exact fixed-row preflight before the first inventory decoder. Repeated
/// callers must charge every access, even when its bytes were seen previously.
pub(crate) fn charge_inventoried_fixed(
    c: &Connection,
    name: &str,
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    archive_exclusion::charge_private(c, name, command, true, charge)
}
