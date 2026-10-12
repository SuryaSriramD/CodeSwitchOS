//! Indexed historical Q range, not the global survivor/ownership census.
//! Only the enclosing retained native run supplies snapshot/stamp continuity.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RangeCut {
    anchor_kind: ExecutionContinuityAnchorKind,
    anchor_digest: String,
    baseline: State,
    baseline_through: u64,
    terminal: RangeCursor,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RangeCursor {
    sequence: u64,
    command: Option<String>,
    digest: String,
    state: State,
    through: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RangeFact {
    sequence: u64,
    receipt_digest: String,
    original_digest: String,
    request_digest: String,
    primary_digest: String,
    command_digest: String,
    footprint_digest: String,
    content_digest: Option<String>,
    event_count: u64,
    first_event: Option<u64>,
    last_event: Option<u64>,
    write_count: u64,
}
impl RangeCut {
    pub(crate) fn initial(&self) -> RangeCursor {
        RangeCursor {
            sequence: 0,
            command: None,
            digest: self.anchor_digest.clone(),
            state: self.baseline.clone(),
            through: self.baseline_through,
        }
    }
    pub(crate) fn validate(&self) -> Result<()> {
        if !hash(&self.anchor_digest) || !hash(&self.baseline.digest) {
            return Err(Error::IntegrityFailed);
        }
        self.terminal.validate()?;
        if self.terminal.sequence == 0 && self.terminal != self.initial() {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
    pub(crate) fn complete(&self, cursor: &RangeCursor) -> Result<bool> {
        self.validate()?;
        cursor.validate()?;
        if cursor.sequence > self.terminal.sequence
            || (cursor.sequence == 0 && *cursor != self.initial())
            || (cursor.sequence == self.terminal.sequence && *cursor != self.terminal)
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(cursor.sequence == self.terminal.sequence)
    }
    pub(crate) fn terminal_sequence(&self) -> u64 {
        self.terminal.sequence
    }
}
impl RangeCursor {
    fn validate(&self) -> Result<()> {
        if !hash(&self.digest)
            || !hash(&self.state.digest)
            || (self.sequence == 0) != self.command.is_none()
        {
            return Err(Error::IntegrityFailed);
        }
        if let Some(command) = &self.command {
            validate_id(command)?;
            if !command.starts_with(RECEIPT_PREFIX) {
                return Err(Error::IntegrityFailed);
            }
        }
        Ok(())
    }
    pub(crate) fn sequence(&self) -> u64 {
        self.sequence
    }
}
impl RangeFact {
    pub(crate) fn validate(&self, sequence: u64) -> Result<()> {
        if match (self.first_event, self.last_event) {
            (None, None) => self.event_count != 0,
            (Some(first), Some(last)) => {
                first == 0 || last < first || last - first + 1 != self.event_count
            }
            _ => true,
        } || self.sequence != sequence
            || self.sequence == 0
            || ![
                &self.receipt_digest,
                &self.original_digest,
                &self.request_digest,
                &self.primary_digest,
                &self.command_digest,
                &self.footprint_digest,
            ]
            .into_iter()
            .all(|v| hash(v))
            || self.content_digest.as_ref().is_some_and(|v| !hash(v))
            || self.event_count > MAX_PAGE_SIZE as u64
            || self.write_count == 0
            || self.write_count > MAX_DEPENDENT_PROJECTIONS as u64 + 1
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
}

fn anchor_charged(
    c: &Connection,
    key: &[u8; 32],
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<(Anchor, String)> {
    charge(512)?;
    archive_exclusion::charge_private(c, ANCHOR, ANCHOR_COMMAND, true, charge)?;
    anchor(c, key)
}

/// Exact indexed locator only. A second row at the same revision refuses.
fn command_at(
    c: &Connection,
    sequence: u64,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<String> {
    charge(512)?;
    let mut q=c.prepare("SELECT command_id FROM commands INDEXED BY commands_projection_revision WHERE projection_key=?1 AND CAST(json_extract(result_json,'$.revision') AS INTEGER)=?2 ORDER BY command_id LIMIT 2")?;
    let names = q
        .query_map(params![HEAD, sequence], |r| bounded(r, 0, 256))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if names.len() != 1 {
        return Err(Error::IntegrityFailed);
    }
    Ok(names[0].clone())
}

fn receipt_charged(
    c: &Connection,
    key: &[u8; 32],
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<(Receipt, String)> {
    archive_exclusion::charge_private(c, HEAD, command, false, charge)?;
    let proof = inventory::authenticated_command_projection_in(c, HEAD, command)?
        .ok_or(Error::IntegrityFailed)?;
    if proof.ownership != application()
        || proof.result.first_sequence.is_some()
        || proof.result.last_sequence.is_some()
    {
        return Err(Error::IntegrityFailed);
    }
    let digest = digest(
        "CodeSwitchOS/execution-continuity/receipt/v1",
        &proof.projection,
    )?;
    let receipt: Receipt = serde_json::from_value(proof.projection)?;
    validate_receipt(&receipt, command, proof.result.revision, key)?;
    charge(0)?;
    Ok((receipt, digest))
}

/// P need not have public inventory: its exact full bytes/events are bound by
/// Q. Public ownership and missing inventory are distinct unclosed relations.
/// Length-only preflight precedes every original/body/event copy and decode.
fn original_preflight(
    c: &Connection,
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    charge(512)?;
    let sizes: (usize, usize, usize, usize, usize) = c.query_row(
        "SELECT length(CAST(projection_key AS BLOB)),length(CAST(request_hash AS BLOB)),length(CAST(result_json AS BLOB)),length(CAST(projection_json AS BLOB)),length(CAST(recorded_at AS BLOB)) FROM commands WHERE command_id=?1",
        [command], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)),
    ).optional()?.ok_or(Error::IntegrityFailed)?;
    if sizes.0 > 256
        || sizes.1 > 64
        || sizes.2 > 1024
        || sizes.3 > MAX_COMMIT_BYTES
        || sizes.4 > 128
    {
        return Err(Error::InvalidInput);
    }
    charge(sizes.0 + sizes.1 + sizes.2 + sizes.3 + sizes.4 + command.len())?;
    charge(sizes.2)?; // the separate bounded locator decode below
    let result: String = c.query_row(
        "SELECT result_json FROM commands WHERE command_id=?1",
        [command],
        |r| bounded(r, 0, 1024),
    )?;
    let result: CommitResult = serde_json::from_str(&result)?;
    match (result.first_sequence, result.last_sequence) {
        (None, None) => {}
        (Some(first), Some(last))
            if first > 0 && last >= first && last - first < MAX_PAGE_SIZE as u64 =>
        {
            let mut q = c.prepare("SELECT length(CAST(event_id AS BLOB)),length(CAST(project_id AS BLOB)),length(CAST(kind AS BLOB)),length(CAST(payload_json AS BLOB)),length(CAST(recorded_at AS BLOB)) FROM events WHERE sequence>=?1 AND sequence<=?2 ORDER BY sequence")?;
            let mut rows = q.query(params![first, last])?;
            let mut count = 0;
            while let Some(r) = rows.next()? {
                let sizes: (usize, usize, usize, usize, usize) =
                    (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?);
                if sizes.0 > 256
                    || sizes.1 > 256
                    || sizes.2 > 256
                    || sizes.3 > MAX_COMMIT_BYTES
                    || sizes.4 > 128
                {
                    return Err(Error::InvalidInput);
                }
                charge(sizes.0 + sizes.1 + sizes.2 + sizes.3 + sizes.4 + 16)?;
                count += 1;
            }
            if count != last - first + 1 {
                return Err(Error::IntegrityFailed);
            }
        }
        _ => return Err(Error::IntegrityFailed),
    }
    charge(0)
}

fn authenticate_original(
    c: &Connection,
    receipt: &Receipt,
    receipt_digest: String,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<RangeFact> {
    original_preflight(c, &receipt.original.command_id, charge)?;
    let row = original(c, &receipt.original.command_id)?.ok_or(Error::IntegrityFailed)?;
    if row.key != receipt.original.primary_key
        || row.fingerprint != receipt.original.request_fingerprint
        || original_digest(&row)? != receipt.original.content_digest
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
    let footprint = footprint::read(c, receipt)?.ok_or(Error::IntegrityFailed)?;
    footprint::validate_original(&footprint, &row)?;
    if let Some(reference) = &receipt.content {
        archive_exclusion::charge_private(c, &reference.key, &reference.command, true, charge)?;
        let proof = fixed(c, &reference.key, &reference.command)?.ok_or(Error::IntegrityFailed)?;
        let content: SnapshotContent = serde_json::from_value(proof.projection)?;
        if content.format != FORMAT
            || content.receipt_command != receipt_command(&row.command)
            || content.attribution != "applicationSharedUnresolved"
            || state(Some(&content.execution))? != receipt.after
            || content_ref(&row.command, &content)? != *reference
        {
            return Err(Error::IntegrityFailed);
        }
        footprint::validate_execution(&footprint, &content.execution)?;
    } else {
        charge(512)?;
        let retained:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM commands WHERE command_id=?1) OR EXISTS(SELECT 1 FROM projections WHERE projection_key=?2) OR EXISTS(SELECT 1 FROM data_inventory_records WHERE (record_kind='command' AND record_id=?1) OR (record_kind='projection' AND record_id=?2)) OR EXISTS(SELECT 1 FROM data_inventory_commits WHERE command_id=?1)",params![content_command(&row.command),content_key(&row.command)],|r|r.get(0))?;
        if retained {
            return Err(Error::IntegrityFailed);
        }
    }
    let result: CommitResult = serde_json::from_str(&row.result_json)?;
    charge(0)?;
    Ok(RangeFact {
        sequence: receipt.sequence,
        receipt_digest,
        original_digest: receipt.original.content_digest.clone(),
        request_digest: receipt.original.request_fingerprint.clone(),
        primary_digest: hex::encode(Sha256::digest(row.key.as_bytes())),
        command_digest: hex::encode(Sha256::digest(row.command.as_bytes())),
        footprint_digest: receipt.footprint.digest.clone(),
        content_digest: receipt.content.as_ref().map(|v| v.digest.clone()),
        event_count: row.events.len() as u64,
        first_event: result.first_sequence,
        last_event: result.last_sequence,
        write_count: footprint.writes.len() as u64,
    })
}

/// Capture an exact historical cut; this does not enumerate survivors/orphans.
pub(crate) fn capture(
    c: &Connection,
    key: &[u8; 32],
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<RangeCut> {
    let (anchor, anchor_digest) = anchor_charged(c, key, charge)?;
    charge(512)?;
    let latest:Option<(String,u64)>=c.query_row("SELECT command_id,CAST(json_extract(result_json,'$.revision') AS INTEGER) FROM commands INDEXED BY commands_projection_revision WHERE projection_key=?1 ORDER BY CAST(json_extract(result_json,'$.revision') AS INTEGER) DESC LIMIT 1",[HEAD],|r|Ok((bounded(r,0,256)?,r.get(1)?))).optional()?;
    let terminal = if let Some((command, sequence)) = latest {
        if command_at(c, sequence, charge)? != command {
            return Err(Error::IntegrityFailed);
        }
        archive_exclusion::charge_private(c, HEAD, &command, true, charge)?;
        let current = head(c, &anchor_digest, key)?.ok_or(Error::IntegrityFailed)?;
        if current.command != command || current.receipt.sequence != sequence {
            return Err(Error::IntegrityFailed);
        }
        authenticate_original(c, &current.receipt, current.digest.clone(), charge)?;
        RangeCursor {
            sequence,
            command: Some(command),
            digest: current.digest,
            state: current.receipt.after,
            through: current.receipt.through_event_sequence,
        }
    } else {
        if c.query_row("SELECT EXISTS(SELECT 1 FROM projections WHERE projection_key=?1) OR EXISTS(SELECT 1 FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1)",[HEAD],|r|r.get::<_,bool>(0))? {return Err(Error::IntegrityFailed);}
        RangeCursor {
            sequence: 0,
            command: None,
            digest: anchor_digest.clone(),
            state: anchor.baseline.clone(),
            through: anchor.through_event_sequence,
        }
    };
    charge(512)?;
    let bytes: Option<usize> = c
        .query_row(
            "SELECT length(CAST(value_json AS BLOB)) FROM projections WHERE projection_key=?1",
            [EXECUTION],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(bytes) = bytes {
        if bytes > MAX_COMMIT_BYTES {
            return Err(Error::InvalidInput);
        }
        charge(bytes)?;
    }
    if state(execution(c)?.as_ref())? != terminal.state || event_watermark(c)? != terminal.through {
        return Err(Error::IntegrityFailed);
    }
    let result = RangeCut {
        anchor_kind: anchor.kind,
        anchor_digest,
        baseline: anchor.baseline,
        baseline_through: anchor.through_event_sequence,
        terminal,
    };
    result.validate()?;
    charge(0)?;
    Ok(result)
}

/// Reauthenticate cut and each selected original in this invocation's snapshot.
pub(crate) fn read_page(
    c: &Connection,
    key: &[u8; 32],
    cut: &RangeCut,
    cursor: &RangeCursor,
    limit: usize,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<(RangeCursor, Vec<RangeFact>)> {
    if limit == 0 || limit > 64 || cut.complete(cursor)? {
        return Err(Error::InvalidInput);
    }
    let (anchor, anchor_digest) = anchor_charged(c, key, charge)?;
    if anchor_digest != cut.anchor_digest
        || anchor.kind != cut.anchor_kind
        || anchor.baseline != cut.baseline
        || anchor.through_event_sequence != cut.baseline_through
    {
        return Err(Error::IntegrityFailed);
    }
    // Exact historical terminal, never today's mutable head.
    let terminal_command = command_at(c, cut.terminal.sequence, charge)?;
    if Some(&terminal_command) != cut.terminal.command.as_ref() {
        return Err(Error::IntegrityFailed);
    }
    let (terminal, terminal_digest) = receipt_charged(c, key, &terminal_command, charge)?;
    if terminal.anchor_digest != cut.anchor_digest
        || terminal_digest != cut.terminal.digest
        || terminal.after != cut.terminal.state
        || terminal.through_event_sequence != cut.terminal.through
    {
        return Err(Error::IntegrityFailed);
    }
    authenticate_original(c, &terminal, terminal_digest, charge)?;
    let mut next = cursor.clone();
    let mut facts = Vec::new();
    while facts.len() < limit && next.sequence < cut.terminal.sequence {
        let sequence = next.sequence.checked_add(1).ok_or(Error::InvalidInput)?;
        let command = command_at(c, sequence, charge)?;
        let (receipt, digest) = receipt_charged(c, key, &command, charge)?;
        if receipt.anchor_digest != cut.anchor_digest
            || receipt.previous_digest != next.digest
            || receipt.before != next.state
            || receipt.through_event_sequence < next.through
        {
            return Err(Error::IntegrityFailed);
        }
        let fact = authenticate_original(c, &receipt, digest.clone(), charge)?;
        fact.validate(sequence)?;
        let event_continuity = match (fact.first_event, fact.last_event) {
            (None, None) => receipt.through_event_sequence == next.through,
            (Some(first), Some(last)) => {
                next.through.checked_add(1) == Some(first) && last == receipt.through_event_sequence
            }
            _ => false,
        };
        if !event_continuity {
            return Err(Error::IntegrityFailed);
        }
        facts.push(fact);
        next = RangeCursor {
            sequence,
            command: Some(command),
            digest,
            state: receipt.after,
            through: receipt.through_event_sequence,
        };
    }
    cut.complete(&next)?;
    charge(0)?;
    Ok((next, facts))
}

#[path = "execution_receipts_census_surfaces.rs"]
pub(crate) mod surfaces;

#[path = "execution_receipts_census_event_relations.rs"]
pub(crate) mod event_relations;

#[path = "execution_receipts_census_search.rs"]
pub(crate) mod search;

#[path = "execution_receipts_census_projection_resources.rs"]
pub(crate) mod projection_resources;

#[path = "execution_receipts_census_controls.rs"]
pub(crate) mod controls;

#[path = "execution_receipts_census_resume.rs"]
pub(crate) mod resume;

#[path = "execution_receipts_census_suffix.rs"]
pub(crate) mod suffix;

#[path = "execution_receipts_review_namespace.rs"]
pub(crate) mod review_namespace;

#[path = "execution_receipts_census_blob_owners.rs"]
pub(crate) mod blob_owners;

#[path = "execution_receipts_fresh_archive.rs"]
pub(crate) mod fresh_archive;

#[path = "execution_receipts_namespace_census.rs"]
pub(crate) mod namespace;
