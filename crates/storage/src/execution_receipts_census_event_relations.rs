//! Physical coordinates bound work on this retained connection only. They do
//! not authenticate absence, ownership, a cold cursor or the later own suffix.
use super::*;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Surface {
    Event,
    Inventory,
    Outbox,
}
impl Surface {
    fn table(self) -> &'static str {
        match self {
            Self::Event => "events",
            Self::Inventory => "data_inventory_records",
            Self::Outbox => "outbox",
        }
    }
    fn next(self) -> Option<Self> {
        match self {
            Self::Event => Some(Self::Inventory),
            Self::Inventory => Some(Self::Outbox),
            Self::Outbox => None,
        }
    }
    fn index(self) -> usize {
        match self {
            Self::Event => 0,
            Self::Inventory => 1,
            Self::Outbox => 2,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Boundary {
    rowid: i64,
    digest: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Cut {
    chain: RangeCut,
    boundaries: [Option<Boundary>; 3],
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Cursor {
    surface: Option<Surface>,
    after: Option<i64>,
    count: u64,
    blockers: u64,
    deferred: u64,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Relation {
    Protected,
    MissingEvent,
    MissingInventory,
    MissingOutbox,
    InvalidEventIdentity,
    MissingOriginal,
    MissingReceipt,
    DeferredInventory,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Fact {
    surface: Surface,
    rowid: i64,
    locator_digest: String,
    row_digest: String,
    relation: Relation,
    original: Option<RangeFact>,
}
impl Fact {
    fn blocked(&self) -> bool {
        !matches!(
            self.relation,
            Relation::Protected | Relation::DeferredInventory
        )
    }
    pub(crate) fn validate_transition(
        &self,
        cut: &Cut,
        before: &Cursor,
        after: &Cursor,
    ) -> Result<()> {
        self.validate()?;
        cut.validate_cursor(before)?;
        cut.validate_cursor(after)?;
        let prior = before.surface.ok_or(Error::IntegrityFailed)?;
        if prior.index() > self.surface.index()
            || (prior == self.surface && before.after.is_some_and(|row| row >= self.rowid))
            || after.surface != Some(self.surface)
            || after.after != Some(self.rowid)
            || before.count.checked_add(1) != Some(after.count)
            || before.blockers.checked_add(u64::from(self.blocked())) != Some(after.blockers)
            || before
                .deferred
                .checked_add(u64::from(self.relation == Relation::DeferredInventory))
                != Some(after.deferred)
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
    pub(crate) fn validate(&self) -> Result<()> {
        if self.rowid == i64::MAX
            || !hash(&self.locator_digest)
            || !hash(&self.row_digest)
            || self.original.is_some() != matches!(self.relation, Relation::Protected)
        {
            return Err(Error::IntegrityFailed);
        }
        if let Some(original) = &self.original {
            original.validate(original.sequence)?;
        }
        Ok(())
    }
}
impl Cursor {
    pub(crate) fn complete(&self) -> bool {
        self.surface.is_none()
    }
    pub(crate) fn count(&self) -> u64 {
        self.count
    }
    pub(crate) fn blockers(&self) -> u64 {
        self.blockers
    }
    pub(crate) fn deferred(&self) -> u64 {
        self.deferred
    }
}
impl Cut {
    pub(crate) fn initial(&self) -> Cursor {
        Cursor {
            surface: Some(Surface::Event),
            after: None,
            count: 0,
            blockers: 0,
            deferred: 0,
        }
    }
    pub(crate) fn validate_cursor(&self, cursor: &Cursor) -> Result<()> {
        self.chain.validate()?;
        if self
            .boundaries
            .iter()
            .flatten()
            .any(|b| b.rowid == i64::MAX || !hash(&b.digest))
            || cursor
                .blockers
                .checked_add(cursor.deferred)
                .is_none_or(|n| n > cursor.count)
            || (cursor.surface.is_none() && cursor.after.is_some())
            || (cursor.count == 0 && cursor.after.is_some())
        {
            return Err(Error::IntegrityFailed);
        }
        if let (Some(surface), Some(after)) = (cursor.surface, cursor.after) {
            if self.boundaries[surface.index()]
                .as_ref()
                .is_none_or(|b| after > b.rowid)
            {
                return Err(Error::IntegrityFailed);
            }
        }
        Ok(())
    }
}
struct Row {
    locator: String,
    kind: Option<String>,
    sequence: Option<i64>,
    digest: String,
}
fn row(
    c: &Connection,
    surface: Surface,
    id: i64,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Option<Row>> {
    // A length-only query precedes each actual SQLite text read/copy. Closed
    // identifiers only; nullable acknowledgment is audit, not remote settlement.
    let (columns, limits): (&[&str], &[usize]) = match surface {
        Surface::Event => (
            &[
                "sequence",
                "event_id",
                "project_id",
                "kind",
                "payload_json",
                "recorded_at",
                "schema_version",
            ],
            &[32, 256, 256, 256, MAX_COMMIT_BYTES, 128, 32],
        ),
        Surface::Inventory => (
            &[
                "record_kind",
                "record_id",
                "origin_command_id",
                "content_hash",
                "ownership_json",
            ],
            &[16, 256, 256, 64, 4096],
        ),
        Surface::Outbox => (
            &["delivery_id", "event_sequence", "acknowledged_at"],
            &[256, 32, 128],
        ),
    };
    charge(512)?;
    let lengths = columns
        .iter()
        .map(|v| format!("coalesce(length(CAST({v} AS BLOB)),0)"))
        .collect::<Vec<_>>()
        .join(",");
    let sizes: Option<Vec<usize>> = c
        .query_row(
            &format!("SELECT {lengths} FROM {} WHERE rowid=?1", surface.table()),
            [id],
            |r| (0..columns.len()).map(|i| r.get(i)).collect(),
        )
        .optional()?;
    let Some(sizes) = sizes else { return Ok(None) };
    for (size, limit) in sizes.iter().zip(limits) {
        if size > limit {
            return Err(Error::InvalidInput);
        }
        charge(size.checked_add(8).ok_or(Error::InvalidInput)?)?;
    }
    let values: Vec<Option<String>> = c.query_row(
        &format!(
            "SELECT {} FROM {} WHERE rowid=?1",
            columns
                .iter()
                .map(|v| format!("CAST({v} AS TEXT)"))
                .collect::<Vec<_>>()
                .join(","),
            surface.table()
        ),
        [id],
        |r| {
            limits
                .iter()
                .enumerate()
                .map(|(i, limit)| {
                    if matches!(r.get_ref(i)?, rusqlite::types::ValueRef::Null) {
                        Ok(None)
                    } else {
                        bounded(r, i, *limit).map(Some)
                    }
                })
                .collect()
        },
    )?;
    if values
        .iter()
        .enumerate()
        .any(|(i, v)| v.is_none() && !(surface == Surface::Outbox && i == 2))
    {
        return Err(Error::IntegrityFailed);
    }
    let mut digest = Sha256::new();
    digest.update(b"CodeSwitchOS/census-event-relations/v1\0");
    digest.update([surface.index() as u8]);
    digest.update(id.to_le_bytes());
    for value in &values {
        match value {
            Some(v) => {
                digest.update([1]);
                digest.update((v.len() as u64).to_le_bytes());
                digest.update(v.as_bytes());
            }
            None => digest.update([0]),
        }
    }
    let at = |i: usize| values[i].as_ref().ok_or(Error::IntegrityFailed);
    let (locator, kind, sequence) = match surface {
        Surface::Event => {
            charge(sizes[0])?;
            (
                at(0)?.clone(),
                None,
                Some(at(0)?.parse().map_err(|_| Error::IntegrityFailed)?),
            )
        }
        Surface::Inventory => {
            charge(sizes[0] + sizes[1])?;
            (at(1)?.clone(), Some(at(0)?.clone()), None)
        }
        Surface::Outbox => {
            charge(sizes[1])?;
            (
                at(1)?.clone(),
                None,
                Some(at(1)?.parse().map_err(|_| Error::IntegrityFailed)?),
            )
        }
    };
    Ok(Some(Row {
        locator,
        kind,
        sequence,
        digest: hex::encode(digest.finalize()),
    }))
}
pub(crate) fn capture(
    c: &Connection,
    key: &[u8; 32],
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Cut> {
    let chain = super::capture(c, key, charge)?;
    let mut boundaries = [None, None, None];
    for surface in [Surface::Event, Surface::Inventory, Surface::Outbox] {
        charge(512)?;
        let maximum: Option<i64> = c.query_row(
            &format!("SELECT MAX(rowid) FROM {}", surface.table()),
            [],
            |r| r.get(0),
        )?;
        if let Some(id) = maximum {
            if id == i64::MAX {
                return Err(Error::InvalidInput);
            }
            let value = row(c, surface, id, charge)?.ok_or(Error::IntegrityFailed)?;
            boundaries[surface.index()] = Some(Boundary {
                rowid: id,
                digest: value.digest,
            });
        }
    }
    let cut = Cut { chain, boundaries };
    cut.validate_cursor(&cut.initial())?;
    charge(0)?;
    Ok(cut)
}
// Conservatively precharge every read made by the unchanged inventory event
// validator, before invoking it on this same native transaction. No proof cache
// escapes a call, and the native census budget counts repeated use again.
fn public_event(
    c: &Connection,
    sequence: i64,
    origin: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    charge(512)?;
    let lengths:(usize,usize,usize,usize,usize)=c.query_row("SELECT length(CAST(event_id AS BLOB)),length(CAST(project_id AS BLOB)),length(CAST(kind AS BLOB)),length(CAST(payload_json AS BLOB)),length(CAST(recorded_at AS BLOB)) FROM events WHERE sequence=?1",[sequence],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?;
    for (n, max) in [lengths.0, lengths.1, lengths.2, lengths.3, lengths.4]
        .into_iter()
        .zip([256, 256, 256, MAX_COMMIT_BYTES, 128])
    {
        if n > max {
            return Err(Error::InvalidInput);
        }
        charge(n)?;
    }
    charge(16)?;
    charge(512)?;
    let sizes:(usize,usize,usize)=c.query_row("SELECT length(CAST(content_hash AS BLOB)),length(CAST(ownership_json AS BLOB)),length(CAST(origin_command_id AS BLOB)) FROM data_inventory_records WHERE record_kind='event' AND record_id=?1",[sequence.to_string()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    if sizes.0 > 64 || sizes.1 > 4096 || sizes.2 > 256 {
        return Err(Error::InvalidInput);
    }
    charge(sizes.0 + sizes.1 + sizes.2)?;
    charge(512)?;
    let lengths:(usize,usize,usize,usize,usize,usize)=c.query_row("SELECT length(CAST(i.base_request_hash AS BLOB)),length(CAST(i.inventory_json AS BLOB)),length(CAST(c.request_hash AS BLOB)),length(CAST(c.projection_key AS BLOB)),length(CAST(c.result_json AS BLOB)),length(CAST(i.projection_bindings_json AS BLOB)) FROM data_inventory_commits i JOIN commands c ON c.command_id=i.command_id WHERE i.command_id=?1",[origin],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).optional()?.ok_or(Error::IntegrityFailed)?;
    for (n, max) in [
        lengths.0, lengths.1, lengths.2, lengths.3, lengths.4, lengths.5,
    ]
    .into_iter()
    .zip([64, 1024 * 1024, 64, 256, 1024, 128 * 1024])
    {
        if n > max {
            return Err(Error::InvalidInput);
        }
        charge(n)?;
    }
    inventory::event_ownership_in(c, sequence as u64)?.ok_or(Error::IntegrityFailed)?;
    charge(0)
}
fn relation(
    c: &Connection,
    key: &[u8; 32],
    cut: &RangeCut,
    selected: &Row,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<(Relation, Option<RangeFact>)> {
    if let Some(kind) = &selected.kind {
        if kind != "event" {
            if !matches!(kind.as_str(), "command" | "projection") {
                return Err(Error::IntegrityFailed);
            }
            return Ok((Relation::DeferredInventory, None));
        }
    }
    let sequence = if let Some(sequence) = selected.sequence {
        sequence
    } else {
        match selected.locator.parse::<i64>() {
            Ok(n) if n.to_string() == selected.locator => n,
            _ => return Ok((Relation::InvalidEventIdentity, None)),
        }
    };
    if sequence <= 0 || sequence == i64::MAX {
        return Ok((Relation::InvalidEventIdentity, None));
    }
    if row(c, Surface::Event, sequence, charge)?.is_none() {
        return Ok((Relation::MissingEvent, None));
    }
    charge(512)?;
    let (id_bytes, schema): (usize, i64) = c.query_row(
        "SELECT length(CAST(event_id AS BLOB)),schema_version FROM events WHERE sequence=?1",
        [sequence],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if id_bytes > 256 {
        return Err(Error::InvalidInput);
    }
    if schema != 1 {
        return Err(Error::IntegrityFailed);
    }
    charge(id_bytes)?;
    let event_id: String = c.query_row(
        "SELECT event_id FROM events WHERE sequence=?1",
        [sequence],
        |r| bounded(r, 0, 256),
    )?;
    charge(512)?;
    let outbox: Option<(i64, usize)> = c
        .query_row(
            "SELECT rowid,length(CAST(delivery_id AS BLOB)) FROM outbox WHERE event_sequence=?1",
            [sequence],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((outbox_row, delivery_bytes)) = outbox else {
        return Ok((Relation::MissingOutbox, None));
    };
    if delivery_bytes > 256 {
        return Err(Error::InvalidInput);
    }
    charge(delivery_bytes)?;
    let delivery: String = c.query_row(
        "SELECT delivery_id FROM outbox WHERE rowid=?1",
        [outbox_row],
        |r| bounded(r, 0, 256),
    )?;
    if delivery != event_id {
        return Err(Error::IntegrityFailed);
    }
    charge(512)?;
    let n:Option<usize>=c.query_row("SELECT length(CAST(origin_command_id AS BLOB)) FROM data_inventory_records WHERE record_kind='event' AND record_id=?1",[sequence.to_string()],|r|r.get(0)).optional()?;
    let Some(n) = n else {
        return Ok((Relation::MissingInventory, None));
    };
    if n > 256 {
        return Err(Error::InvalidInput);
    }
    charge(n)?;
    let origin:String=c.query_row("SELECT origin_command_id FROM data_inventory_records WHERE record_kind='event' AND record_id=?1",[sequence.to_string()],|r|bounded(r,0,256))?;
    charge(512)?;
    if !c.query_row(
        "SELECT EXISTS(SELECT 1 FROM commands WHERE command_id=?1)",
        [&origin],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok((Relation::MissingOriginal, None));
    }
    let q = receipt_command(&origin);
    charge(512)?;
    if !c.query_row(
        "SELECT EXISTS(SELECT 1 FROM commands WHERE command_id=?1)",
        [&q],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok((Relation::MissingReceipt, None));
    }
    let (receipt, digest) = receipt_charged(c, key, &q, charge)?;
    if receipt.anchor_digest != cut.anchor_digest
        || receipt.sequence > cut.terminal.sequence
        || receipt.original.command_id != origin
    {
        return Err(Error::IntegrityFailed);
    }
    let proof = authenticate_original(c, &receipt, digest, charge)?;
    if proof.first_event.is_none_or(|n| (sequence as u64) < n)
        || proof.last_event.is_none_or(|n| (sequence as u64) > n)
    {
        return Err(Error::IntegrityFailed);
    }
    public_event(c, sequence, &origin, charge)?;
    charge(0)?;
    Ok((Relation::Protected, Some(proof)))
}
pub(crate) fn read_one(
    c: &Connection,
    key: &[u8; 32],
    cut: &Cut,
    cursor: &Cursor,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<(Cursor, Option<Fact>)> {
    cut.validate_cursor(cursor)?;
    if cursor.complete() {
        return Err(Error::InvalidInput);
    }
    surfaces::verify_chain(c, key, &cut.chain, charge)?;
    for surface in [Surface::Event, Surface::Inventory, Surface::Outbox] {
        if let Some(boundary) = &cut.boundaries[surface.index()] {
            if row(c, surface, boundary.rowid, charge)?.is_none_or(|r| r.digest != boundary.digest)
            {
                return Err(Error::IntegrityFailed);
            }
        }
    }
    let mut next = cursor.clone();
    while let Some(surface) = next.surface {
        let Some(boundary) = &cut.boundaries[surface.index()] else {
            next.surface = surface.next();
            next.after = None;
            continue;
        };
        charge(512)?;
        let sql = if next.after.is_some() {
            format!(
                "SELECT rowid FROM {} WHERE rowid>?1 AND rowid<=?2 ORDER BY rowid LIMIT 1",
                surface.table()
            )
        } else {
            format!(
                "SELECT rowid FROM {} WHERE rowid<=?2 ORDER BY rowid LIMIT 1",
                surface.table()
            )
        };
        let id: Option<i64> = c
            .query_row(&sql, params![next.after, boundary.rowid], |r| r.get(0))
            .optional()?;
        let Some(id) = id else {
            next.surface = surface.next();
            next.after = None;
            continue;
        };
        let selected = row(c, surface, id, charge)?.ok_or(Error::IntegrityFailed)?;
        let (relation, original) = relation(c, key, &cut.chain, &selected, charge)?;
        let fact = Fact {
            surface,
            rowid: id,
            locator_digest: hex::encode(Sha256::digest(selected.locator.as_bytes())),
            row_digest: selected.digest,
            relation,
            original,
        };
        fact.validate()?;
        next.after = Some(id);
        next.count = next.count.checked_add(1).ok_or(Error::InvalidInput)?;
        if fact.blocked() {
            next.blockers = next.blockers.checked_add(1).ok_or(Error::InvalidInput)?;
        }
        if relation == Relation::DeferredInventory {
            next.deferred = next.deferred.checked_add(1).ok_or(Error::InvalidInput)?;
        }
        cut.validate_cursor(&next)?;
        charge(0)?;
        return Ok((next, Some(fact)));
    }
    cut.validate_cursor(&next)?;
    charge(0)?;
    Ok((next, None))
}

/// Authenticate one canonical event against the frozen original chain. The
/// caller separately proves its physical search row; this does not mint any
/// history or execution authority.
pub(super) fn authenticate_sequence(
    c: &Connection,
    key: &[u8; 32],
    cut: &RangeCut,
    sequence: i64,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<(Relation, Option<RangeFact>)> {
    relation(
        c,
        key,
        cut,
        &Row {
            locator: sequence.to_string(),
            kind: None,
            sequence: Some(sequence),
            digest: String::new(),
        },
        charge,
    )
}
