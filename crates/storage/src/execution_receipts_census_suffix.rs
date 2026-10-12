//! Bounded physical survivor interval for census controls. Every selected row
//! resolves through its exact public inventory and native original; a name
//! prefix is never membership. Old-prefix coverage remains its separate lane.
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
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Cut {
    format: u32,
    maxima: [Option<i64>; 8],
    sequence: u64,
}
impl Cut {
    pub(crate) fn sequence(&self) -> u64 {
        self.sequence
    }
    pub(crate) fn validate(&self) -> Result<()> {
        if self.format != 2 || self.maxima.contains(&Some(i64::MAX)) {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
}
pub(crate) struct Cursor {
    table: usize,
    after: Option<i64>,
}
impl Cursor {
    pub(crate) fn new() -> Self {
        Self {
            table: 0,
            after: None,
        }
    }
}
pub(crate) struct Origin {
    pub(crate) primary: String,
    pub(crate) command: String,
    sequence: u64,
}
pub(crate) fn capture(
    c: &Connection,
    sequence: u64,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Cut> {
    let mut maxima = [None; 8];
    for (i, table) in TABLES.iter().enumerate() {
        charge(512)?;
        maxima[i] = c.query_row(&format!("SELECT MAX(rowid) FROM {table}"), [], |r| r.get(0))?;
    }
    let cut = Cut {
        format: 2,
        maxima,
        sequence,
    };
    cut.validate()?;
    Ok(cut)
}
fn origin(
    c: &Connection,
    kind: InventoryRecordKind,
    id: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<String> {
    charge(512)?;
    let command=c.query_row("SELECT origin_command_id FROM data_inventory_records WHERE record_kind=?1 AND record_id=?2",params![match kind {InventoryRecordKind::Projection=>"projection",InventoryRecordKind::Command=>"command",InventoryRecordKind::Event=>"event"},id],|r|bounded(r,0,256)).optional()?.ok_or(Error::IntegrityFailed)?;
    inventory::census_relations::authenticate(c, kind, id, &command, charge)?;
    Ok(command)
}
fn selected(
    c: &Connection,
    key: &[u8; 32],
    current: &RangeCut,
    table: usize,
    id: i64,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Origin> {
    charge(512)?;
    let command = match table {
        0 | 1 => {
            let command = c.query_row(
                &format!("SELECT command_id FROM {} WHERE rowid=?1", TABLES[table]),
                [id],
                |r| bounded(r, 0, 256),
            )?;
            inventory::census_relations::authenticate(
                c,
                InventoryRecordKind::Command,
                &command,
                &command,
                charge,
            )?;
            command
        }
        2 => {
            let (kind, name): (String, String) = c.query_row(
                "SELECT record_kind,record_id FROM data_inventory_records WHERE rowid=?1",
                [id],
                |r| Ok((bounded(r, 0, 16)?, bounded(r, 1, 256)?)),
            )?;
            origin(c, inventory::census_relations::kind(&kind)?, &name, charge)?
        }
        3 => {
            let name: String = c.query_row(
                "SELECT projection_key FROM projections WHERE rowid=?1",
                [id],
                |r| bounded(r, 0, 256),
            )?;
            origin(c, InventoryRecordKind::Projection, &name, charge)?
        }
        4..=6 => {
            let sequence = if table == 5 {
                c.query_row(
                    "SELECT event_sequence FROM outbox WHERE rowid=?1",
                    [id],
                    |r| r.get::<_, i64>(0),
                )?
            } else {
                id
            };
            let (relation, _) =
                event_relations::authenticate_sequence(c, key, current, sequence, charge)?;
            if relation != event_relations::Relation::Protected {
                return Err(Error::IntegrityFailed);
            }
            // Logical FTS bytes must match the exact event, not just its rowid.
            charge(512)?;
            let sizes:(usize,usize,usize)=c.query_row("SELECT length(CAST(project_id AS BLOB)),length(CAST(kind AS BLOB)),length(CAST(body AS BLOB)) FROM event_search WHERE rowid=?1",[sequence],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
            if sizes.0 > 256 || sizes.1 > 256 || sizes.2 > MAX_COMMIT_BYTES {
                return Err(Error::InvalidInput);
            }
            charge(sizes.0 + sizes.1 + sizes.2)?;
            if !c.query_row("SELECT EXISTS(SELECT 1 FROM events e JOIN event_search s ON s.rowid=e.sequence WHERE e.sequence=?1 AND e.project_id=s.project_id AND e.kind=s.kind AND e.payload_json=s.body)",[sequence],|r|r.get::<_,bool>(0))? {return Err(Error::IntegrityFailed);}
            origin(c, InventoryRecordKind::Event, &sequence.to_string(), charge)?
        }
        // Census and startup native recipes publish no resource references.
        // Such a survivor is an explicit blocker, never a shared-owner guess.
        _ => return Err(Error::IntegrityFailed),
    };
    charge(512)?;
    let primary: String = c.query_row(
        "SELECT projection_key FROM commands WHERE command_id=?1",
        [&command],
        |r| bounded(r, 0, 256),
    )?;
    let q = if private_command(&command) {
        if !matches!(
            controls::authenticate(c, key, current, &primary, &command, charge)?,
            controls::Control::Protected(_)
        ) {
            return Err(Error::IntegrityFailed);
        }
        if command.starts_with(RECEIPT_PREFIX) {
            command.clone()
        } else {
            let hash = command
                .strip_prefix("execution-continuity:footprint:v1:")
                .or_else(|| command.strip_prefix("execution-continuity:content:v1:"))
                .ok_or(Error::IntegrityFailed)?;
            format!("{RECEIPT_PREFIX}{hash}")
        }
    } else {
        receipt_command(&command)
    };
    let (receipt, digest) = receipt_charged(c, key, &q, charge)?;
    if receipt.sequence > current.terminal.sequence
        || receipt.anchor_digest != current.anchor_digest
    {
        return Err(Error::IntegrityFailed);
    }
    authenticate_original(c, &receipt, digest, charge)?;
    Ok(Origin {
        sequence: receipt.sequence,
        primary: receipt.original.primary_key,
        command: receipt.original.command_id,
    })
}
/// None means the fixed captured upper interval is exhausted. The caller must
/// additionally prove each returned original is in its exact saved census chain
/// or a checkpointed Core. A surviving foreign row is never skipped.
pub(crate) fn next(
    c: &Connection,
    key: &[u8; 32],
    lower: &Cut,
    upper: &Cut,
    current: &RangeCut,
    cursor: &mut Cursor,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Option<Origin>> {
    lower.validate()?;
    upper.validate()?;
    if lower.sequence > upper.sequence || upper.sequence != current.terminal.sequence {
        return Err(Error::IntegrityFailed);
    }
    while cursor.table < TABLES.len() {
        let i = cursor.table;
        let after = cursor.after.or(lower.maxima[i]);
        let Some(maximum) = upper.maxima[i] else {
            if lower.maxima[i].is_some() {
                return Err(Error::IntegrityFailed);
            }
            cursor.table += 1;
            cursor.after = None;
            continue;
        };
        if lower.maxima[i].is_some_and(|old| old > maximum) {
            return Err(Error::IntegrityFailed);
        }
        charge(512)?;
        let sql = if after.is_some() {
            format!(
                "SELECT rowid FROM {} WHERE rowid>?1 AND rowid<=?2 ORDER BY rowid LIMIT 1",
                TABLES[i]
            )
        } else {
            format!(
                "SELECT rowid FROM {} WHERE rowid<=?2 ORDER BY rowid LIMIT 1",
                TABLES[i]
            )
        };
        let id: Option<i64> = c
            .query_row(&sql, params![after, maximum], |r| r.get(0))
            .optional()?;
        let Some(id) = id else {
            cursor.table += 1;
            cursor.after = None;
            continue;
        };
        let origin = selected(c, key, current, i, id, charge)?;
        if origin.sequence <= lower.sequence || origin.sequence > upper.sequence {
            return Err(Error::IntegrityFailed);
        }
        cursor.after = Some(id);
        return Ok(Some(origin));
    }
    charge(0)?;
    Ok(None)
}
