//! A bounded, read-only selected native namespace census on one frozen connection.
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
/// Only these reserved learning domains have per-revision routing companions. Matching the
/// full selected UUID suffix prevents another project's memory version from
/// affecting this cut. Even malformed suffixes remain occupied, never absent.
pub(crate) fn related_write(selected: &str, written: &str) -> bool {
    selected
        .strip_prefix("project.learning.memory-control.v1.")
        .is_some_and(|suffix| {
            written.starts_with(&format!(
                "project.learning.memory-control-version.v1.{suffix}."
            ))
        })
        || selected
            .strip_prefix("learning-proposal:")
            .is_some_and(|suffix| written.starts_with(&format!("learning-version:{suffix}:")))
}
/// Closed selected artifact domain only. Its namespace includes every original
/// request even when a mutable index locator disappeared. A prefix-shaped
/// original without the fixed two-write recipe cannot preserve currentness.
pub(crate) fn authenticate_related_original(
    c: &Connection,
    key: &[u8; 32],
    selected: &str,
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    if let Some(project) = selected.strip_prefix("artifact.check.index.v1.") {
        let prefix = format!("artifact-check:{project}:");
        if let Some(id) = command.strip_prefix(&prefix) {
            let project_id = Uuid::parse_str(project).map_err(|_| Error::IntegrityFailed)?;
            let request_id = Uuid::parse_str(id).map_err(|_| Error::IntegrityFailed)?;
            if project_id.is_nil()
                || project_id.to_string() != project
                || request_id.is_nil()
                || request_id.to_string() != id
                || super::super::artifact_checks::read_original_in(
                    c, key, project_id, request_id, charge,
                )?
                .is_none()
            {
                return Err(Error::IntegrityFailed);
            }
        }
    }
    Ok(())
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Binding {
    pub(crate) primary: String,
    pub(crate) original: String,
    pub(crate) sequence: u64,
    pub(crate) revision: u64,
    pub(crate) digest: String,
}
pub(crate) struct Scan {
    cut: RangeCut,
    cursor: RangeCursor,
    maxima: [Option<i64>; 8],
    table: usize,
    after: Option<i64>,
    rows: u64,
    namespace_writes: u64,
    selected: String,
    bootstrap: String,
    chain: String,
    latest: Option<Binding>,
}
impl Scan {
    pub(crate) fn capture(
        c: &Connection,
        key: &[u8; 32],
        selected: &str,
        bootstrap: &str,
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
        let chain = digest(
            "CodeSwitchOS/native-namespace-cut/v1",
            &(&cut, &maxima, selected, bootstrap),
        )?;
        Ok(Self {
            cursor: cut.initial(),
            cut,
            maxima,
            table: 0,
            after: None,
            rows: 0,
            namespace_writes: 0,
            selected: selected.into(),
            bootstrap: bootstrap.into(),
            chain,
            latest: None,
        })
    }
    pub(crate) fn cut(&self) -> RangeCut {
        self.cut.clone()
    }
    pub(crate) fn latest(&self) -> Option<&Binding> {
        self.latest.as_ref()
    }
    pub(crate) fn originals(&self) -> u64 {
        self.cursor.sequence()
    }
    pub(crate) fn rows(&self) -> u64 {
        self.rows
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
    fn advance_original(
        &mut self,
        c: &Connection,
        key: &[u8; 32],
        charge: &mut impl FnMut(usize) -> Result<()>,
    ) -> Result<()> {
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
        authenticate_related_original(
            c,
            key,
            &self.selected,
            &receipt.original.command_id,
            charge,
        )?;
        let mut selected = vec![];
        for write in footprint.writes {
            if write.key == self.selected {
                if self.latest.as_ref().map_or(0, |v| v.revision) != write.before_revision {
                    return Err(Error::IntegrityFailed);
                }
                self.latest = Some(Binding {
                    primary: receipt.original.primary_key.clone(),
                    original: receipt.original.command_id.clone(),
                    sequence: receipt.sequence,
                    revision: write.after_revision,
                    digest: write.value_digest.clone(),
                });
            }
            if write.key == self.selected
                || write.key == self.bootstrap
                || related_write(&self.selected, &write.key)
                || self
                    .selected
                    .strip_prefix("artifact.check.index.v1.")
                    .is_some_and(|project| {
                        receipt
                            .original
                            .command_id
                            .starts_with(&format!("artifact-check:{project}:"))
                    })
            {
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
            "CodeSwitchOS/native-namespace-original/v1",
            &(&self.chain, &facts, selected),
        )?;
        self.cursor = next;
        charge(0)
    }
    pub(crate) fn advance(
        &mut self,
        c: &Connection,
        key: &[u8; 32],
        charge: &mut impl FnMut(usize) -> Result<()>,
    ) -> Result<()> {
        if !self.cut.complete(&self.cursor)? {
            return self.advance_original(c, key, charge);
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
                "CodeSwitchOS/native-namespace-survivor/v1",
                &(&self.chain, self.table, row, original),
            )?;
            self.rows = self.rows.checked_add(1).ok_or(Error::InvalidInput)?;
            self.after = Some(row);
            return charge(0);
        }
        charge(0)
    }
}
#[cfg(test)]
thread_local! {
    static PHYSICAL_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static COHORT_FANOUT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static PHYSICAL_TABLES: std::cell::Cell<[usize; 8]> = const { std::cell::Cell::new([0; 8]) };
}
#[cfg(test)]
pub(crate) fn cohort_counts_for_test(reset: bool) -> (usize, usize) {
    let result = (PHYSICAL_READS.get(), COHORT_FANOUT.get());
    if reset {
        PHYSICAL_READS.set(0);
        COHORT_FANOUT.set(0);
        PHYSICAL_TABLES.set([0; 8]);
    }
    result
}
#[cfg(test)]
pub(crate) fn cohort_tables_for_test() -> [usize; 8] {
    PHYSICAL_TABLES.get()
}
/// One original native owner for a small fixed set. Each selected original pass
/// is unchanged; only selection-independent physical authentication is shared.
/// Callers must supply an actual transaction. No row proof escapes a page.
pub(crate) struct Cohort {
    members: Vec<Scan>,
    interrupted: bool,
}
impl Cohort {
    pub(crate) fn capture(
        tx: &rusqlite::Transaction<'_>,
        key: &[u8; 32],
        selections: &[(String, String)],
        charge: &mut impl FnMut(usize) -> Result<()>,
    ) -> Result<Self> {
        if !(2..=4).contains(&selections.len()) {
            return Err(Error::InvalidInput);
        }
        for (i, (selected, bootstrap)) in selections.iter().enumerate() {
            if selected.is_empty()
                || selected.len() > 256
                || bootstrap.is_empty()
                || bootstrap.len() > 256
                || selected == bootstrap
                || selections[..i].iter().any(|(a, b)| {
                    a == selected || b == bootstrap || a == bootstrap || b == selected
                })
            {
                return Err(Error::InvalidInput);
            }
        }
        charge(
            selections
                .len()
                .checked_mul(4096)
                .ok_or(Error::InvalidInput)?,
        )?;
        let mut members = Vec::with_capacity(selections.len());
        for (selected, bootstrap) in selections {
            let scan = Scan::capture(tx, key, selected, bootstrap, charge)?;
            if members
                .first()
                .is_some_and(|first: &Scan| first.cut != scan.cut || first.maxima != scan.maxima)
            {
                return Err(Error::IntegrityFailed);
            }
            members.push(scan);
        }
        charge(0)?;
        Ok(Self {
            members,
            interrupted: false,
        })
    }
    pub(crate) fn cut(&self) -> RangeCut {
        self.members[0].cut()
    }
    pub(crate) fn member(&self, index: usize) -> Result<&Scan> {
        self.members.get(index).ok_or(Error::InvalidInput)
    }
    pub(crate) fn len(&self) -> usize {
        self.members.len()
    }
    pub(crate) fn original_records(&self) -> u64 {
        self.members.iter().map(Scan::originals).sum()
    }
    pub(crate) fn physical_rows(&self) -> u64 {
        self.members[0].rows()
    }
    pub(crate) fn complete(&self) -> Result<bool> {
        if self.interrupted {
            return Ok(false);
        }
        for member in &self.members {
            if !member.complete()? {
                return Ok(false);
            }
        }
        Ok(true)
    }
    pub(crate) fn advance(
        &mut self,
        tx: &rusqlite::Transaction<'_>,
        key: &[u8; 32],
        charge: &mut impl FnMut(usize) -> Result<()>,
    ) -> Result<()> {
        if self.interrupted || self.complete()? {
            return Err(Error::InvalidInput);
        }
        self.interrupted = true;
        self.advance_inner(tx, key, charge)?;
        charge(0)?;
        self.interrupted = false;
        Ok(())
    }
    fn advance_inner(
        &mut self,
        tx: &rusqlite::Transaction<'_>,
        key: &[u8; 32],
        charge: &mut impl FnMut(usize) -> Result<()>,
    ) -> Result<()> {
        for member in &mut self.members {
            if !member.cut.complete(&member.cursor)? {
                return member.advance_original(tx, key, charge);
            }
        }
        let mut table = self.members[0].table;
        let mut after = self.members[0].after;
        while table < TABLES.len() {
            let Some(maximum) = self.members[0].maxima[table] else {
                table += 1;
                after = None;
                continue;
            };
            charge(512)?;
            let sql = if after.is_some() {
                format!(
                    "SELECT rowid FROM {} WHERE rowid>?1 AND rowid<=?2 ORDER BY rowid LIMIT 1",
                    TABLES[table]
                )
            } else {
                format!(
                    "SELECT rowid FROM {} WHERE rowid<=?2 ORDER BY rowid LIMIT 1",
                    TABLES[table]
                )
            };
            let row: Option<i64> = tx
                .query_row(&sql, params![after, maximum], |r| r.get(0))
                .optional()?;
            let Some(row) = row else {
                table += 1;
                after = None;
                continue;
            };
            let original = physical(tx, key, &self.members[0].cut, table, row, charge)?;
            // Retained fanout has its own conservative allocation/work charge.
            // No duplicate physical proof is saved or carried to another call.
            charge(
                self.members
                    .len()
                    .checked_mul(128)
                    .ok_or(Error::InvalidInput)?,
            )?;
            let mut next = Vec::with_capacity(self.members.len());
            for member in &self.members {
                let bytes = member
                    .chain
                    .len()
                    .checked_add(original.0.len())
                    .and_then(|n| n.checked_add(original.1.len()))
                    .and_then(|n| n.checked_mul(6))
                    .and_then(|n| n.checked_add(256))
                    .ok_or(Error::InvalidInput)?;
                charge(bytes)?;
                let chain = digest(
                    "CodeSwitchOS/native-namespace-survivor/v1",
                    &(&member.chain, table, row, &original),
                )?;
                let rows = member.rows.checked_add(1).ok_or(Error::InvalidInput)?;
                #[cfg(test)]
                COHORT_FANOUT.set(COHORT_FANOUT.get() + 1);
                charge(0)?;
                next.push((chain, rows));
            }
            charge(0)?;
            for (member, (chain, rows)) in self.members.iter_mut().zip(next) {
                member.chain = chain;
                member.rows = rows;
                member.table = table;
                member.after = Some(row);
            }
            return Ok(());
        }
        charge(0)?;
        for member in &mut self.members {
            member.table = table;
            member.after = None;
        }
        Ok(())
    }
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
    #[cfg(test)]
    {
        PHYSICAL_READS.set(PHYSICAL_READS.get() + 1);
        let mut counts = PHYSICAL_TABLES.get();
        if let Some(count) = counts.get_mut(table) {
            *count += 1;
        }
        PHYSICAL_TABLES.set(counts);
    }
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

/// One exact committed native successor. This is called only from a Store-owned
/// complete transaction whose pre/post stamp is retained, never from a caller's
/// "append-only" assertion. The full original recipe and private footprint are
/// reauthenticated before a completed current proof can move its cut.
pub(crate) struct AppliedWrite {
    pub(crate) key: String,
    pub(crate) before: u64,
    pub(crate) binding: Binding,
}
pub(crate) struct Append {
    pub(crate) cut: RangeCut,
    pub(crate) writes: Vec<AppliedWrite>,
}
/// Ordered originals from one completed Store transaction, bounded independently
/// of history size. Each protected chain link and private footprint is checked;
/// omitted, extra, repeated or reordered originals cannot advance a proof.
pub(crate) fn append_batch(
    c: &Connection,
    key: &[u8; 32],
    previous: &RangeCut,
    commands: &[&str],
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Append> {
    if commands.is_empty() || commands.len() > 64 {
        return Err(Error::InvalidInput);
    }
    let current = super::capture(c, key, charge)?;
    if current.anchor_kind != previous.anchor_kind
        || current.anchor_digest != previous.anchor_digest
        || current.baseline != previous.baseline
        || current.baseline_through != previous.baseline_through
        || previous
            .terminal
            .sequence
            .checked_add(commands.len() as u64)
            != Some(current.terminal.sequence)
        || current.terminal.command.as_ref() != Some(&receipt_command(commands[commands.len() - 1]))
    {
        return Err(Error::IntegrityFailed);
    }
    let mut cursor = previous.terminal.clone();
    let mut writes = Vec::new();
    for command in commands {
        let (next, facts) = read_page(c, key, &current, &cursor, 1, charge)?;
        if facts.len() != 1 || next.command.as_ref() != Some(&receipt_command(command)) {
            return Err(Error::IntegrityFailed);
        }
        let (receipt, _) = receipt_charged(c, key, &receipt_command(command), charge)?;
        archive_exclusion::charge_private(
            c,
            &receipt.footprint.key,
            &receipt.footprint.command,
            true,
            charge,
        )?;
        let content = footprint::read(c, &receipt)?.ok_or(Error::IntegrityFailed)?;
        writes.extend(content.writes.into_iter().map(|write| AppliedWrite {
            key: write.key,
            before: write.before_revision,
            binding: Binding {
                primary: receipt.original.primary_key.clone(),
                original: receipt.original.command_id.clone(),
                sequence: receipt.sequence,
                revision: write.after_revision,
                digest: write.value_digest,
            },
        }));
        cursor = next;
    }
    if cursor != current.terminal {
        return Err(Error::IntegrityFailed);
    }
    Ok(Append {
        cut: current,
        writes,
    })
}

pub(crate) fn authenticate_selected(
    c: &Connection,
    key: &[u8; 32],
    selected: &str,
    projection: &Projection,
    original: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Binding> {
    let (receipt, digest) = receipt_charged(c, key, &receipt_command(original), charge)?;
    if receipt.original.command_id != original {
        return Err(Error::IntegrityFailed);
    }
    authenticate_original(c, &receipt, digest, charge)?;
    let primary = &receipt.original.primary_key;
    if primary == selected {
        original_companion::authenticate_primary(c, key, primary, original, projection, charge)?;
    } else {
        original_companion::authenticate(c, key, primary, original, selected, projection, charge)?;
    }
    Ok(Binding {
        primary: primary.clone(),
        original: original.into(),
        sequence: receipt.sequence,
        revision: projection.revision,
        digest: footprint::value_digest(&projection.value)?,
    })
}
