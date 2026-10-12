//! Physical coordinates bound work on this retained connection only. They do
//! not authenticate absence, ownership, a cold cursor or the later own suffix.
use super::*;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Surface {
    Projection,
    Inventory,
    Reference,
}
impl Surface {
    fn table(self) -> &'static str {
        match self {
            Self::Projection => "projections",
            Self::Inventory => "data_inventory_records",
            Self::Reference => "data_inventory_references",
        }
    }
    fn next(self) -> Option<Self> {
        match self {
            Self::Projection => Some(Self::Inventory),
            Self::Inventory => Some(Self::Reference),
            Self::Reference => None,
        }
    }
    fn index(self) -> usize {
        match self {
            Self::Projection => 0,
            Self::Inventory => 1,
            Self::Reference => 2,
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
    own_key: String,
    own_rows: Vec<OwnRow>,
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
    ProtectedAnchor,
    ProtectedBaseline,
    MissingRecord,
    MissingInventory,
    OwnControlPending,
    MissingOriginal,
    MissingReceipt,
    PrivateControlPending,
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
    pub(crate) fn is_reference(&self) -> bool {
        self.surface == Surface::Reference
    }
    fn blocked(&self) -> bool {
        !matches!(
            self.relation,
            Relation::Protected
                | Relation::ProtectedAnchor
                | Relation::ProtectedBaseline
                | Relation::OwnControlPending
                | Relation::PrivateControlPending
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
            || before.deferred.checked_add(u64::from(matches!(
                self.relation,
                Relation::OwnControlPending | Relation::PrivateControlPending
            ))) != Some(after.deferred)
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
            surface: Some(Surface::Projection),
            after: None,
            count: 0,
            blockers: 0,
            deferred: 0,
        }
    }
    pub(crate) fn validate_cursor(&self, cursor: &Cursor) -> Result<()> {
        self.chain.validate()?;
        validate_id(&self.own_key)?;
        if self.own_rows.len() > 4 {
            return Err(Error::IntegrityFailed);
        }
        let mut seen = std::collections::BTreeSet::new();
        for row in &self.own_rows {
            if !own(&row.row, &self.own_key)
                || !hash(&row.row.digest)
                || !seen.insert((row.surface.index(), row.rowid))
                || self.boundaries[row.surface.index()]
                    .as_ref()
                    .is_none_or(|b| row.rowid > b.rowid)
            {
                return Err(Error::IntegrityFailed);
            }
        }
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
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Row {
    locator: String,
    kind: String,
    digest: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OwnRow {
    surface: Surface,
    rowid: i64,
    row: Row,
}

fn row(
    c: &Connection,
    surface: Surface,
    id: i64,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Option<Row>> {
    let (columns, limits): (&[&str], &[usize]) = match surface {
        Surface::Projection => (
            &["projection_key", "revision", "value_json"],
            &[256, 32, MAX_COMMIT_BYTES],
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
        Surface::Reference => (
            &[
                "record_kind",
                "record_id",
                "resource_kind",
                "resource_id",
                "reference_json",
            ],
            &[16, 256, 32, 256, 4096],
        ),
    };
    charge(512)?;
    let lengths = columns
        .iter()
        .map(|v| format!("length(CAST({v} AS BLOB))"))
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
    for (n, max) in sizes.iter().zip(limits) {
        if n > max {
            return Err(Error::InvalidInput);
        }
        charge(n + 8)?;
    }
    let values: Vec<String> = c.query_row(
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
                .map(|(i, max)| bounded(r, i, *max))
                .collect()
        },
    )?;
    let mut digest = Sha256::new();
    digest.update(b"CodeSwitchOS/census-projection-resources/v1\0");
    digest.update([surface.index() as u8]);
    digest.update(id.to_le_bytes());
    for value in &values {
        digest.update((value.len() as u64).to_le_bytes());
        digest.update(value.as_bytes());
    }
    charge(sizes[0] + sizes[1])?;
    let (locator, kind) = match surface {
        Surface::Projection => (values[0].clone(), "projection".into()),
        _ => (values[1].clone(), values[0].clone()),
    };
    Ok(Some(Row {
        locator,
        kind,
        digest: hex::encode(digest.finalize()),
    }))
}
fn verify_own(
    c: &Connection,
    key: &[u8; 32],
    own_key: &str,
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    validate_id(own_key)?;
    validate_id(command)?;
    let q = receipt_command(command);
    let (receipt, digest) = receipt_charged(c, key, &q, charge)?;
    if receipt.original.primary_key != own_key || receipt.original.command_id != command {
        return Err(Error::IntegrityFailed);
    }
    authenticate_original(c, &receipt, digest, charge)?;
    let current = super::capture(c, key, charge)?;
    if current.terminal.command.as_ref() != Some(&q) {
        return Err(Error::IntegrityFailed);
    }
    // The current run's recipe and visible head are authenticated by the actual
    // driver before this call. These two exact mutable locators alone may move.
    inventory::census_relations::authenticate(
        c,
        InventoryRecordKind::Projection,
        own_key,
        command,
        charge,
    )?;
    charge(512)?;
    if c.query_row("SELECT count(*) FROM data_inventory_references WHERE record_kind='projection' AND record_id IN (?1,?2)",params![own_key,HEAD],|r|r.get::<_,u64>(0))?!=0 {return Err(Error::IntegrityFailed)}
    charge(0)
}
fn own(row: &Row, key: &str) -> bool {
    row.kind == "projection" && (row.locator == key || row.locator == HEAD)
}
fn relation(
    c: &Connection,
    key: &[u8; 32],
    cut: &Cut,
    selected: &Row,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<(Relation, Option<RangeFact>)> {
    if own(selected, &cut.own_key) {
        return Ok((Relation::OwnControlPending, None));
    }
    let kind = inventory::census_relations::kind(&selected.kind)?;
    if !inventory::census_relations::exists(c, kind, &selected.locator, charge)? {
        return Ok((Relation::MissingRecord, None));
    }
    charge(512)?;
    let origin:Option<String>=c.query_row("SELECT origin_command_id FROM data_inventory_records WHERE record_kind=?1 AND record_id=?2",params![selected.kind,selected.locator],|r|bounded(r,0,256)).optional()?;
    let Some(origin) = origin else {
        // Private projection membership and attribution have their own required
        // union stage. A reserved prefix is never an exemption or success.
        return Ok((
            if kind == InventoryRecordKind::Projection && private_key(&selected.locator) {
                Relation::PrivateControlPending
            } else {
                Relation::MissingInventory
            },
            None,
        ));
    };
    charge(512)?;
    if !c.query_row(
        "SELECT EXISTS(SELECT 1 FROM commands WHERE command_id=?1)",
        [&origin],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok((Relation::MissingOriginal, None));
    }
    if private_command(&origin) {
        charge(512)?;
        let primary: String = c.query_row(
            "SELECT projection_key FROM commands WHERE command_id=?1",
            [&origin],
            |r| bounded(r, 0, 256),
        )?;
        let control = controls::authenticate(c, key, &cut.chain, &primary, &origin, charge)?;
        if matches!(
            &control,
            controls::Control::Anchor
                | controls::Control::BaselinePage
                | controls::Control::Protected(_)
        ) {
            inventory::census_relations::authenticate(c, kind, &selected.locator, &origin, charge)?;
        }
        return Ok(match control {
            controls::Control::Anchor => (Relation::ProtectedAnchor, None),
            controls::Control::BaselinePage => (Relation::ProtectedBaseline, None),
            controls::Control::Protected(proof) => (Relation::Protected, Some(*proof)),
            controls::Control::Unresolved => (Relation::PrivateControlPending, None),
            controls::Control::MissingOriginal => (Relation::MissingOriginal, None),
            controls::Control::MissingReceipt => (Relation::MissingReceipt, None),
        });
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
    if receipt.anchor_digest != cut.chain.anchor_digest
        || receipt.sequence > cut.chain.terminal.sequence
        || receipt.original.command_id != origin
    {
        return Err(Error::IntegrityFailed);
    }
    let original = authenticate_original(c, &receipt, digest, charge)?;
    inventory::census_relations::authenticate(c, kind, &selected.locator, &origin, charge)?;
    Ok((Relation::Protected, Some(original)))
}
pub(crate) fn capture(
    c: &Connection,
    key: &[u8; 32],
    own_key: &str,
    current_command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Cut> {
    verify_own(c, key, own_key, current_command, charge)?;
    let chain = super::capture(c, key, charge)?;
    let mut boundaries = [None, None, None];
    for surface in [Surface::Projection, Surface::Inventory, Surface::Reference] {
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
    let mut own_rows = vec![];
    for surface in [Surface::Projection, Surface::Inventory] {
        for name in [own_key, HEAD] {
            charge(512)?;
            let sql=match surface { Surface::Projection=>"SELECT rowid FROM projections WHERE projection_key=?1",_=>"SELECT rowid FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1" };
            if let Some(id) = c
                .query_row(sql, [name], |r| r.get::<_, i64>(0))
                .optional()?
            {
                let value = row(c, surface, id, charge)?.ok_or(Error::IntegrityFailed)?;
                if !own(&value, own_key) {
                    return Err(Error::IntegrityFailed);
                }
                own_rows.push(OwnRow {
                    surface,
                    rowid: id,
                    row: value,
                });
            }
        }
    }
    let cut = Cut {
        chain,
        boundaries,
        own_key: own_key.into(),
        own_rows,
    };
    cut.validate_cursor(&cut.initial())?;
    charge(0)?;
    Ok(cut)
}
pub(crate) fn read_one(
    c: &Connection,
    key: &[u8; 32],
    cut: &Cut,
    cursor: &Cursor,
    current_command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<(Cursor, Option<Fact>)> {
    cut.validate_cursor(cursor)?;
    if cursor.complete() {
        return Err(Error::InvalidInput);
    }
    verify_own(c, key, &cut.own_key, current_command, charge)?;
    surfaces::verify_chain(c, key, &cut.chain, charge)?;
    for surface in [Surface::Projection, Surface::Inventory, Surface::Reference] {
        if let Some(boundary) = &cut.boundaries[surface.index()] {
            let current = row(c, surface, boundary.rowid, charge)?;
            if current.as_ref().is_none_or(|r| r.digest != boundary.digest) {
                let saved = cut
                    .own_rows
                    .iter()
                    .find(|v| v.surface == surface && v.rowid == boundary.rowid)
                    .ok_or(Error::IntegrityFailed)?;
                if saved.row.digest != boundary.digest
                    || current
                        .as_ref()
                        .is_some_and(|r| r.locator != saved.row.locator || r.kind != saved.row.kind)
                {
                    return Err(Error::IntegrityFailed);
                }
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
        let shadow = cut
            .own_rows
            .iter()
            .filter(|v| {
                v.surface == surface
                    && next.after.is_none_or(|n| v.rowid > n)
                    && v.rowid <= boundary.rowid
            })
            .min_by_key(|v| v.rowid);
        let id = match (id, shadow) {
            (Some(id), Some(v)) => Some(id.min(v.rowid)),
            (None, Some(v)) => Some(v.rowid),
            (id, None) => id,
        };
        let Some(id) = id else {
            next.surface = surface.next();
            next.after = None;
            continue;
        };
        let current = row(c, surface, id, charge)?;
        let selected = if let Some(saved) = cut
            .own_rows
            .iter()
            .find(|v| v.surface == surface && v.rowid == id)
        {
            if current
                .as_ref()
                .is_some_and(|r| r.locator != saved.row.locator || r.kind != saved.row.kind)
            {
                return Err(Error::IntegrityFailed);
            }
            saved.row.clone()
        } else {
            current.ok_or(Error::IntegrityFailed)?
        };
        let (relation, original) = relation(c, key, cut, &selected, charge)?;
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
        if matches!(
            relation,
            Relation::OwnControlPending | Relation::PrivateControlPending
        ) {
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

/// Reauthenticate the exact selected reference before returning any physical
/// resource locator. Unproven relations never supply paths or blob identities.
pub(crate) fn authenticated_resource(
    c: &Connection,
    key: &[u8; 32],
    cut: &Cut,
    current_command: &str,
    fact: &Fact,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Option<crate::InventoryResource>> {
    fact.validate()?;
    if !fact.is_reference() {
        return Ok(None);
    }
    verify_own(c, key, &cut.own_key, current_command, charge)?;
    surfaces::verify_chain(c, key, &cut.chain, charge)?;
    if cut.boundaries[Surface::Reference.index()]
        .as_ref()
        .is_none_or(|boundary| fact.rowid > boundary.rowid)
    {
        return Err(Error::IntegrityFailed);
    }
    let selected = row(c, Surface::Reference, fact.rowid, charge)?.ok_or(Error::IntegrityFailed)?;
    if selected.digest != fact.row_digest
        || hex::encode(Sha256::digest(selected.locator.as_bytes())) != fact.locator_digest
    {
        return Err(Error::IntegrityFailed);
    }
    let (relation, original) = relation(c, key, cut, &selected, charge)?;
    if relation != fact.relation || original != fact.original {
        return Err(Error::IntegrityFailed);
    }
    if !matches!(
        relation,
        Relation::Protected | Relation::ProtectedAnchor | Relation::ProtectedBaseline
    ) {
        return Ok(None);
    }
    charge(4096)?;
    let value: String = c.query_row(
        "SELECT reference_json FROM data_inventory_references WHERE rowid=?1",
        [fact.rowid],
        |r| bounded(r, 0, 4096),
    )?;
    // relation() has authenticated both the full attribution and every exact
    // resource entry against protected native original bytes in this snapshot.
    Ok(Some(serde_json::from_str(&value)?))
}
