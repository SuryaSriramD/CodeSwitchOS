//! Closed fresh-bootstrap originals and every physical survivor. Only the
//! native creation derivative or its authenticated fixed metadata recipe calls
//! this bounded proof. This is not a general legacy absence certificate.
use super::*;
const TABLES: [&str; 8] = [
    "commands",
    "data_inventory_commits",
    "data_inventory_records",
    "projections",
    "events",
    "outbox",
    "event_search",
    "data_inventory_references",
];
/// Every protected original must be one exact member in this ordered recipe;
/// every public/private survivor must resolve back to that member or genesis.
/// A count/empty mutable head alone is never this proof.
pub(crate) fn authenticate(
    c: &Connection,
    key: &[u8; 32],
    expected: &[(&str, &str)],
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<String> {
    if expected.len() > 8 {
        return Err(Error::InvalidInput);
    }
    let cut = capture(c, key, charge)?;
    if cut.anchor_kind != ExecutionContinuityAnchorKind::FreshStore
        || cut.terminal.sequence != expected.len() as u64
    {
        return Err(Error::RequestClaimArchiveUnavailable);
    }
    let mut cursor = cut.initial();
    let mut chain = digest("CodeSwitchOS/fresh-archive/closed-originals/v1", &cut)?;
    for &(primary, original) in expected {
        let (next, facts) = read_page(c, key, &cut, &cursor, 1, charge)?;
        let q = command_at(c, next.sequence(), charge)?;
        let (receipt, _) = receipt_charged(c, key, &q, charge)?;
        if receipt.original.command_id != original || receipt.original.primary_key != primary {
            return Err(Error::IntegrityFailed);
        }
        chain = digest("CodeSwitchOS/fresh-archive/original/v1", &(&chain, facts))?;
        cursor = next;
    }
    if !cut.complete(&cursor)? {
        return Err(Error::IntegrityFailed);
    }
    // These recipes have at most eight small metadata originals. Bound physical
    // work independently of any tampered MAX/COUNT or historical table size.
    let mut rows = 0usize;
    for (table, name) in TABLES.iter().enumerate() {
        let mut after: Option<i64> = None;
        loop {
            charge(512)?;
            let sql = if after.is_some() {
                format!("SELECT rowid FROM {name} WHERE rowid>?1 ORDER BY rowid LIMIT 1")
            } else {
                format!("SELECT rowid FROM {name} WHERE ?1 IS NULL ORDER BY rowid LIMIT 1")
            };
            let Some(row) = c
                .query_row(&sql, [after], |r| r.get::<_, i64>(0))
                .optional()?
            else {
                break;
            };
            rows = rows.checked_add(1).ok_or(Error::InvalidInput)?;
            if rows > 512 || row == i64::MAX {
                return Err(Error::InvalidInput);
            }
            let selected = physical(c, key, &cut, table, row, charge)?;
            let allowed = selected.0 == ANCHOR && selected.1 == ANCHOR_COMMAND
                || expected
                    .iter()
                    .any(|&(primary, original)| selected.0 == primary && selected.1 == original);
            // Private controls return their original relation below, never an
            // exemption based on a reserved prefix or a coincidental rowid.
            if !allowed {
                return Err(Error::IntegrityFailed);
            }
            chain = digest(
                "CodeSwitchOS/fresh-archive/survivor/v1",
                &(&chain, table, row, selected),
            )?;
            after = Some(row);
        }
    }
    charge(0)?;
    Ok(chain)
}
/// Read the bounded protected original order for the closed provider metadata
/// adapter. This is historical identity only; its caller authenticates each
/// fixed recipe and then calls `authenticate` for reverse physical closure.
pub(crate) fn metadata_originals(
    c: &Connection,
    key: &[u8; 32],
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Vec<(String, String)>> {
    let cut = capture(c, key, charge)?;
    if cut.anchor_kind != ExecutionContinuityAnchorKind::FreshStore || cut.terminal.sequence > 8 {
        return Err(Error::RequestClaimArchiveUnavailable);
    }
    let mut cursor = cut.initial();
    let mut originals = Vec::with_capacity(8);
    charge(8 * 1024)?;
    while !cut.complete(&cursor)? {
        let (next, _) = read_page(c, key, &cut, &cursor, 1, charge)?;
        let q = command_at(c, next.sequence(), charge)?;
        let (receipt, _) = receipt_charged(c, key, &q, charge)?;
        originals.push((receipt.original.primary_key, receipt.original.command_id));
        cursor = next;
    }
    Ok(originals)
}
pub(crate) fn metadata_original(
    c: &Connection,
    primary: &str,
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<CommandEvidence> {
    charge(512)?;
    let (body, result): (usize, String) = c.query_row(
        "SELECT length(CAST(projection_json AS BLOB)),result_json FROM commands WHERE command_id=?1",
        [command], |r| Ok((r.get(0)?, bounded(r,1,1024)?)),
    )?;
    if body > 64 * 1024 {
        return Err(Error::InvalidInput);
    }
    charge(body + result.len())?;
    let result: CommitResult = serde_json::from_str(&result)?;
    match (result.first_sequence, result.last_sequence) {
        (None, None) => {}
        (Some(first), Some(last)) if first == last && first > 0 => {
            let bytes: usize = c.query_row(
                "SELECT length(CAST(payload_json AS BLOB)) FROM events WHERE sequence=?1",
                [first],
                |r| r.get(0),
            )?;
            if bytes > 64 * 1024 {
                return Err(Error::InvalidInput);
            }
            charge(bytes + 1024)?;
        }
        _ => return Err(Error::IntegrityFailed),
    }
    original_preflight(c, command, charge)?;
    let original = original_charged(c, command, charge)?.ok_or(Error::IntegrityFailed)?;
    if original.key != primary {
        return Err(Error::IntegrityFailed);
    }
    charge(original.projection_json.len() + original.result_json.len())?;
    Ok(CommandEvidence {
        projection: serde_json::from_str(&original.projection_json)?,
        result: serde_json::from_str(&original.result_json)?,
        events: original.events.into_iter().map(|(e, _)| e).collect(),
    })
}
fn inventory_origin(
    c: &Connection,
    kind: InventoryRecordKind,
    id: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<String> {
    charge(512)?;
    let name = match kind {
        InventoryRecordKind::Projection => "projection",
        InventoryRecordKind::Command => "command",
        InventoryRecordKind::Event => "event",
    };
    let command=c.query_row("SELECT origin_command_id FROM data_inventory_records WHERE record_kind=?1 AND record_id=?2",params![name,id],|r|bounded(r,0,256)).optional()?.ok_or(Error::IntegrityFailed)?;
    inventory::census_relations::authenticate(c, kind, id, &command, charge)?;
    Ok(command)
}
/// Return an authenticated original relation. Native anchor controls are
/// recognized only by their fixed internal recipe, never their textual prefix.
fn original(
    c: &Connection,
    key: &[u8; 32],
    cut: &RangeCut,
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<(String, String)> {
    charge(512)?;
    let primary: String = c.query_row(
        "SELECT projection_key FROM commands WHERE command_id=?1",
        [command],
        |r| bounded(r, 0, 256),
    )?;
    if private_command(command) {
        match controls::authenticate(c, key, cut, &primary, command, charge)? {
            controls::Control::Anchor => {}
            controls::Control::Protected(_) => {
                let q = if command.starts_with(RECEIPT_PREFIX) {
                    command.to_owned()
                } else {
                    format!(
                        "{RECEIPT_PREFIX}{}",
                        command.rsplit(':').next().ok_or(Error::IntegrityFailed)?
                    )
                };
                let (receipt, _) = receipt_charged(c, key, &q, charge)?;
                return Ok((receipt.original.primary_key, receipt.original.command_id));
            }
            _ => return Err(Error::IntegrityFailed),
        }
    } else {
        let (receipt, digest) = receipt_charged(c, key, &receipt_command(command), charge)?;
        if receipt.original.command_id != command
            || receipt.original.primary_key != primary
            || receipt.anchor_digest != cut.anchor_digest
            || receipt.sequence > cut.terminal.sequence
        {
            return Err(Error::IntegrityFailed);
        }
        authenticate_original(c, &receipt, digest, charge)?;
    }
    Ok((primary, command.to_owned()))
}
fn physical(
    c: &Connection,
    key: &[u8; 32],
    cut: &RangeCut,
    table: usize,
    row: i64,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<(String, String)> {
    charge(512)?;
    let (kind, id) = match table {
        0 | 1 => (
            InventoryRecordKind::Command,
            c.query_row(
                &format!("SELECT command_id FROM {} WHERE rowid=?1", TABLES[table]),
                [row],
                |r| bounded(r, 0, 256),
            )?,
        ),
        2 | 7 => {
            let (kind, id): (String, String) = c.query_row(
                &format!(
                    "SELECT record_kind,record_id FROM {} WHERE rowid=?1",
                    TABLES[table]
                ),
                [row],
                |r| Ok((bounded(r, 0, 16)?, bounded(r, 1, 256)?)),
            )?;
            (inventory::census_relations::kind(&kind)?, id)
        }
        3 => (
            InventoryRecordKind::Projection,
            c.query_row(
                "SELECT projection_key FROM projections WHERE rowid=?1",
                [row],
                |r| bounded(r, 0, 256),
            )?,
        ),
        4..=6 => {
            let sequence = if table == 5 {
                c.query_row(
                    "SELECT event_sequence FROM outbox WHERE rowid=?1",
                    [row],
                    |r| r.get::<_, i64>(0),
                )?
            } else {
                row
            };
            let (relation, _) =
                event_relations::authenticate_sequence(c, key, cut, sequence, charge)?;
            if relation != event_relations::Relation::Protected {
                return Err(Error::IntegrityFailed);
            }
            charge(512)?;
            let sizes:(usize,usize,usize)=c.query_row("SELECT length(CAST(project_id AS BLOB)),length(CAST(kind AS BLOB)),length(CAST(body AS BLOB)) FROM event_search WHERE rowid=?1",[sequence],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
            if sizes.0 > 256 || sizes.1 > 256 || sizes.2 > MAX_COMMIT_BYTES {
                return Err(Error::InvalidInput);
            }
            charge(sizes.0 + sizes.1 + sizes.2)?;
            if !c.query_row("SELECT EXISTS(SELECT 1 FROM events e JOIN event_search s ON s.rowid=e.sequence WHERE e.sequence=?1 AND e.project_id=s.project_id AND e.kind=s.kind AND e.payload_json=s.body)",[sequence],|r|r.get::<_,bool>(0))? {return Err(Error::IntegrityFailed);}
            (InventoryRecordKind::Event, sequence.to_string())
        }
        _ => return Err(Error::IntegrityFailed),
    };
    let command = inventory_origin(c, kind, &id, charge)?;
    let selected = original(c, key, cut, &command, charge)?;
    if kind == InventoryRecordKind::Projection && !private_key(&id) {
        original_companion::charge_original(c, &selected.0, &command, charge)?;
        let n: usize = c.query_row(
            "SELECT length(CAST(value_json AS BLOB)) FROM projections WHERE projection_key=?1",
            [&id],
            |r| r.get(0),
        )?;
        if n > MAX_COMMIT_BYTES {
            return Err(Error::InvalidInput);
        }
        charge(n)?;
        let (revision, bytes): (u64, String) = c.query_row(
            "SELECT revision,value_json FROM projections WHERE projection_key=?1",
            [&id],
            |r| Ok((r.get(0)?, bounded(r, 1, MAX_COMMIT_BYTES)?)),
        )?;
        let projection = Projection {
            revision,
            value: serde_json::from_str(&bytes)?,
        };
        if selected.0 == id {
            original_companion::authenticate_primary(c, key, &id, &command, &projection, charge)?;
        } else {
            original_companion::authenticate(
                c,
                key,
                &selected.0,
                &command,
                &id,
                &projection,
                charge,
            )?;
        }
    }
    Ok(selected)
}
