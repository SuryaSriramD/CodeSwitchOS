//! Budgeted same-transaction inventoried original recipe authentication for fixed native
//! control census readers. It returns no writer or continuity qualification.
use super::*;
pub(crate) fn authenticate_guarded_witness_charged(
    c: &Connection,
    key: &[u8; 32],
    prepared: &PreparedCommit<'_>,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    let original =
        original_charged(c, prepared.command_id, charge)?.ok_or(Error::IntegrityFailed)?;
    archive_exclusion::charge_private(c, prepared.key, prepared.command_id, false, charge)?;
    archive_exclusion::charge_private(c, ANCHOR, ANCHOR_COMMAND, true, charge)?;
    let (_, anchor_digest) = anchor(c, key)?;
    let command = receipt_command(prepared.command_id);
    archive_exclusion::charge_private(c, HEAD, &command, false, charge)?;
    let receipt = original_receipt(c, key, &command)?.ok_or(Error::IntegrityFailed)?;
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
    // Keep every original charge and final validation. No cache survives this
    // invocation; only the already-read P/Q values avoid a second fetch/parse.
    validate_duplicate_receipt(c, prepared, &anchor_digest, &original, &receipt)?;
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

#[cfg(test)]
#[path = "execution_receipts_guarded_budget_tests.rs"]
mod tests;
