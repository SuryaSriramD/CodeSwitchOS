//! Physical coordinates bound work on this retained connection only. They do
//! not authenticate absence, ownership, a cold cursor or the later own suffix.
use super::*;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Surface {
    Command,
    Inventory,
    Commit,
}
impl Surface {
    fn table(self) -> &'static str {
        match self {
            Self::Command => "commands",
            Self::Inventory => "data_inventory_records",
            Self::Commit => "data_inventory_commits",
        }
    }
    fn next(self) -> Option<Self> {
        match self {
            Self::Command => Some(Self::Inventory),
            Self::Inventory => Some(Self::Commit),
            Self::Commit => None,
        }
    }
    fn index(self) -> usize {
        match self {
            Self::Command => 0,
            Self::Inventory => 1,
            Self::Commit => 2,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    own: Option<OwnedCut>,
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
    ContinuityOnly,
    Anchor,
    Baseline,
    MissingOriginal,
    MissingReceipt,
    BaselineOrUnknownPrivate,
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
            Relation::Protected
                | Relation::Anchor
                | Relation::Baseline
                | Relation::DeferredInventory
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
            || self.original.is_some()
                != matches!(
                    self.relation,
                    Relation::Protected | Relation::ContinuityOnly
                )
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
            surface: Some(Surface::Command),
            after: None,
            count: 0,
            blockers: 0,
            deferred: 0,
        }
    }
    pub(crate) fn validate_cursor(&self, cursor: &Cursor) -> Result<()> {
        self.chain.validate()?;
        self.validate_own()?;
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
    kind: Option<String>,
    primary: Option<String>,
    digest: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OwnRow {
    rowid: i64,
    row: Row,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OwnedCut {
    format: u32,
    key: String,
    rows: Vec<OwnRow>,
    suffix: suffix::Cut,
}
impl Cut {
    pub(crate) fn suffix(&self) -> Option<&suffix::Cut> {
        self.own.as_ref().map(|v| &v.suffix)
    }
    pub(crate) fn follows(&self, command: &str) -> bool {
        self.chain.terminal.command.as_ref() == Some(&receipt_command(command))
    }
    pub(crate) fn owned_by(&self, name: &str) -> bool {
        self.own
            .as_ref()
            .is_some_and(|own| own.format == 2 && own.key == name)
    }
    fn shadow(&self, surface: Surface, id: i64) -> Option<&OwnRow> {
        if surface != Surface::Inventory {
            return None;
        }
        self.own.as_ref()?.rows.iter().find(|r| r.rowid == id)
    }
    fn validate_own(&self) -> Result<()> {
        if let Some(own) = &self.own {
            validate_id(&own.key)?;
            own.suffix.validate()?;
            if own.suffix.sequence() != self.chain.terminal_sequence() {
                return Err(Error::IntegrityFailed);
            }
            let mut seen = std::collections::BTreeSet::new();
            if own.format != 2 || own.rows.len() > 3 {
                return Err(Error::IntegrityFailed);
            }
            for r in &own.rows {
                if ![own.key.as_str(), HEAD, EXECUTION].contains(&r.row.locator.as_str())
                    || r.row.kind.as_deref() != Some("projection")
                    || r.row.primary.is_some()
                    || !hash(&r.row.digest)
                    || !seen.insert(r.row.locator.as_str())
                    || self.boundaries[Surface::Inventory.index()]
                        .as_ref()
                        .is_none_or(|b| r.rowid > b.rowid)
                {
                    return Err(Error::IntegrityFailed);
                }
            }
        }
        Ok(())
    }
}
pub(crate) fn capture_owned(
    c: &Connection,
    key: &[u8; 32],
    name: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Cut> {
    validate_id(name)?;
    let mut cut = capture(c, key, charge)?;
    let mut rows = vec![];
    for locator in [name, HEAD, EXECUTION] {
        charge(512)?;
        let id:Option<i64>=c.query_row("SELECT rowid FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",[locator],|r|r.get(0)).optional()?;
        if let Some(rowid) = id {
            rows.push(OwnRow {
                rowid,
                row: row(c, Surface::Inventory, rowid, charge)?.ok_or(Error::IntegrityFailed)?,
            });
        }
    }
    cut.own = Some(OwnedCut {
        format: 2,
        key: name.into(),
        rows,
        suffix: suffix::capture(c, cut.chain.terminal_sequence(), charge)?,
    });
    cut.validate_cursor(&cut.initial())?;
    Ok(cut)
}
fn row(
    c: &Connection,
    surface: Surface,
    id: i64,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Option<Row>> {
    // Table/column identifiers are closed native constants, never saved input.
    let (columns, limits): (&[&str], &[usize]) = match surface {
        Surface::Command => (
            &[
                "command_id",
                "projection_key",
                "request_hash",
                "result_json",
                "projection_json",
                "recorded_at",
            ],
            &[256, 256, 64, 1024, MAX_COMMIT_BYTES, 128],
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
        Surface::Commit => (
            &[
                "command_id",
                "base_request_hash",
                "projection_bindings_json",
                "inventory_json",
            ],
            &[256, 64, 128 * 1024, 1024 * 1024],
        ),
    };
    charge(512)?;
    let lengths = columns
        .iter()
        .map(|v| format!("length(CAST({v} AS BLOB))"))
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!("SELECT {lengths} FROM {} WHERE rowid=?1", surface.table());
    let sizes: Option<Vec<usize>> = c
        .query_row(&sql, [id], |r| {
            (0..columns.len()).map(|i| r.get(i)).collect()
        })
        .optional()?;
    let Some(sizes) = sizes else { return Ok(None) };
    for (n, max) in sizes.iter().zip(limits) {
        if n > max {
            return Err(Error::InvalidInput);
        }
        charge(*n)?;
    }
    let sql = format!(
        "SELECT {} FROM {} WHERE rowid=?1",
        columns.join(","),
        surface.table()
    );
    let values: Vec<String> = c.query_row(&sql, [id], |r| {
        limits
            .iter()
            .enumerate()
            .map(|(i, max)| bounded(r, i, *max))
            .collect()
    })?;
    // Stream the existing strings into a digest, without another full body Vec.
    let mut digest = Sha256::new();
    digest.update(b"CodeSwitchOS/census-command-surface/v1\0");
    digest.update([surface.index() as u8]);
    digest.update(id.to_le_bytes());
    for value in &values {
        digest.update((value.len() as u64).to_le_bytes());
        digest.update(value.as_bytes());
    }
    charge(match surface {
        Surface::Command => sizes[0] + sizes[1],
        Surface::Inventory => sizes[0] + sizes[1],
        Surface::Commit => sizes[0],
    })?;
    let (locator, kind, primary) = match surface {
        Surface::Command => (values[0].clone(), None, Some(values[1].clone())),
        Surface::Inventory => (values[1].clone(), Some(values[0].clone()), None),
        Surface::Commit => (values[0].clone(), None, None),
    };
    Ok(Some(Row {
        locator,
        kind,
        primary,
        digest: hex::encode(digest.finalize()),
    }))
}
pub(super) fn verify_chain(
    c: &Connection,
    key: &[u8; 32],
    cut: &RangeCut,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    let (anchor, digest) = anchor_charged(c, key, charge)?;
    if anchor.kind != cut.anchor_kind
        || digest != cut.anchor_digest
        || anchor.baseline != cut.baseline
        || anchor.through_event_sequence != cut.baseline_through
    {
        return Err(Error::IntegrityFailed);
    }
    if cut.terminal.sequence > 0 {
        let command = command_at(c, cut.terminal.sequence, charge)?;
        if Some(&command) != cut.terminal.command.as_ref() {
            return Err(Error::IntegrityFailed);
        }
        let (receipt, digest) = receipt_charged(c, key, &command, charge)?;
        if receipt.anchor_digest != cut.anchor_digest
            || digest != cut.terminal.digest
            || receipt.after != cut.terminal.state
            || receipt.through_event_sequence != cut.terminal.through
        {
            return Err(Error::IntegrityFailed);
        }
        authenticate_original(c, &receipt, digest, charge)?;
    }
    charge(0)
}
pub(crate) fn capture(
    c: &Connection,
    key: &[u8; 32],
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Cut> {
    let chain = super::capture(c, key, charge)?;
    let mut boundaries = [None, None, None];
    for surface in [Surface::Command, Surface::Inventory, Surface::Commit] {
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
            let original = row(c, surface, id, charge)?.ok_or(Error::IntegrityFailed)?;
            boundaries[surface.index()] = Some(Boundary {
                rowid: id,
                digest: original.digest,
            });
        }
    }
    let cut = Cut {
        chain,
        boundaries,
        own: None,
    };
    cut.validate_cursor(&cut.initial())?;
    charge(0)?;
    Ok(cut)
}
// Precharge the exact public validator's separate original hash/read and
// attribution proof reads. It does not inspect resource-reference rows; those
// remain a separate required stream, never inferred from this relation.
fn public_proof(
    c: &Connection,
    command: &str,
    primary: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<bool> {
    charge(512)?;
    let (record,commit):(bool,bool)=c.query_row("SELECT EXISTS(SELECT 1 FROM data_inventory_records WHERE record_kind='command' AND record_id=?1),EXISTS(SELECT 1 FROM data_inventory_commits WHERE command_id=?1)",[command],|r|Ok((r.get(0)?,r.get(1)?)))?;
    if !record && !commit {
        return Ok(false);
    }
    if !record || !commit {
        return Err(Error::IntegrityFailed);
    }
    // Authenticator reads original text twice (record hash, exact projection).
    original_preflight(c, command, charge)?;
    original_preflight(c, command, charge)?;
    charge(512)?;
    let sizes:(usize,usize,usize)=c.query_row("SELECT length(CAST(origin_command_id AS BLOB)),length(CAST(content_hash AS BLOB)),length(CAST(ownership_json AS BLOB)) FROM data_inventory_records WHERE record_kind='command' AND record_id=?1",[command],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    if sizes.0 > 256 || sizes.1 > 64 || sizes.2 > 4096 {
        return Err(Error::InvalidInput);
    }
    charge(sizes.0 + sizes.1 + sizes.2)?;
    let origin:String=c.query_row("SELECT origin_command_id FROM data_inventory_records WHERE record_kind='command' AND record_id=?1",[command],|r|bounded(r,0,256))?;
    if origin != command {
        return Err(Error::IntegrityFailed);
    }
    charge(sizes.0 + sizes.1 + sizes.2)?; // validator's repeated attribution row
    let sizes:(usize,usize,usize)=c.query_row("SELECT length(CAST(base_request_hash AS BLOB)),length(CAST(inventory_json AS BLOB)),length(CAST(projection_bindings_json AS BLOB)) FROM data_inventory_commits WHERE command_id=?1",[command],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    if sizes.0 > 64 || sizes.1 > 1024 * 1024 || sizes.2 > 128 * 1024 {
        return Err(Error::InvalidInput);
    }
    charge(sizes.0 + sizes.1 + sizes.2 + 64 + 256 + 1024)?;
    let proof = inventory::authenticated_command_projection_bounded_in(
        c,
        primary,
        command,
        MAX_COMMIT_BYTES,
    )?
    .ok_or(Error::IntegrityFailed)?;
    if proof.result.duplicate {
        return Err(Error::IntegrityFailed);
    }
    charge(0)?;
    Ok(true)
}
fn relation(
    c: &Connection,
    key: &[u8; 32],
    cut: &Cut,
    selected: &Row,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<(Relation, Option<RangeFact>)> {
    if let Some(kind) = &selected.kind {
        if kind != "command" {
            if !matches!(kind.as_str(), "projection" | "event") {
                return Err(Error::IntegrityFailed);
            }
            return Ok((Relation::DeferredInventory, None));
        }
    }
    let command = &selected.locator;
    charge(512)?;
    let primary: Option<String> = c
        .query_row(
            "SELECT projection_key FROM commands WHERE command_id=?1",
            [command],
            |r| bounded(r, 0, 256),
        )
        .optional()?;
    let Some(primary) = primary else {
        return Ok((Relation::MissingOriginal, None));
    };
    if selected.primary.as_ref().is_some_and(|p| p != &primary) {
        return Err(Error::IntegrityFailed);
    }
    if private_command(command) {
        let control = controls::authenticate(c, key, &cut.chain, &primary, command, charge)?;
        if matches!(
            &control,
            controls::Control::Anchor
                | controls::Control::BaselinePage
                | controls::Control::Protected(_)
        ) && !public_proof(c, command, &primary, charge)?
        {
            return Err(Error::IntegrityFailed);
        }
        return Ok(match control {
            controls::Control::Anchor => (Relation::Anchor, None),
            controls::Control::BaselinePage => (Relation::Baseline, None),
            controls::Control::Protected(proof) => (Relation::Protected, Some(*proof)),
            controls::Control::Unresolved => (Relation::BaselineOrUnknownPrivate, None),
            controls::Control::MissingOriginal => (Relation::MissingOriginal, None),
            controls::Control::MissingReceipt => (Relation::MissingReceipt, None),
        });
    }
    let q = receipt_command(command);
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
    {
        return Err(Error::IntegrityFailed);
    }
    let exact = command == &q && primary == HEAD
        || command == &receipt.footprint.command && primary == receipt.footprint.key
        || receipt
            .content
            .as_ref()
            .is_some_and(|r| command == &r.command && primary == r.key)
        || command == &receipt.original.command_id && primary == receipt.original.primary_key;
    if !exact {
        return Err(Error::IntegrityFailed);
    }
    charge(512)?;
    if !c.query_row(
        "SELECT EXISTS(SELECT 1 FROM commands WHERE command_id=?1)",
        [&receipt.original.command_id],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok((Relation::MissingOriginal, None));
    }
    let original = authenticate_original(c, &receipt, digest, charge)?;
    let public = public_proof(c, command, &primary, charge)?;
    Ok((
        if public {
            Relation::Protected
        } else {
            Relation::ContinuityOnly
        },
        Some(original),
    ))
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
    verify_chain(c, key, &cut.chain, charge)?;
    for surface in [Surface::Command, Surface::Inventory, Surface::Commit] {
        if let Some(boundary) = &cut.boundaries[surface.index()] {
            let current = row(c, surface, boundary.rowid, charge)?;
            if current.as_ref().is_none_or(|r| r.digest != boundary.digest) {
                let saved = cut
                    .shadow(surface, boundary.rowid)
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
        let shadow = if surface == Surface::Inventory {
            cut.own.as_ref().and_then(|own| {
                own.rows
                    .iter()
                    .filter(|r| next.after.is_none_or(|a| r.rowid > a) && r.rowid <= boundary.rowid)
                    .min_by_key(|r| r.rowid)
            })
        } else {
            None
        };
        let id = match (id, shadow) {
            (Some(id), Some(r)) => Some(id.min(r.rowid)),
            (None, Some(r)) => Some(r.rowid),
            (id, None) => id,
        };
        let Some(id) = id else {
            next.surface = surface.next();
            next.after = None;
            continue;
        };
        let current = row(c, surface, id, charge)?;
        let selected = if let Some(saved) = cut.shadow(surface, id) {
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

/// Read-only original bytes for native archive adapters, reauthenticated from
/// the selected physical fact. No deserializer or execution authority escapes.
pub(crate) struct AdapterOriginal {
    pub(crate) primary: String,
    pub(crate) command: String,
    pub(crate) projection_json: String,
    pub(crate) result: CommitResult,
    pub(crate) concerns_archive: bool,
}
impl Fact {
    pub(crate) fn adapter_original(
        &self,
        c: &Connection,
        key: &[u8; 32],
        cut: &Cut,
        charge: &mut impl FnMut(usize) -> Result<()>,
    ) -> Result<Option<AdapterOriginal>> {
        self.validate()?;
        if self.surface != Surface::Command
            || !matches!(
                self.relation,
                Relation::Protected | Relation::ContinuityOnly
            )
        {
            return Ok(None);
        }
        let selected = row(c, self.surface, self.rowid, charge)?.ok_or(Error::IntegrityFailed)?;
        if selected.digest != self.row_digest
            || hex::encode(Sha256::digest(selected.locator.as_bytes())) != self.locator_digest
        {
            return Err(Error::IntegrityFailed);
        }
        if private_command(&selected.locator) {
            return Ok(None);
        }
        verify_chain(c, key, &cut.chain, charge)?;
        let q = receipt_command(&selected.locator);
        let (receipt, digest) = receipt_charged(c, key, &q, charge)?;
        if receipt.anchor_digest != cut.chain.anchor_digest
            || receipt.sequence > cut.chain.terminal.sequence
            || receipt.original.command_id != selected.locator
        {
            return Err(Error::IntegrityFailed);
        }
        if self.original.as_ref() != Some(&authenticate_original(c, &receipt, digest, charge)?) {
            return Err(Error::IntegrityFailed);
        }
        original_preflight(c, &selected.locator, charge)?;
        let original = original(c, &selected.locator)?.ok_or(Error::IntegrityFailed)?;
        archive_exclusion::charge_private(
            c,
            &receipt.footprint.key,
            &receipt.footprint.command,
            true,
            charge,
        )?;
        let footprint = footprint::read(c, &receipt)?.ok_or(Error::IntegrityFailed)?;
        let concerns_archive = footprint.writes.iter().any(|v| archive_adapter_key(&v.key))
            || original
                .events
                .iter()
                .any(|(event, _)| event.kind == "ordinary.archive.publication.v1");
        let result = serde_json::from_str(&original.result_json)?;
        charge(0)?;
        Ok(Some(AdapterOriginal {
            primary: original.key,
            command: original.command,
            projection_json: original.projection_json,
            result,
            concerns_archive,
        }))
    }
}
fn archive_adapter_key(key: &str) -> bool {
    key.starts_with("ordinary.archive.")
        || key.starts_with("desktop.direct-chat-journal.")
        || key.starts_with("ordinary-chat.outbox-stage.")
}
