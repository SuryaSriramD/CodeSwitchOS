//! A bounded, read-only reviewer namespace census on one frozen connection.
//! Dense protected originals and reverse physical survivors are both required.
//! There is no prefix exemption, serialized completion token or dispatch grant.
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
pub(crate) struct Scan {
    cut: RangeCut,
    cursor: RangeCursor,
    maxima: [Option<i64>; 8],
    table: usize,
    after: Option<i64>,
    rows: u64,
    namespace_writes: u64,
    control_seen: bool,
    scheduler_seen: bool,
    chain: String,
}
impl Scan {
    pub(crate) fn capture(
        c: &Connection,
        key: &[u8; 32],
        charge: &mut impl FnMut(usize) -> Result<()>,
    ) -> Result<Self> {
        let cut = super::capture(c, key, charge)?;
        // Legacy baseline membership needs its own routing-content adapter.
        // A positive native FreshStore anchor plus the complete scans below
        // can qualify; the anchor alone never means current namespace absence.
        if cut.anchor_kind != ExecutionContinuityAnchorKind::FreshStore {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        let mut maxima = [None; 8];
        for (i, table) in TABLES.iter().enumerate() {
            charge(512)?;
            maxima[i] =
                c.query_row(&format!("SELECT MAX(rowid) FROM {table}"), [], |r| r.get(0))?;
            if maxima[i] == Some(i64::MAX) {
                return Err(Error::IntegrityFailed);
            }
        }
        let chain = digest("CodeSwitchOS/reviewer-namespace-cut/v1", &(&cut, &maxima))?;
        Ok(Self {
            cursor: cut.initial(),
            cut,
            maxima,
            table: 0,
            after: None,
            rows: 0,
            namespace_writes: 0,
            control_seen: false,
            scheduler_seen: false,
            chain,
        })
    }
    pub(crate) fn originals(&self) -> u64 {
        self.cursor.sequence()
    }
    pub(crate) fn rows(&self) -> u64 {
        self.rows
    }
    pub(crate) fn control_seen(&self) -> bool {
        self.control_seen
    }
    pub(crate) fn scheduler_seen(&self) -> bool {
        self.scheduler_seen
    }
    pub(crate) fn namespace_writes(&self) -> u64 {
        self.namespace_writes
    }
    pub(crate) fn complete(&self) -> Result<bool> {
        Ok(self.cut.complete(&self.cursor)? && self.table == TABLES.len())
    }
    pub(crate) fn digest(&self) -> &str {
        &self.chain
    }
    pub(crate) fn advance(
        &mut self,
        c: &Connection,
        key: &[u8; 32],
        charge: &mut impl FnMut(usize) -> Result<()>,
    ) -> Result<()> {
        if !self.cut.complete(&self.cursor)? {
            let (next, facts) = read_page(c, key, &self.cut, &self.cursor, 1, charge)?;
            let command = command_at(c, next.sequence(), charge)?;
            let (receipt, _) = receipt_charged(c, key, &command, charge)?;
            archive_exclusion::charge_private(
                c,
                &receipt.footprint.key,
                &receipt.footprint.command,
                true,
                charge,
            )?;
            let footprint = footprint::read(c, &receipt)?.ok_or(Error::IntegrityFailed)?;
            let mut selected = vec![];
            for write in footprint.writes {
                if write.key.starts_with("learning.review.") {
                    self.control_seen |= write.key == "learning.review.namespace.v1";
                    self.scheduler_seen |= write.key == "learning.review.scheduler.v1";
                    if !known_key(&write.key) {
                        return Err(Error::RequestClaimArchiveUnavailable);
                    }
                    self.namespace_writes = self
                        .namespace_writes
                        .checked_add(1)
                        .ok_or(Error::InvalidInput)?;
                    selected.push(write);
                }
            }
            // Every selected routing write is bounded by the original commit
            // footprint. Precharge serialization before allocating its bytes.
            charge(selected.len().checked_mul(512).ok_or(Error::InvalidInput)? + 4096)?;
            self.chain = digest(
                "CodeSwitchOS/reviewer-namespace-original/v1",
                &(&self.chain, &facts, selected),
            )?;
            self.cursor = next;
            return charge(0);
        }
        if self.table == TABLES.len() {
            return Err(Error::InvalidInput);
        }
        while self.table < TABLES.len() {
            let Some(maximum) = self.maxima[self.table] else {
                self.table += 1;
                self.after = None;
                continue;
            };
            charge(512)?;
            let sql = if self.after.is_some() {
                format!(
                    "SELECT rowid FROM {} WHERE rowid>?1 AND rowid<=?2 ORDER BY rowid LIMIT 1",
                    TABLES[self.table]
                )
            } else {
                format!(
                    "SELECT rowid FROM {} WHERE rowid<=?2 ORDER BY rowid LIMIT 1",
                    TABLES[self.table]
                )
            };
            let row: Option<i64> = c
                .query_row(&sql, params![self.after, maximum], |r| r.get(0))
                .optional()?;
            let Some(row) = row else {
                self.table += 1;
                self.after = None;
                continue;
            };
            let original = physical(c, key, &self.cut, self.table, row, charge)?;
            self.chain = digest(
                "CodeSwitchOS/reviewer-namespace-survivor/v1",
                &(&self.chain, self.table, row, original),
            )?;
            self.rows = self.rows.checked_add(1).ok_or(Error::InvalidInput)?;
            self.after = Some(row);
            return charge(0);
        }
        charge(0)
    }
}
fn uuid(value: &str) -> bool {
    Uuid::parse_str(value).is_ok_and(|id| !id.is_nil() && id.to_string() == value)
}
fn known_key(name: &str) -> bool {
    if matches!(
        name,
        "learning.review.scheduler.v1" | "learning.review.namespace.v1"
    ) {
        return true;
    }
    for prefix in [
        "learning.review.job.v1.",
        "learning.review.settings.v1.",
        "learning.review.quota.v1.",
    ] {
        if let Some(id) = name.strip_prefix(prefix) {
            return uuid(id);
        }
    }
    if let Some(tail) = name.strip_prefix("learning.review.catalog.v1.") {
        let Some((project, tail)) = tail.split_once('.') else {
            return false;
        };
        return uuid(project)
            && (tail == "head"
                || tail
                    .strip_prefix("page.")
                    .is_some_and(|n| n.len() == 16 && n.bytes().all(|b| b.is_ascii_digit())));
    }
    if let Some(tail) = name.strip_prefix("learning.review.evidence.v1.") {
        let Some((project, digest)) = tail.split_once('.') else {
            return false;
        };
        return uuid(project) && hash(digest);
    }
    false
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
            controls::Control::Protected(_) => {}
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

/// Historical original iteration after completed reverse coverage. It retains
/// the exact protected cut; current mutable heads are never its source.
pub(crate) struct Backfill {
    cut: RangeCut,
    cursor: RangeCursor,
}
pub(crate) struct JobOriginal {
    pub(crate) command: String,
    pub(crate) name: String,
    pub(crate) revision: u64,
    pub(crate) value: Value,
}
impl Scan {
    pub(crate) fn backfill(&self) -> Result<Backfill> {
        if !self.complete()? {
            return Err(Error::InvalidInput);
        }
        Ok(Backfill {
            cut: self.cut.clone(),
            cursor: self.cut.initial(),
        })
    }
}
impl Backfill {
    pub(crate) fn sequence(&self) -> u64 {
        self.cursor.sequence()
    }
    pub(crate) fn complete(&self) -> Result<bool> {
        self.cut.complete(&self.cursor)
    }
    pub(crate) fn next(
        &mut self,
        c: &Connection,
        key: &[u8; 32],
        charge: &mut impl FnMut(usize) -> Result<()>,
    ) -> Result<Option<JobOriginal>> {
        if self.complete()? {
            return Err(Error::InvalidInput);
        }
        let (next, _) = read_page(c, key, &self.cut, &self.cursor, 1, charge)?;
        let command = command_at(c, next.sequence(), charge)?;
        let (receipt, _) = receipt_charged(c, key, &command, charge)?;
        archive_exclusion::charge_private(
            c,
            &receipt.footprint.key,
            &receipt.footprint.command,
            true,
            charge,
        )?;
        let footprint = footprint::read(c, &receipt)?.ok_or(Error::IntegrityFailed)?;
        let selected = footprint
            .writes
            .iter()
            .filter(|w| w.key.starts_with("learning.review.job.v1."))
            .collect::<Vec<_>>();
        if selected.len() > 1
            || selected
                .first()
                .is_some_and(|w| !w.primary || w.key != receipt.original.primary_key)
        {
            return Err(Error::IntegrityFailed);
        }
        let result = if let Some(write) = selected.first() {
            original_companion::charge_original(
                c,
                &write.key,
                &receipt.original.command_id,
                charge,
            )?;
            let source = inventory::authenticated_command_projection_bounded_in(
                c,
                &write.key,
                &receipt.original.command_id,
                1024 * 1024,
            )?
            .ok_or(Error::IntegrityFailed)?;
            if source.result.revision != write.after_revision
                || footprint::value_digest(&source.projection)? != write.value_digest
            {
                return Err(Error::IntegrityFailed);
            }
            Some(JobOriginal {
                command: receipt.original.command_id,
                name: write.key.clone(),
                revision: write.after_revision,
                value: source.projection,
            })
        } else {
            None
        };
        self.cursor = next;
        charge(0)?;
        Ok(result)
    }
}
