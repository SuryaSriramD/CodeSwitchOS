//! Bounded protected-survivor join for archive blocker pages. Dense receipt or
//! private source survivors cannot hide an erased page original. This does not
//! attest execution continuity, current freshness, native owners or settlement.
use super::*;
const PAGE_PREFIX: &str = "ordinary.archive.v1.blocker-page.";
const PAGE_COMMAND: &str = "archive-blocker-page:";
fn add(value: String, prefix: &str, commands: &mut BTreeSet<String>) -> Result<()> {
    let suffix = value.strip_prefix(prefix).ok_or(Error::IntegrityFailed)?;
    if !hash(suffix) {
        return Err(Error::IntegrityFailed);
    }
    commands.insert(format!("{RECEIPT_PREFIX}{suffix}"));
    if commands.len() > MAX_ORPHANS {
        return Err(Error::InvalidInput);
    }
    Ok(())
}
fn retained(
    c: &Connection,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<BTreeSet<String>> {
    let mut commands = BTreeSet::new();
    // Exact private families only. Each union is indexed and capped before
    // decoding; a missing counterpart is evidence, never a discarded row.
    for (prefix, upper, is_key) in [
        (RECEIPT_PREFIX, "execution-continuity:receipt:v1;", false),
        (
            "execution-continuity:footprint:v1:",
            "execution-continuity:footprint:v1;",
            false,
        ),
        (
            "execution-continuity:content:v1:",
            "execution-continuity:content:v1;",
            false,
        ),
        (
            "execution.continuity.footprint.v1.",
            "execution.continuity.footprint.v1/",
            true,
        ),
        (CONTENT_PREFIX, "execution.continuity.snapshot.v1/", true),
    ] {
        let sql = if is_key {
            "SELECT projection_key FROM projections WHERE projection_key>=?1 AND projection_key<?2 UNION SELECT record_id FROM data_inventory_records WHERE record_kind='projection' AND record_id>=?1 AND record_id<?2 UNION SELECT projection_key FROM commands WHERE projection_key>=?1 AND projection_key<?2 ORDER BY 1 LIMIT ?3"
        } else {
            "SELECT command_id FROM commands WHERE command_id>=?1 AND command_id<?2 UNION SELECT record_id FROM data_inventory_records WHERE record_kind='command' AND record_id>=?1 AND record_id<?2 UNION SELECT command_id FROM data_inventory_commits WHERE command_id>=?1 AND command_id<?2 ORDER BY 1 LIMIT ?3"
        };
        let mut q = c.prepare(sql)?;
        let mut rows = q.query(params![prefix, upper, MAX_ORPHANS as u64 + 1])?;
        while let Some(row) = rows.next()? {
            let value = bounded(row, 0, 256)?;
            charge(value.len())?;
            add(value, prefix, &mut commands)?;
        }
    }
    let mut q = c.prepare(
        "SELECT command_id FROM commands WHERE projection_key=?1 ORDER BY command_id LIMIT ?2",
    )?;
    let mut rows = q.query(params![HEAD, MAX_ORPHANS as u64 + 1])?;
    while let Some(row) = rows.next()? {
        let value = bounded(row, 0, 256)?;
        charge(value.len())?;
        add(value, RECEIPT_PREFIX, &mut commands)?;
    }
    let length: Option<usize> = c
        .query_row(
            "SELECT length(CAST(value_json AS BLOB)) FROM projections WHERE projection_key=?1",
            [HEAD],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(length) = length {
        if length > RECORD_BYTES {
            return Err(Error::InvalidInput);
        }
        charge(length)?;
        let value: String = c.query_row(
            "SELECT value_json FROM projections WHERE projection_key=?1",
            [HEAD],
            |r| bounded(r, 0, RECORD_BYTES),
        )?;
        let hint: Receipt = serde_json::from_str(&value)?;
        // Untrusted routing only. Exact Q MAC/original/source authentication
        // below must succeed before any page classification is returned.
        commands.insert(receipt_command(&hint.original.command_id));
        if commands.len() > MAX_ORPHANS {
            return Err(Error::InvalidInput);
        }
    }
    Ok(commands)
}
pub(crate) fn retained_archive_blocker_pages(
    c: &Connection,
    key: &[u8; 32],
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<BTreeSet<String>> {
    let commands = retained(c, charge)?;
    archive_exclusion::charge_private(c, ANCHOR, ANCHOR_COMMAND, true, charge)?;
    let (_, anchor_digest) = anchor(c, key)?;
    let mut pages = BTreeSet::new();
    for command in commands {
        archive_exclusion::charge_private(c, HEAD, &command, false, charge)?;
        let proof = inventory::authenticated_command_projection_in(c, HEAD, &command)?
            .ok_or(Error::IntegrityFailed)?;
        if proof.ownership != application()
            || proof.result.first_sequence.is_some()
            || proof.result.last_sequence.is_some()
        {
            return Err(Error::IntegrityFailed);
        }
        let receipt: Receipt = serde_json::from_value(proof.projection)?;
        validate_receipt(&receipt, &command, proof.result.revision, key)?;
        if receipt.anchor_digest != anchor_digest {
            return Err(Error::IntegrityFailed);
        }
        let original = original_charged(c, &receipt.original.command_id, charge)?
            .ok_or(Error::IntegrityFailed)?;
        if receipt.original.primary_key != original.key
            || receipt.original.request_fingerprint != original.fingerprint
            || receipt.original.content_digest != original_digest(&original)?
            || original.events.iter().any(|(_, schema)| *schema != 1)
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
        if let Some(reference) = &receipt.content {
            archive_exclusion::charge_private(c, &reference.key, &reference.command, true, charge)?;
            let proof =
                fixed(c, &reference.key, &reference.command)?.ok_or(Error::IntegrityFailed)?;
            let content: SnapshotContent = serde_json::from_value(proof.projection)?;
            if content.format != FORMAT
                || content.receipt_command != command
                || content.attribution != "applicationSharedUnresolved"
                || state(Some(&content.execution))? != receipt.after
                || content_ref(&original.command, &content)? != *reference
            {
                return Err(Error::IntegrityFailed);
            }
            footprint::validate_execution(&footprint, &content.execution)?;
        } else if c.query_row(
            "SELECT EXISTS(SELECT 1 FROM projections WHERE projection_key=?1) OR EXISTS(SELECT 1 FROM commands WHERE command_id=?2) OR EXISTS(SELECT 1 FROM data_inventory_records WHERE (record_kind='projection' AND record_id=?1) OR (record_kind='command' AND record_id=?2)) OR EXISTS(SELECT 1 FROM data_inventory_commits WHERE command_id=?2)",
            params![content_key(&original.command),content_command(&original.command)],|r|r.get::<_,bool>(0),
        )? { return Err(Error::IntegrityFailed); }
        for write in &footprint.writes {
            if let Some(suffix) = write.key.strip_prefix(PAGE_PREFIX) {
                if !hash(suffix)
                    || !write.primary
                    || original.command != format!("{PAGE_COMMAND}{suffix}")
                    || write.before_revision != 0
                    || write.after_revision != 1
                {
                    return Err(Error::IntegrityFailed);
                }
                pages.insert(write.key.clone());
            }
        }
        charge(0)?;
    }
    Ok(pages)
}
