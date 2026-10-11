//! Paged, bidirectional logical FTS/event equality. This verifies saved source
//! bytes, not posting-index recall, ranking, blobs, or a cold cursor.
use super::*;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Surface {
    Event,
    Search,
}
impl Surface {
    fn table(self) -> &'static str {
        match self {
            Self::Event => "events",
            Self::Search => "event_search",
        }
    }
    fn next(self) -> Option<Self> {
        match self {
            Self::Event => Some(Self::Search),
            Self::Search => None,
        }
    }
    fn index(self) -> usize {
        match self {
            Self::Event => 0,
            Self::Search => 1,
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
    boundaries: [Option<Boundary>; 2],
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Cursor {
    surface: Option<Surface>,
    after: Option<i64>,
    count: u64,
    blockers: u64,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Relation {
    Protected,
    MissingEvent,
    MissingInventory,
    MissingOutbox,
    MissingSearch,
    InvalidEventIdentity,
    MissingOriginal,
    MissingReceipt,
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
        !matches!(self.relation, Relation::Protected)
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
}
impl Cut {
    pub(crate) fn initial(&self) -> Cursor {
        Cursor {
            surface: Some(Surface::Event),
            after: None,
            count: 0,
            blockers: 0,
        }
    }
    pub(crate) fn validate_cursor(&self, cursor: &Cursor) -> Result<()> {
        self.chain.validate()?;
        if self
            .boundaries
            .iter()
            .flatten()
            .any(|b| b.rowid == i64::MAX || !hash(&b.digest))
            || cursor.blockers > cursor.count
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
    sequence: i64,
    fields: [String; 3],
    digest: String,
}
fn row(
    c: &Connection,
    surface: Surface,
    id: i64,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Option<Row>> {
    let columns = match surface {
        Surface::Event => ["project_id", "kind", "payload_json"],
        Surface::Search => ["project_id", "kind", "body"],
    };
    charge(512)?;
    let lengths = columns
        .iter()
        .map(|v| format!("length(CAST({v} AS BLOB))"))
        .collect::<Vec<_>>()
        .join(",");
    let sizes: Option<[usize; 3]> = c
        .query_row(
            &format!("SELECT {lengths} FROM {} WHERE rowid=?1", surface.table()),
            [id],
            |r| Ok([r.get(0)?, r.get(1)?, r.get(2)?]),
        )
        .optional()?;
    let Some(sizes) = sizes else { return Ok(None) };
    for (n, max) in sizes.into_iter().zip([256, 256, MAX_COMMIT_BYTES]) {
        if n > max {
            return Err(Error::InvalidInput);
        }
        charge(n)?;
    }
    let fields: [String; 3] = c.query_row(
        &format!(
            "SELECT {} FROM {} WHERE rowid=?1",
            columns.join(","),
            surface.table()
        ),
        [id],
        |r| {
            Ok([
                bounded(r, 0, 256)?,
                bounded(r, 1, 256)?,
                bounded(r, 2, MAX_COMMIT_BYTES)?,
            ])
        },
    )?;
    let mut digest = Sha256::new();
    digest.update(b"CodeSwitchOS/census-logical-search/v1\0");
    digest.update([surface.index() as u8]);
    digest.update(id.to_le_bytes());
    for field in &fields {
        digest.update((field.len() as u64).to_le_bytes());
        digest.update(field.as_bytes());
    }
    Ok(Some(Row {
        sequence: id,
        fields,
        digest: hex::encode(digest.finalize()),
    }))
}
fn relation(
    c: &Connection,
    key: &[u8; 32],
    cut: &Cut,
    selected: &Row,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<(Relation, Option<RangeFact>)> {
    let sequence = selected.sequence;
    if sequence <= 0 || sequence == i64::MAX {
        return Ok((Relation::InvalidEventIdentity, None));
    }
    let Some(event) = row(c, Surface::Event, sequence, charge)? else {
        return Ok((Relation::MissingEvent, None));
    };
    let Some(search) = row(c, Surface::Search, sequence, charge)? else {
        return Ok((Relation::MissingSearch, None));
    };
    if event.fields != search.fields || selected.fields != event.fields {
        return Err(Error::IntegrityFailed);
    }
    let (relation, original) =
        event_relations::authenticate_sequence(c, key, &cut.chain, sequence, charge)?;
    use event_relations::Relation as EventRelation;
    let relation = match relation {
        EventRelation::Protected => Relation::Protected,
        EventRelation::MissingEvent => Relation::MissingEvent,
        EventRelation::MissingInventory => Relation::MissingInventory,
        EventRelation::MissingOutbox => Relation::MissingOutbox,
        EventRelation::InvalidEventIdentity => Relation::InvalidEventIdentity,
        EventRelation::MissingOriginal => Relation::MissingOriginal,
        EventRelation::MissingReceipt => Relation::MissingReceipt,
        EventRelation::DeferredInventory => return Err(Error::IntegrityFailed),
    };
    Ok((relation, original))
}
pub(crate) fn capture(
    c: &Connection,
    key: &[u8; 32],
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Cut> {
    let chain = super::capture(c, key, charge)?;
    let mut boundaries = [None, None];
    for surface in [Surface::Event, Surface::Search] {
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
    for surface in [Surface::Event, Surface::Search] {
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
        let (relation, original) = relation(c, key, cut, &selected, charge)?;
        let fact = Fact {
            surface,
            rowid: id,
            locator_digest: hex::encode(Sha256::digest(selected.sequence.to_le_bytes())),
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
        cut.validate_cursor(&next)?;
        charge(0)?;
        return Ok((next, Some(fact)));
    }
    cut.validate_cursor(&next)?;
    charge(0)?;
    Ok((next, None))
}
