//! Exact post-anchor exclusion for archive source accounting. This does not
//! retrofit inventory, classify native owners, or attest global continuity.
use super::*;

fn archive_key(key: &str) -> bool {
    key.starts_with("ordinary.archive.")
        || key.starts_with("desktop.direct-chat-journal.")
        || key.starts_with("ordinary-chat.outbox-stage.")
}

/// Charge private evidence before its JSON is parsed. All selectors are exact
/// internally derived keys; current-row attribution must point to the same
/// immutable original before any recursive inventory proof is read.
pub(super) fn charge_private(
    c: &Connection,
    name: &str,
    command: &str,
    fixed_head: bool,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    charge(0)?;
    let limit = if name.starts_with(CONTENT_PREFIX) {
        MAX_COMMIT_BYTES
    } else {
        RECORD_BYTES
    };
    if fixed_head {
        if crate::latest_command::latest_command_id_in(c, name)?.as_deref() != Some(command) {
            return Err(Error::IntegrityFailed);
        }
        let current: Option<usize> = c
            .query_row(
                "SELECT length(CAST(value_json AS BLOB)) FROM projections WHERE projection_key=?1",
                [name],
                |r| r.get(0),
            )
            .optional()?;
        let bytes = current.ok_or(Error::IntegrityFailed)?;
        if bytes > limit {
            return Err(Error::InvalidInput);
        }
        charge(bytes)?;
    }
    let row: Option<(usize, usize, usize, usize, usize)> = c.query_row(
        "SELECT length(CAST(projection_key AS BLOB)),length(CAST(request_hash AS BLOB)),length(CAST(result_json AS BLOB)),length(CAST(projection_json AS BLOB)),length(CAST(recorded_at AS BLOB)) FROM commands WHERE command_id=?1",
        [command], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)),
    ).optional()?;
    let (key_len, hash_len, result_len, body_len, time_len) = row.ok_or(Error::IntegrityFailed)?;
    if key_len > 256 || hash_len > 64 || result_len > 1024 || body_len > limit || time_len > 128 {
        return Err(Error::InvalidInput);
    }
    charge(key_len + hash_len + result_len + body_len + time_len + command.len())?;
    for (kind, id) in [("command", command), ("projection", name)] {
        if kind == "projection" && !fixed_head {
            continue;
        }
        let row: Option<(String,usize,usize)> = c.query_row(
            "SELECT origin_command_id,length(CAST(content_hash AS BLOB)),length(CAST(ownership_json AS BLOB)) FROM data_inventory_records WHERE record_kind=?1 AND record_id=?2",
            params![kind,id], |r| Ok((bounded(r,0,256)?,r.get(1)?,r.get(2)?)),
        ).optional()?;
        let (origin, hash_len, owner_len) = row.ok_or(Error::IntegrityFailed)?;
        if origin != command || hash_len > 64 || owner_len > 4096 {
            return Err(Error::IntegrityFailed);
        }
        charge(origin.len() + hash_len + owner_len)?;
    }
    let row: Option<(usize,usize,usize)> = c.query_row(
        "SELECT length(CAST(base_request_hash AS BLOB)),length(CAST(inventory_json AS BLOB)),length(CAST(projection_bindings_json AS BLOB)) FROM data_inventory_commits WHERE command_id=?1",
        [command], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
    ).optional()?;
    let (hash_len, inventory_len, bindings_len) = row.ok_or(Error::IntegrityFailed)?;
    if hash_len > 64 || inventory_len > RECORD_BYTES || bindings_len > RECORD_BYTES {
        return Err(Error::InvalidInput);
    }
    charge(hash_len + inventory_len + bindings_len)
}

/// Returns only a commitment for the enclosing same-snapshot census. None is
/// unproven, never unused. Even a valid post-migration receipt cannot exclude a
/// commit with an archive primary/companion or archive publication event. Old
/// baseline membership supplies no equivalent original write-set proof.
pub(crate) fn authenticated_archive_exclusion(
    c: &Connection,
    key: &[u8; 32],
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Option<String>> {
    charge(0)?;
    let inventoried: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM data_inventory_records WHERE record_kind='command' AND record_id=?1) OR EXISTS(SELECT 1 FROM data_inventory_commits WHERE command_id=?1)",
        [command], |r| r.get(0),
    )?;
    // A failed original inventory proof must not be masked by another route.
    if inventoried {
        return Ok(None);
    }
    let Some(original) = original_charged(c, command, charge)? else {
        return Ok(None);
    };
    if archive_key(&original.key)
        || private_key(&original.key)
        || private_command(command)
        || original
            .events
            .iter()
            .any(|(event, _)| event.kind == "ordinary.archive.publication.v1")
    {
        return Ok(None);
    }
    charge_private(c, ANCHOR, ANCHOR_COMMAND, true, charge)?;
    let (_, anchor_digest) = anchor(c, key)?;
    let receipt_command = receipt_command(command);
    charge_private(c, HEAD, &receipt_command, false, charge)?;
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
        || receipt.original.primary_key != original.key
        || receipt.original.request_fingerprint != original.fingerprint
        || receipt.original.content_digest != original_digest(&original)?
    {
        return Err(Error::IntegrityFailed);
    }
    charge_private(
        c,
        &receipt.footprint.key,
        &receipt.footprint.command,
        true,
        charge,
    )?;
    let footprint = footprint::read(c, &receipt)?.ok_or(Error::IntegrityFailed)?;
    footprint::validate_original(&footprint, &original)?;
    if footprint.writes.iter().any(|write| archive_key(&write.key)) {
        return Ok(None);
    }
    if let Some(reference) = &receipt.content {
        charge_private(c, &reference.key, &reference.command, true, charge)?;
        let proof = fixed(c, &reference.key, &reference.command)?.ok_or(Error::IntegrityFailed)?;
        let content: SnapshotContent = serde_json::from_value(proof.projection)?;
        if content.format != FORMAT
            || content.receipt_command != receipt_command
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
    Ok(Some(digest(
        "CodeSwitchOS/archive-source-exclusion/exact-original/v1",
        &receipt,
    )?))
}

#[cfg(test)]
#[path = "execution_receipts_archive_exclusion_tests.rs"]
mod tests;
