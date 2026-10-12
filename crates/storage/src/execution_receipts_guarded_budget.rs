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

/// Presence of any exact original/public/private evidence prevents an optional
/// fixed native reader from treating partial deletion as a never-created row.
/// False is only absence of these locators, never an unused-request proof.
pub(crate) fn fixed_original_evidence_present(
    c: &Connection,
    name: &str,
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<bool> {
    charge(2048)?;
    let receipt = receipt_command(command);
    let footprint_command = footprint::command(command);
    let footprint_key = footprint::key(command);
    let content_command = content_command(command);
    let content_key = content_key(command);
    let present: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM commands WHERE command_id IN (?1,?3,?4,?6)) OR EXISTS(SELECT 1 FROM projections WHERE projection_key IN (?2,?5,?7)) OR EXISTS(SELECT 1 FROM data_inventory_records WHERE (record_kind='command' AND record_id IN (?1,?3,?4,?6)) OR (record_kind='projection' AND record_id IN (?2,?5,?7))) OR EXISTS(SELECT 1 FROM data_inventory_commits WHERE command_id IN (?1,?3,?4,?6)) OR EXISTS(SELECT 1 FROM data_inventory_references WHERE (record_kind='command' AND record_id IN (?1,?3,?4,?6)) OR (record_kind='projection' AND record_id IN (?2,?5,?7)))",
        params![command, name, receipt, footprint_command, footprint_key, content_command, content_key],
        |r| r.get(0),
    )?;
    charge(0)?;
    Ok(present)
}

/// Presence of an exact command's retained public/private witnesses, excluding
/// its mutable primary head (which may already belong to an older command).
/// False is not an unused proof; callers also need authenticated global UUID
/// negative membership under their current complete namespace/root cut.
pub(crate) fn command_evidence_present(
    c: &Connection,
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<bool> {
    charge(2048)?;
    let receipt = receipt_command(command);
    let footprint_command = footprint::command(command);
    let footprint_key = footprint::key(command);
    let content_command = content_command(command);
    let content_key = content_key(command);
    let present: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM commands WHERE command_id IN (?1,?2,?3,?5)) OR EXISTS(SELECT 1 FROM projections WHERE projection_key IN (?4,?6)) OR EXISTS(SELECT 1 FROM data_inventory_records WHERE (record_kind='command' AND record_id IN (?1,?2,?3,?5)) OR (record_kind='projection' AND record_id IN (?4,?6))) OR EXISTS(SELECT 1 FROM data_inventory_commits WHERE command_id IN (?1,?2,?3,?5)) OR EXISTS(SELECT 1 FROM data_inventory_references WHERE (record_kind='command' AND record_id IN (?1,?2,?3,?5)) OR (record_kind='projection' AND record_id IN (?4,?6)))",
        params![command, receipt, footprint_command, footprint_key, content_command, content_key],
        |r| r.get(0),
    )?;
    charge(0)?;
    Ok(present)
}

#[cfg(test)]
#[path = "execution_receipts_guarded_budget_tests.rs"]
mod tests;
