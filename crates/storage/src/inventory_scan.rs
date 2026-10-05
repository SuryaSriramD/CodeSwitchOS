//! Connection-bound streaming inventory. No transaction survives a page call.
use super::*;

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum InventoryScanPhase {
    Projections,
    Commands,
    Events,
    Search,
    Outbox,
    Attributions,
    Claims,
    References,
    Complete,
}
impl InventoryScanPhase {
    fn next(self) -> Self {
        match self {
            Self::Projections => Self::Commands,
            Self::Commands => Self::Events,
            Self::Events => Self::Search,
            Self::Search => Self::Outbox,
            Self::Outbox => Self::Attributions,
            Self::Attributions => Self::Claims,
            Self::Claims => Self::References,
            _ => Self::Complete,
        }
    }
}
#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InventoryScanTotals {
    pub projections: u64,
    pub commands: u64,
    pub events: u64,
    pub search_rows: u64,
    pub outbox_rows: u64,
    pub inventory_records: u64,
    pub inventory_claims: u64,
    pub resource_references: u64,
    pub resources: u64,
    pub unmapped: u64,
    pub stale: u64,
    pub orphans: u64,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InventoryPage {
    pub project_id: String,
    pub page: u64,
    pub phase: InventoryScanPhase,
    pub records: Vec<InventoryRecordSummary>,
    /// Resource groups are emitted only after every indexed reference has been
    /// checked, even when that group spans many pages.
    pub resources: Vec<InventoryResourceSummary>,
    /// Exact individual edges, including all authenticated ownership claims.
    /// No global project count bounds traversal of a shared resource.
    pub resource_references: Vec<InventoryResourceReference>,
    pub totals: InventoryScanTotals,
    pub complete: bool,
    pub sql_mapping_complete: bool,
    pub domain_coverage_complete: bool,
    pub confirmation_available: bool,
    pub facts_digest: String,
    pub previous_digest: String,
    pub digest: String,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InventoryResourceReference {
    pub resource: InventoryResource,
    pub record_kind: InventoryRecordKind,
    pub record_id: String,
    pub ownership: Option<InventoryOwnership>,
}
#[derive(Clone)]
struct PendingResource {
    resource: InventoryResource,
    projects: BTreeSet<String>,
    projects_complete: bool,
    application: bool,
    count: usize,
    unverified: bool,
}
#[derive(Clone)]
struct State {
    phase: InventoryScanPhase,
    cursor: [String; 4],
    page: u64,
    totals: InventoryScanTotals,
    digest: String,
    pending: Option<PendingResource>,
}
/// The actual Store reference fixes the SQLite connection used for every
/// data_version comparison. This cannot be serialized, cloned or reconstructed
/// from page metadata. It owns no database/dispatch lock between calls.
pub struct InventoryScan<'a> {
    store: &'a Store,
    project: String,
    stamp: (u64, u64),
    state: State,
    invalidated: bool,
}
impl Store {
    pub fn begin_deletion_inventory(&self, project_id: &str) -> Result<InventoryScan<'_>> {
        project(project_id)?;
        let c = self.lock()?;
        let first = stamp(&c)?;
        let second = stamp(&c)?;
        if first != second {
            return Err(Error::IntegrityFailed);
        }
        Ok(InventoryScan {
            store: self,
            project: project_id.into(),
            stamp: first,
            state: State {
                phase: InventoryScanPhase::Projections,
                cursor: Default::default(),
                page: 0,
                totals: Default::default(),
                digest: hex::encode(Sha256::digest(serde_json::to_vec(&(
                    "CodeSwitchOS/inventory-pages/v1",
                    project_id,
                ))?)),
                pending: None,
            },
            invalidated: false,
        })
    }
}
impl InventoryScan<'_> {
    /// At most 128 rows and 32MiB inspected bytes per page. A nonempty page ends
    /// early at the byte bound, retaining only fully inspected rows. A single
    /// oversized row or integrity/deadline error invalidates the scan.
    pub fn next_page(&mut self, limit: usize) -> Result<InventoryPage> {
        if self.invalidated
            || self.state.phase == InventoryScanPhase::Complete
            || limit == 0
            || limit > 128
        {
            return Err(Error::InvalidInput);
        }
        let result = self.read_page(limit);
        if result.is_err() {
            // Temporary debug diagnostic; no request IDs, paths, SQL, JSON or
            // user content may be included in this failure classification.
            #[cfg(debug_assertions)]
            eprintln!(
                "inventory next_page failed: phase={:?} page={} limit={} error_class={}",
                self.state.phase,
                self.state.page,
                limit,
                match result.as_ref().err() {
                    Some(Error::InvalidInput) => "invalid-input",
                    Some(Error::IntegrityFailed) => "integrity-failed",
                    _ => "storage-error",
                }
            );
            self.invalidated = true;
        }
        result
    }
    fn read_page(&mut self, limit: usize) -> Result<InventoryPage> {
        let mut c = self.store.lock()?;
        if stamp(&c)? != self.stamp {
            return Err(Error::IntegrityFailed);
        }
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        // Reading a real table fixes the snapshot before rechecking the stamp.
        tx.query_row(
            "SELECT count(*) FROM (SELECT 1 FROM projections LIMIT 1)",
            [],
            |r| r.get::<_, u64>(0),
        )?;
        if stamp(&tx)? != self.stamp {
            return Err(Error::IntegrityFailed);
        }
        let mut next = self.state.clone();
        let phase = next.phase;
        let mut budget = ReadBudget::new();
        let mut records = Vec::new();
        let mut resources = Vec::new();
        let mut references = Vec::new();
        let mut facts = Sha256::new();
        facts.update(b"CodeSwitchOS/inventory-page-facts/v1\0");
        let phase_result = (|| -> Result<bool> {
            Ok(match phase {
                InventoryScanPhase::Projections
                | InventoryScanPhase::Commands
                | InventoryScanPhase::Events => read_records(
                    &tx,
                    &self.project,
                    &mut next,
                    limit,
                    &mut budget,
                    &mut records,
                    &mut facts,
                )?,
                InventoryScanPhase::Search | InventoryScanPhase::Outbox => {
                    read_auxiliary(&tx, &mut next, limit, &mut budget, &mut facts)?
                }
                InventoryScanPhase::Attributions | InventoryScanPhase::Claims => {
                    read_index(&tx, &mut next, limit, &mut budget, &mut facts)?
                }
                InventoryScanPhase::References => read_references(
                    &tx,
                    &mut next,
                    limit,
                    &mut budget,
                    &mut facts,
                    &mut resources,
                    &mut references,
                )?,
                InventoryScanPhase::Complete => return Err(Error::InvalidInput),
            })
        })();
        #[cfg(debug_assertions)]
        if phase_result.is_err() {
            let now = Instant::now();
            eprintln!(
                "inventory page phase failed: phase={:?} page={} limit={} bytes={} byte_limit_reached={} elapsed={:?} deadline_overrun={:?}",
                phase,
                self.state.page,
                limit,
                budget.bytes,
                budget.byte_limit_reached,
                now.saturating_duration_since(budget.deadline - Duration::from_secs(5)),
                now.saturating_duration_since(budget.deadline),
            );
        }
        let phase_finished = phase_result?;
        if phase_finished {
            if phase == InventoryScanPhase::References {
                finish_resource(&mut next, &mut resources)?;
            }
            next.phase = phase.next();
            next.cursor = Default::default();
        }
        let complete = next.phase == InventoryScanPhase::Complete;
        if complete
            && (next.totals.search_rows != next.totals.events
                || next.totals.outbox_rows != next.totals.events)
        {
            return Err(Error::IntegrityFailed);
        }
        next.page = next.page.checked_add(1).ok_or(Error::InvalidInput)?;
        let mut page = InventoryPage {
            project_id: self.project.clone(),
            page: next.page,
            phase,
            records,
            resources,
            resource_references: references,
            totals: next.totals.clone(),
            complete,
            sql_mapping_complete: complete
                && next.totals.unmapped == 0
                && next.totals.stale == 0
                && next.totals.orphans == 0,
            domain_coverage_complete: false,
            confirmation_available: false,
            facts_digest: hex::encode(facts.finalize()),
            previous_digest: next.digest.clone(),
            digest: String::new(),
        };
        page.digest = hex::encode(Sha256::digest(serde_json::to_vec(&(
            "CodeSwitchOS/inventory-page/v1",
            &page,
        ))?));
        budget.check()?;
        if stamp(&tx)? != self.stamp {
            return Err(Error::IntegrityFailed);
        }
        tx.commit()?;
        if stamp(&c)? != self.stamp {
            return Err(Error::IntegrityFailed);
        }
        next.digest = page.digest.clone();
        self.state = next;
        Ok(page)
    }
}
fn stamp(c: &Connection) -> Result<(u64, u64)> {
    Ok((
        c.query_row("PRAGMA data_version", [], |r| r.get(0))?,
        c.total_changes(),
    ))
}
fn bump(n: &mut u64) -> Result<()> {
    *n = n.checked_add(1).ok_or(Error::InvalidInput)?;
    Ok(())
}
/// Stage one row's cursor/counters/digest separately. If cumulative inspected
/// bytes fill a nonempty page, discard only this uncompleted row; it is visited
/// again on the next page. Integrity/time errors never become pagination.
fn bounded_row<T>(
    state: &mut State,
    budget: &mut ReadBudget,
    facts: &mut Sha256,
    count: usize,
    read: impl FnOnce(&mut State, &mut ReadBudget, &mut Sha256) -> Result<T>,
) -> Result<Option<T>> {
    let mut candidate = state.clone();
    let mut hash = facts.clone();
    let value = match read(&mut candidate, budget, &mut hash) {
        Ok(value) => value,
        Err(_) if budget.byte_limit_reached && count > 0 => return Ok(None),
        Err(error) => return Err(error),
    };
    *state = candidate;
    *facts = hash;
    Ok(Some(value))
}
fn row_fact(
    row: &rusqlite::Row<'_>,
    columns: usize,
    budget: &mut ReadBudget,
    hash: &mut Sha256,
) -> Result<()> {
    for i in 0..columns {
        match row.get_ref(i)? {
            rusqlite::types::ValueRef::Integer(v) => {
                budget.add(8)?;
                hash.update([0]);
                hash.update(v.to_le_bytes());
            }
            rusqlite::types::ValueRef::Text(v) => {
                budget.add(v.len())?;
                hash.update([1]);
                hash.update((v.len() as u64).to_le_bytes());
                hash.update(v);
            }
            rusqlite::types::ValueRef::Null => hash.update([2]),
            _ => return Err(Error::IntegrityFailed),
        }
    }
    Ok(())
}
fn attribution(
    c: &Connection,
    kind: InventoryRecordKind,
    id: &str,
    budget: &mut ReadBudget,
) -> Result<(String, Option<InventoryAttribution>, bool)> {
    let hash = record_hash(c, kind, id, budget)?.ok_or(Error::IntegrityFailed)?;
    let saved=c.query_row("SELECT content_hash,ownership_json,origin_command_id FROM data_inventory_records WHERE record_kind=?1 AND record_id=?2",params![kind.key(),id],|r|Ok((bounded_text(r,0,64)?,bounded_text(r,1,4096)?,bounded_text(r,2,256)?))).optional()?;
    let Some((expected, owners, origin)) = saved else {
        return Ok((hash, None, false));
    };
    if expected != hash {
        return Ok((hash, None, true));
    }
    let a = authenticated_attribution(c, kind, id, &origin, budget)?;
    if serde_json::from_str::<InventoryOwnership>(&owners)? != a.ownership {
        return Err(Error::IntegrityFailed);
    }
    let mut stmt=c.prepare("SELECT resource_kind,resource_id,reference_json FROM data_inventory_references WHERE record_kind=?1 AND record_id=?2 ORDER BY resource_kind,resource_id LIMIT ?3")?;
    let mut rows = stmt.query(params![kind.key(), id, RECORD_RESOURCE_LIMIT + 1])?;
    let mut actual = Vec::new();
    while let Some(row) = rows.next()? {
        budget.check()?;
        if actual.len() == RECORD_RESOURCE_LIMIT {
            return Err(Error::IntegrityFailed);
        }
        let value = bounded_text(row, 2, 1024)?;
        budget.add(value.len())?;
        let r: InventoryResource = serde_json::from_str(&value)?;
        validate_resource(&r)?;
        if r.kind.key() != bounded_text(row, 0, 64)? || r.identity != bounded_text(row, 1, 256)? {
            return Err(Error::IntegrityFailed);
        }
        actual.push(r);
    }
    actual.sort_by(|a, b| (a.kind, &a.identity).cmp(&(b.kind, &b.identity)));
    let mut expected = a.resources.clone();
    expected.sort_by(|a, b| (a.kind, &a.identity).cmp(&(b.kind, &b.identity)));
    if actual != expected {
        return Err(Error::IntegrityFailed);
    }
    Ok((hash, Some(a), false))
}
fn read_records(
    c: &Connection,
    project: &str,
    state: &mut State,
    limit: usize,
    budget: &mut ReadBudget,
    out: &mut Vec<InventoryRecordSummary>,
    facts: &mut Sha256,
) -> Result<bool> {
    let(kind,sql)=match state.phase {
        InventoryScanPhase::Projections=>(InventoryRecordKind::Projection,"SELECT projection_key FROM projections WHERE projection_key>?1 ORDER BY projection_key LIMIT ?2"),
        InventoryScanPhase::Commands=>(InventoryRecordKind::Command,"SELECT command_id FROM commands WHERE command_id>?1 ORDER BY command_id LIMIT ?2"),
        _=>(InventoryRecordKind::Event,"SELECT CAST(sequence AS TEXT) FROM events WHERE sequence>CAST(?1 AS INTEGER) ORDER BY sequence LIMIT ?2"),
    };
    let mut stmt = c.prepare(sql)?;
    let mut rows = stmt.query(params![state.cursor[0], limit])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        let Some(record) = bounded_row(state, budget, facts, count, |state, budget, facts| {
            let id = bounded_text(row, 0, 256)?;
            let (hash, a, stale) = attribution(c, kind, &id, budget)?;
            let disposition = match &a {
                None if stale => {
                    bump(&mut state.totals.stale)?;
                    InventoryDisposition::Stale
                }
                None => {
                    bump(&mut state.totals.unmapped)?;
                    InventoryDisposition::Unmapped
                }
                Some(a) if a.ownership.projects.iter().any(|p| p == project) => {
                    if a.ownership.application || a.ownership.projects.len() > 1 {
                        InventoryDisposition::Shared
                    } else {
                        InventoryDisposition::ProjectExclusive
                    }
                }
                Some(a) if a.ownership.projects.is_empty() => InventoryDisposition::Application,
                Some(_) => InventoryDisposition::OtherProject,
            };
            match kind {
                InventoryRecordKind::Projection => bump(&mut state.totals.projections)?,
                InventoryRecordKind::Command => bump(&mut state.totals.commands)?,
                InventoryRecordKind::Event => bump(&mut state.totals.events)?,
            };
            facts.update(hash.as_bytes());
            state.cursor[0] = id.clone();
            Ok(InventoryRecordSummary {
                kind,
                id,
                content_hash: hash,
                disposition,
                ownership: a.map(|a| a.ownership),
            })
        })?
        else {
            return Ok(false);
        };
        out.push(record);
        count += 1;
    }
    Ok(count < limit)
}
fn read_auxiliary(
    c: &Connection,
    state: &mut State,
    limit: usize,
    budget: &mut ReadBudget,
    facts: &mut Sha256,
) -> Result<bool> {
    let search = state.phase == InventoryScanPhase::Search;
    let sql = if search {
        "SELECT s.rowid,s.project_id,s.kind,s.body,e.project_id,e.kind,e.payload_json FROM event_search s LEFT JOIN events e ON e.sequence=s.rowid WHERE s.rowid>CAST(?1 AS INTEGER) ORDER BY s.rowid LIMIT ?2"
    } else {
        "SELECT o.event_sequence,o.delivery_id,o.acknowledged_at,e.event_id FROM outbox o LEFT JOIN events e ON e.sequence=o.event_sequence WHERE o.event_sequence>CAST(?1 AS INTEGER) ORDER BY o.event_sequence LIMIT ?2"
    };
    let mut stmt = c.prepare(sql)?;
    let columns = stmt.column_count();
    let mut rows = stmt.query(params![state.cursor[0], limit])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        if bounded_row(state, budget, facts, count, |state, budget, facts| {
            row_fact(row, columns, budget, facts)?;
            if search {
                for (a, b) in [(1, 4), (2, 5), (3, 6)] {
                    if row
                        .get_ref(a)?
                        .as_str()
                        .map_err(|_| Error::IntegrityFailed)?
                        != row
                            .get_ref(b)?
                            .as_str()
                            .map_err(|_| Error::IntegrityFailed)?
                    {
                        return Err(Error::IntegrityFailed);
                    }
                }
                bump(&mut state.totals.search_rows)?;
            } else {
                if row
                    .get_ref(1)?
                    .as_str()
                    .map_err(|_| Error::IntegrityFailed)?
                    != row
                        .get_ref(3)?
                        .as_str()
                        .map_err(|_| Error::IntegrityFailed)?
                {
                    return Err(Error::IntegrityFailed);
                }
                bump(&mut state.totals.outbox_rows)?;
            }
            state.cursor[0] = row.get::<_, u64>(0)?.to_string();
            Ok(())
        })?
        .is_none()
        {
            return Ok(false);
        }
        count += 1;
    }
    Ok(count < limit)
}
fn parse_kind(value: &str) -> Result<InventoryRecordKind> {
    match value {
        "projection" => Ok(InventoryRecordKind::Projection),
        "command" => Ok(InventoryRecordKind::Command),
        "event" => Ok(InventoryRecordKind::Event),
        _ => Err(Error::IntegrityFailed),
    }
}
fn read_index(
    c: &Connection,
    state: &mut State,
    limit: usize,
    budget: &mut ReadBudget,
    facts: &mut Sha256,
) -> Result<bool> {
    let claims = state.phase == InventoryScanPhase::Claims;
    let sql = if claims {
        "SELECT command_id,base_request_hash,inventory_json,projection_bindings_json FROM data_inventory_commits WHERE command_id>?1 ORDER BY command_id LIMIT ?3"
    } else {
        "SELECT record_kind,record_id,origin_command_id,content_hash,ownership_json FROM data_inventory_records WHERE (record_kind,record_id)>(?1,?2) ORDER BY record_kind,record_id LIMIT ?3"
    };
    let mut stmt = c.prepare(sql)?;
    let columns = stmt.column_count();
    let mut rows = stmt.query(params![state.cursor[0], state.cursor[1], limit])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        if bounded_row(state, budget, facts, count, |state, budget, facts| {
            row_fact(row, columns, budget, facts)?;
            let a = bounded_text(row, 0, 256)?;
            if claims {
                if record_hash(c, InventoryRecordKind::Command, &a, budget)?.is_none() {
                    bump(&mut state.totals.orphans)?;
                } else {
                    authenticated_attribution(c, InventoryRecordKind::Command, &a, &a, budget)?;
                }
                bump(&mut state.totals.inventory_claims)?;
                state.cursor[0] = a;
            } else {
                let id = bounded_text(row, 1, 256)?;
                if record_hash(c, parse_kind(&a)?, &id, budget)?.is_none() {
                    bump(&mut state.totals.orphans)?;
                }
                bump(&mut state.totals.inventory_records)?;
                state.cursor[0] = a;
                state.cursor[1] = id;
            }
            Ok(())
        })?
        .is_none()
        {
            return Ok(false);
        }
        count += 1;
    }
    Ok(count < limit)
}
// This cache belongs to one read_references call and therefore one immutable
// SQLite page transaction. It must never move into ReadBudget: publication also
// uses ReadBudget while writing records. Keep only a small ownership result,
// never the decoded record, proof or its up-to-516 resource list.
const REFERENCE_PAGE_CACHE_LIMIT: usize = 16;
#[derive(Clone, Debug, PartialEq, Eq)]
struct ReferenceOwnership {
    orphan: bool,
    ownership: Option<InventoryOwnership>,
}
struct ReferencePageEntry {
    kind: InventoryRecordKind,
    id: String,
    value: ReferenceOwnership,
    logical_bytes: usize,
}
#[derive(Default)]
struct ReferencePageCache {
    entries: Vec<ReferencePageEntry>,
}
impl ReferencePageCache {
    fn read(
        &mut self,
        c: &Connection,
        kind: InventoryRecordKind,
        id: &str,
        budget: &mut ReadBudget,
    ) -> Result<ReferenceOwnership> {
        if let Some(entry) = self.entries.iter().find(|e| e.kind == kind && e.id == id) {
            // Retain the full successful miss's conservative byte charge and
            // the deadline check, including add(0) for an absent record.
            budget.add(entry.logical_bytes)?;
            return Ok(entry.value.clone());
        }
        budget.check()?;
        let before = budget.bytes;
        let value = if record_hash(c, kind, id, budget)?.is_none() {
            ReferenceOwnership {
                orphan: true,
                ownership: None,
            }
        } else {
            ReferenceOwnership {
                orphan: false,
                ownership: attribution(c, kind, id, budget)?.1.map(|a| a.ownership),
            }
        };
        // Only a completely validated result enters the cache. Stale/unmapped
        // rows stay unverified; an orphan still counts separately for each edge.
        let logical_bytes = budget.bytes - before;
        #[cfg(test)]
        {
            budget.reference_record_reads += 1;
        }
        if self.entries.len() == REFERENCE_PAGE_CACHE_LIMIT {
            self.entries.remove(0);
        }
        self.entries.push(ReferencePageEntry {
            kind,
            id: id.into(),
            value: value.clone(),
            logical_bytes,
        });
        Ok(value)
    }
}
#[allow(clippy::too_many_arguments)]
fn read_references(
    c: &Connection,
    state: &mut State,
    limit: usize,
    budget: &mut ReadBudget,
    facts: &mut Sha256,
    out: &mut Vec<InventoryResourceSummary>,
    references: &mut Vec<InventoryResourceReference>,
) -> Result<bool> {
    let mut cache = ReferencePageCache::default();
    let mut stmt=c.prepare("SELECT resource_kind,resource_id,record_kind,record_id,reference_json FROM data_inventory_references INDEXED BY data_inventory_resource WHERE (resource_kind,resource_id,record_kind,record_id)>(?1,?2,?3,?4) ORDER BY resource_kind,resource_id,record_kind,record_id LIMIT ?5")?;
    let mut rows = stmt.query(params![
        state.cursor[0],
        state.cursor[1],
        state.cursor[2],
        state.cursor[3],
        limit
    ])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        let Some((summaries, reference)) =
            bounded_row(state, budget, facts, count, |state, budget, facts| {
                let mut summaries = Vec::new();
                row_fact(row, 5, budget, facts)?;
                let resource: InventoryResource =
                    serde_json::from_str(&bounded_text(row, 4, 1024)?)?;
                validate_resource(&resource)?;
                if bounded_text(row, 0, 64)? != resource.kind.key()
                    || bounded_text(row, 1, 256)? != resource.identity
                {
                    return Err(Error::IntegrityFailed);
                }
                if state.pending.as_ref().is_some_and(|p| {
                    p.resource.kind != resource.kind || p.resource.identity != resource.identity
                }) {
                    finish_resource(state, &mut summaries)?;
                }
                let kind = parse_kind(&bounded_text(row, 2, 16)?)?;
                let id = bounded_text(row, 3, 256)?;
                let value = cache.read(c, kind, &id, budget)?;
                if value.orphan {
                    bump(&mut state.totals.orphans)?;
                }
                let ownership = value.ownership;
                let pending = state.pending.get_or_insert_with(|| PendingResource {
                    resource: resource.clone(),
                    projects: BTreeSet::new(),
                    projects_complete: true,
                    application: false,
                    count: 0,
                    unverified: false,
                });
                if pending.resource != resource {
                    return Err(Error::IntegrityFailed);
                }
                pending.count = pending.count.checked_add(1).ok_or(Error::InvalidInput)?;
                if let Some(ownership) = &ownership {
                    pending.application |= ownership.application;
                    for project in &ownership.projects {
                        if pending.projects.contains(project) {
                            continue;
                        }
                        if pending.projects.len() == 64 {
                            pending.projects_complete = false;
                        } else {
                            pending.projects.insert(project.clone());
                        }
                    }
                } else {
                    pending.unverified = true;
                }
                let reference = InventoryResourceReference {
                    resource,
                    record_kind: kind,
                    record_id: id,
                    ownership,
                };
                bump(&mut state.totals.resource_references)?;
                for i in 0..4 {
                    state.cursor[i] = bounded_text(row, i, 256)?;
                }
                Ok((summaries, reference))
            })?
        else {
            return Ok(false);
        };
        out.extend(summaries);
        references.push(reference);
        count += 1;
    }
    Ok(count < limit)
}
fn finish_resource(state: &mut State, out: &mut Vec<InventoryResourceSummary>) -> Result<()> {
    if let Some(p) = state.pending.take() {
        bump(&mut state.totals.resources)?;
        // Unknown ownership is conservatively retained/shared; it must never
        // be presented as an exclusive object eligible for deletion.
        let shared = p.unverified || !p.projects_complete || p.application || p.projects.len() > 1;
        out.push(InventoryResourceSummary {
            resource: p.resource,
            referenced_by_projects: p.projects.into_iter().collect(),
            referenced_projects_complete: p.projects_complete,
            referenced_by_application: p.application,
            reference_count: p.count,
            shared,
            ownership_coverage_complete: !p.unverified,
            physical_state_verified: false,
        });
    }
    Ok(())
}

#[cfg(test)]
#[path = "inventory_scan_tests.rs"]
mod tests;
