//! Closed desktop simulation metadata sources. Original evidence is historical;
//! only a completed native current inspection can support a fresh transition.
//! Neither path issues Core, provider, repository-write or inference authority.
use super::*;
#[path = "execution_receipts_desktop_selection.rs"]
pub(crate) mod selection;
const ACTIVE: &str = "desktop.active-project.v1";
const CATALOG: &str = "desktop.project-catalog.v1";
const MAX_PROJECTS: usize = 64;
/// Borrowed fixed metadata inputs. This value is not serializable and carries no
/// current proof; the publisher authenticates actual Store state itself.
pub struct NativeDesktopProjectTransition<'a> {
    pub expected: &'a Projection,
    pub command: &'a str,
    pub value: &'a Value,
    pub events: &'a [NewEvent],
    pub lifecycle: &'a ProjectionGuard,
    pub core: Option<&'a ProjectionGuard>,
    pub stopped: &'a std::sync::atomic::AtomicBool,
}

struct Budget {
    started: std::time::Instant,
    bytes: usize,
}
impl Budget {
    fn new() -> Self {
        Self {
            started: std::time::Instant::now(),
            bytes: 0,
        }
    }
    fn charge(&mut self, bytes: usize) -> Result<()> {
        self.bytes = self.bytes.checked_add(bytes).ok_or(Error::InvalidInput)?;
        if self.bytes > 64 * 1024 * 1024 || self.started.elapsed() > Duration::from_secs(5) {
            #[cfg(any(test, feature = "fault-injection"))]
            let _ = std::io::Write::write_fmt(&mut std::io::stderr(), format_args!(
                "project selection receipt budget refused: bytes={} byte_limit_exceeded={} elapsed_micros={}\n",
                self.bytes,
                self.bytes > 64 * 1024 * 1024,
                self.started.elapsed().as_micros()
            ));
            return Err(Error::InvalidInput);
        }
        evidence_read_budget::charge(bytes).map_err(Into::into)
    }
}
fn project(value: &Value) -> Result<(&str, &str)> {
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .ok_or(Error::IntegrityFailed)?;
    let parsed = Uuid::parse_str(id).map_err(|_| Error::IntegrityFailed)?;
    let root = value
        .get("rootPath")
        .and_then(Value::as_str)
        .ok_or(Error::IntegrityFailed)?;
    if parsed.is_nil()
        || parsed.to_string() != id
        || root.len() > 4096
        || !std::path::Path::new(root).is_absolute()
        || !value
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|v| !v.is_empty() && v.len() <= 256)
        || !value
            .get("createdAt")
            .and_then(Value::as_str)
            .is_some_and(|v| v.len() <= 128)
    {
        return Err(Error::IntegrityFailed);
    }
    Ok((id, root))
}
fn attribution(value: &Value) -> Result<InventoryAttribution> {
    let (id, root) = project(value)?;
    let mut hash = Sha256::new();
    hash.update(b"CodeSwitchOS/original-repository-inventory/v1\0");
    hash.update(root.as_bytes());
    Ok(InventoryAttribution {
        ownership: InventoryOwnership::project(id),
        resources: vec![InventoryResource {
            kind: InventoryResourceKind::OriginalRepository,
            identity: hex::encode(hash.finalize()),
            bytes: None,
        }],
    })
}
fn selected(projection: &Projection) -> Result<&Value> {
    let value = &projection.value;
    let project = value
        .pointer("/snapshot/project")
        .ok_or(Error::IntegrityFailed)?;
    self::project(project)?;
    if projection.revision == 0
        || projection.revision > i64::MAX as u64
        || value.pointer("/snapshot/revision").and_then(Value::as_u64) != Some(projection.revision)
        || value
            .pointer("/snapshot/events")
            .and_then(Value::as_array)
            .is_none_or(|v| !v.is_empty())
        || !value
            .get("lastCommandDigest")
            .and_then(Value::as_str)
            .is_some_and(hash)
        || value
            .get("eventWatermark")
            .and_then(Value::as_u64)
            .is_none()
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(project)
}
fn events(projection: &Projection, events: &[EventRecord]) -> Result<()> {
    let (id, _) = project(selected(projection)?)?;
    if events.is_empty() || events.len() > MAX_PAGE_SIZE {
        return Err(Error::IntegrityFailed);
    }
    let mut sequence = None;
    for event in events {
        let next = event
            .payload
            .get("sequence")
            .and_then(Value::as_u64)
            .filter(|v| *v > 0)
            .ok_or(Error::IntegrityFailed)?;
        if event.project_id != id
            || event.kind != "evidence"
            || event.payload.get("simulation") != Some(&Value::Bool(true))
            || event.payload.get("sourceRevision").and_then(Value::as_u64)
                != Some(projection.revision)
            || sequence.is_some_and(|prior: u64| prior.checked_add(1) != Some(next))
        {
            return Err(Error::IntegrityFailed);
        }
        sequence = Some(next);
    }
    if sequence
        != projection
            .value
            .get("eventWatermark")
            .and_then(Value::as_u64)
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
fn original_bounded(
    c: &Connection,
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Option<OriginalRow>> {
    validate_id(command)?;
    charge(512)?;
    let lengths: Option<(usize, usize, usize, usize, usize)> = c.query_row(
        "SELECT length(CAST(projection_key AS BLOB)),length(CAST(request_hash AS BLOB)),length(CAST(result_json AS BLOB)),length(CAST(projection_json AS BLOB)),length(CAST(recorded_at AS BLOB)) FROM commands WHERE command_id=?1",
        [command], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)),
    ).optional()?;
    let Some(lengths) = lengths else {
        if command_evidence_present(c, command, charge)? {
            return Err(Error::IntegrityFailed);
        }
        return Ok(None);
    };
    if lengths.0 > 256
        || lengths.1 > 64
        || lengths.2 > 1024
        || lengths.3 > MAX_COMMIT_BYTES
        || lengths.4 > 128
    {
        return Err(Error::InvalidInput);
    }
    charge(
        lengths.0
            + lengths.1
            + lengths.2
            + lengths.3.checked_mul(4).ok_or(Error::InvalidInput)?
            + lengths.4
            + command.len(),
    )?;
    let result: CommitResult = serde_json::from_str(&c.query_row(
        "SELECT result_json FROM commands WHERE command_id=?1",
        [command],
        |r| bounded(r, 0, 1024),
    )?)?;
    match (result.first_sequence, result.last_sequence) {
        (Some(first), Some(last))
            if first > 0 && last >= first && last - first < MAX_PAGE_SIZE as u64 =>
        {
            let (count, bytes): (u64, usize) = c.query_row("SELECT COUNT(*),COALESCE(SUM(length(CAST(payload_json AS BLOB))+length(CAST(project_id AS BLOB))+length(CAST(kind AS BLOB))+length(CAST(event_id AS BLOB))+length(CAST(recorded_at AS BLOB))),0) FROM events WHERE sequence>=?1 AND sequence<=?2", params![first,last], |r| Ok((r.get(0)?,r.get(1)?)))?;
            if count != last - first + 1 {
                return Err(Error::IntegrityFailed);
            }
            charge(bytes.checked_mul(4).ok_or(Error::InvalidInput)?)?;
        }
        _ => return Err(Error::IntegrityFailed),
    }
    original_charged(c, command, charge)
}
fn inventory_in(
    c: &Connection,
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Option<CommitInventory>> {
    charge(512)?;
    let found: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM data_inventory_commits WHERE command_id=?1) OR EXISTS(SELECT 1 FROM data_inventory_records WHERE origin_command_id=?1)",[command],|r| r.get(0))?;
    if !found {
        return Ok(None);
    }
    let length: usize = c.query_row("SELECT length(CAST(inventory_json AS BLOB)) FROM data_inventory_commits WHERE command_id=?1",[command],|r|r.get(0))?;
    if length > RECORD_BYTES {
        return Err(Error::InvalidInput);
    }
    charge(length.checked_mul(4).ok_or(Error::InvalidInput)?)?;
    let inventory: CommitInventory = serde_json::from_str(&c.query_row(
        "SELECT inventory_json FROM data_inventory_commits WHERE command_id=?1",
        [command],
        |r| bounded(r, 0, RECORD_BYTES),
    )?)?;
    inventory::census_relations::authenticate(
        c,
        InventoryRecordKind::Command,
        command,
        command,
        charge,
    )?;
    Ok(Some(inventory))
}
fn primary(
    c: &Connection,
    key: &[u8; 32],
    original: &OriginalRow,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<CommandEvidence> {
    if original.key != ACTIVE {
        return Err(Error::IdempotencyConflict);
    }
    let result: CommitResult = serde_json::from_str(&original.result_json)?;
    let projection = Projection {
        revision: result.revision,
        value: serde_json::from_str(&original.projection_json)?,
    };
    let saved_events: Vec<_> = original.events.iter().map(|(v, _)| v.clone()).collect();
    events(&projection, &saved_events)?;
    original_companion::authenticate_primary(
        c,
        key,
        ACTIVE,
        &original.command,
        &projection,
        charge,
    )?;
    if let Some(inventory) = inventory_in(c, &original.command, charge)? {
        let expected = attribution(selected(&projection)?)?;
        if inventory.primary != expected
            || inventory.command != expected
            || inventory.events != vec![expected; saved_events.len()]
        {
            return Err(Error::IntegrityFailed);
        }
        for event in &saved_events {
            inventory::census_relations::authenticate(
                c,
                InventoryRecordKind::Event,
                &event.sequence.to_string(),
                &original.command,
                charge,
            )?;
        }
    } else {
        // Genuine legacy Coordinator writes had no companions, guards or inventory.
        // A new inventoried fingerprint cannot fall back here after all public
        // inventory rows have been removed.
        let new_events: Vec<_> = saved_events
            .iter()
            .map(|v| NewEvent::new(&v.project_id, &v.kind, v.payload.clone()))
            .collect();
        let prepared = PreparedCommit::new(
            ACTIVE,
            result.revision - 1,
            &original.command,
            &projection.value,
            &new_events,
            &[],
            &[],
            None,
            0,
        )?;
        if prepared.namespace_fingerprint() != original.fingerprint {
            return Err(Error::IntegrityFailed);
        }
    }
    charge(0)?;
    Ok(CommandEvidence {
        projection: projection.value,
        result,
        events: saved_events,
    })
}
/// Extra domain validation for the closed selected current namespace. The
/// generic native scanner still establishes complete protected latestness.
pub(crate) fn authenticate_selected(
    c: &Connection,
    key: &[u8; 32],
    projection: &Projection,
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    let project = selected(projection)?;
    let expected = attribution(project)?;
    let original = original_bounded(c, command, charge)?.ok_or(Error::IntegrityFailed)?;
    let inventory =
        inventory_in(c, command, charge)?.ok_or(Error::RequestClaimArchiveUnavailable)?;
    if original.key == ACTIVE {
        let evidence = primary(c, key, &original, charge)?;
        if evidence.result.revision != projection.revision
            || evidence.projection != projection.value
        {
            return Err(Error::IntegrityFailed);
        }
    } else if original.key == CATALOG {
        let result: CommitResult = serde_json::from_str(&original.result_json)?;
        let catalog: Value = serde_json::from_str(&original.projection_json)?;
        let (id, _) = self::project(project)?;
        if catalog.get("revision").and_then(Value::as_u64) != Some(result.revision)
            || catalog.get("commandId").and_then(Value::as_str) != Some(command)
            || catalog.get("requestDigest") != projection.value.get("lastCommandDigest")
            || catalog
                .pointer("/receipt/projectId")
                .and_then(Value::as_str)
                != Some(id)
            || catalog
                .pointer("/receipt/projectRevision")
                .and_then(Value::as_u64)
                != Some(projection.revision)
            || catalog
                .pointer("/receipt/catalogRevision")
                .and_then(Value::as_u64)
                != Some(result.revision)
            || catalog
                .pointer("/receipt/commandId")
                .and_then(Value::as_str)
                != Some(command)
            || catalog.pointer("/receipt/duplicate") != Some(&Value::Bool(false))
            || catalog.pointer("/receipt/executionAvailable") != Some(&Value::Bool(false))
            || catalog.get("projects").and_then(|v| v.get(id)) != Some(project)
            || original.events.len() != 1
        {
            return Err(Error::IntegrityFailed);
        }
        let event = &original.events[0].0;
        if event.project_id != "application:projects"
            || event.kind != "localProjectSelected"
            || Some(&event.payload) != catalog.get("receipt")
        {
            return Err(Error::IntegrityFailed);
        }
        let mut projects = BTreeSet::new();
        let mut resources = BTreeMap::new();
        for family in ["projects", "removedProjects"] {
            let Some(values) = catalog.get(family) else {
                if family == "removedProjects" {
                    continue;
                }
                return Err(Error::IntegrityFailed);
            };
            let values = values.as_object().ok_or(Error::IntegrityFailed)?;
            if values.len() > MAX_PROJECTS {
                return Err(Error::IntegrityFailed);
            }
            for (id, value) in values {
                let item = attribution(value)?;
                if item.ownership.projects != [id.clone()]
                    || !projects.insert(id.clone())
                    || projects.len() > MAX_PROJECTS
                {
                    return Err(Error::IntegrityFailed);
                }
                for resource in item.resources {
                    resources.insert(resource.identity.clone(), resource);
                }
            }
        }
        let catalog_attribution = InventoryAttribution {
            ownership: InventoryOwnership {
                application: true,
                projects: projects.into_iter().collect(),
            },
            resources: resources.into_values().collect(),
        };
        if inventory.primary != catalog_attribution
            || inventory.command != catalog_attribution
            || inventory.companions.get(ACTIVE) != Some(&expected)
            || inventory.events != [expected]
        {
            return Err(Error::IntegrityFailed);
        }
        original_companion::authenticate_primary(
            c,
            key,
            CATALOG,
            command,
            &Projection {
                revision: result.revision,
                value: catalog,
            },
            charge,
        )?;
        original_companion::authenticate(c, key, CATALOG, command, ACTIVE, projection, charge)?;
        inventory::census_relations::authenticate(
            c,
            InventoryRecordKind::Event,
            &event.sequence.to_string(),
            command,
            charge,
        )?;
    } else {
        return Err(Error::IntegrityFailed);
    }
    charge(0)
}
impl Store {
    /// Exact historical response only. No currentness, ownership retrofit or new
    /// metadata transition follows from the presence of this original.
    pub fn read_native_desktop_project_original(
        &self,
        command: &str,
    ) -> Result<Option<CommandEvidence>> {
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = Budget::new();
        let evidence = original_bounded(&tx, command, &mut |n| budget.charge(n))?
            .map(|original| primary(&tx, &self.key, &original, &mut |n| budget.charge(n)))
            .transpose()?;
        budget.charge(0)?;
        tx.commit()?;
        Ok(evidence)
    }
    pub fn read_native_desktop_project_current_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
    ) -> Result<Projection> {
        self.validate_dispatch_guard(gate)?;
        let mut c = self.lock()?;
        let before = crate::namespace_initialization::stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = Budget::new();
        let current = self.require_native_namespace_current_in(
            &tx,
            NativeNamespaceSelection::DesktopActiveProject,
            &mut |n| budget.charge(n),
        )?;
        budget.charge(0)?;
        tx.commit()?;
        if crate::namespace_initialization::stamp(&c)? != before {
            return Err(Error::IntegrityFailed);
        }
        self.validate_dispatch_guard(gate)?;
        Ok(current)
    }
    /// Fixed small page for native simulation display. Charge borrowed SQL
    /// text before Value/String allocation; the caller retains one allowance
    /// and EvidenceReadBudget across the complete hydration, not per page.
    pub fn replay_native_desktop_project_evidence_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        project: &str,
        after: u64,
        through: u64,
        remaining: &mut usize,
    ) -> Result<Vec<EventRecord>> {
        self.validate_dispatch_guard(gate)?;
        if Uuid::parse_str(project)
            .ok()
            .is_none_or(|id| id.is_nil() || id.to_string() != project)
            || after > i64::MAX as u64
            || through > i64::MAX as u64
            || *remaining > 2 * 1024 * 1024
        {
            return Err(Error::InvalidInput);
        }
        *remaining = remaining.checked_sub(4096).ok_or(Error::InvalidInput)?;
        let c = self.lock()?;
        let mut statement = c.prepare("SELECT sequence,event_id,project_id,kind,payload_json,recorded_at FROM events WHERE project_id=?1 AND kind='evidence' AND sequence>?2 AND json_type(payload_json,'$.sequence')='integer' AND json_extract(payload_json,'$.sequence')<=?3 ORDER BY sequence LIMIT 8")?;
        let mut rows = statement.query(params![project, after, through])?;
        let mut result = Vec::with_capacity(8);
        while let Some(row) = rows.next()? {
            let mut bytes = 512usize;
            for column in 1..=5 {
                let value = row
                    .get_ref(column)?
                    .as_str()
                    .map_err(|_| Error::IntegrityFailed)?;
                let factor = if column == 4 { 32 } else { 2 };
                bytes = bytes
                    .checked_add(value.len().checked_mul(factor).ok_or(Error::InvalidInput)?)
                    .ok_or(Error::InvalidInput)?;
            }
            *remaining = remaining.checked_sub(bytes).ok_or(Error::InvalidInput)?;
            result.push(event_row(row)?);
        }
        self.validate_dispatch_guard(gate)?;
        Ok(result)
    }
    /// Closed metadata publisher. Duplicate recovery precedes all positive
    /// requirements; fresh scope/currentness is rechecked inside this same
    /// Immediate transaction. This method never scans or creates a current proof.
    pub fn commit_native_desktop_project_transition_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        input: NativeDesktopProjectTransition<'_>,
    ) -> Result<CommitResult> {
        let NativeDesktopProjectTransition {
            expected,
            command,
            value,
            events,
            lifecycle,
            core,
            stopped,
        } = input;
        self.validate_dispatch_guard(gate)?;
        let project = selected(expected)?;
        let (id, _) = self::project(project)?;
        let revision = expected
            .revision
            .checked_add(1)
            .ok_or(Error::InvalidInput)?;
        let next = Projection {
            revision,
            value: value.clone(),
        };
        if selected(&next)? != project || lifecycle.key != format!("project.lifecycle.v1.{id}") {
            return Err(Error::InvalidInput);
        }
        let saved_events: Vec<_> = events
            .iter()
            .enumerate()
            .map(|(i, v)| EventRecord {
                sequence: i as u64 + 1,
                id: String::new(),
                project_id: v.project_id.clone(),
                kind: v.kind.clone(),
                payload: v.payload.clone(),
                recorded_at: String::new(),
            })
            .collect();
        self::events(&next, &saved_events)?;
        let old_watermark = expected
            .value
            .get("eventWatermark")
            .and_then(Value::as_u64)
            .ok_or(Error::IntegrityFailed)?;
        if next.value.get("eventWatermark").and_then(Value::as_u64)
            != old_watermark
                .checked_add(u64::try_from(events.len()).map_err(|_| Error::InvalidInput)?)
        {
            return Err(Error::InvalidInput);
        }
        let attribution = attribution(project)?;
        let inventory = CommitInventory {
            primary: attribution.clone(),
            command: attribution.clone(),
            companions: BTreeMap::new(),
            events: vec![attribution; events.len()],
        };
        let mut guards = vec![lifecycle.clone()];
        if let Some(core) = core {
            if core.key != "execution.authority.v1" || core.expected_revision == 0 {
                return Err(Error::InvalidInput);
            }
            guards.push(core.clone());
        }
        let prepared = PreparedCommit::new(
            ACTIVE,
            expected.revision,
            command,
            value,
            events,
            &[],
            &guards,
            Some(&inventory),
            0,
        )?;
        let mut c = self.lock()?;
        let before = crate::namespace_initialization::stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM commands WHERE command_id=?1)",
            [command],
            |r| r.get::<_, bool>(0),
        )? {
            let result = prepared.apply(&tx, &self.key, &mut |_| Ok(()))?;
            if !result.duplicate {
                return Err(Error::IntegrityFailed);
            }
            return Ok(result);
        }
        let mut budget = Budget::new();
        let current = self.require_native_namespace_current_in(
            &tx,
            NativeNamespaceSelection::DesktopActiveProject,
            &mut |n| budget.charge(n),
        )?;
        if current != *expected {
            return Err(Error::IntegrityFailed);
        }
        // This is the existing project lifecycle contract, evaluated under the
        // fixed publication transaction as well as the caller's held gate.
        match inventory::authenticated_latest_projection_in(&tx, &lifecycle.key)? {
            None if lifecycle.expected_revision == 0 => {}
            Some(proof)
                if proof.result.revision == lifecycle.expected_revision
                    && proof.ownership == InventoryOwnership::project(id)
                    && proof
                        .projection
                        .get("schema_version")
                        .and_then(Value::as_u64)
                        == Some(1)
                    && proof.projection.get("project_id").and_then(Value::as_str) == Some(id)
                    && proof
                        .projection
                        .get("generation")
                        .and_then(Value::as_u64)
                        .is_some_and(|v| v > 0)
                    && proof.projection.as_object().is_some_and(|v| v.len() == 4)
                    && proof.projection.get("state").and_then(Value::as_str) == Some("active") => {}
            _ => return Err(Error::IntegrityFailed),
        }
        budget.charge(0)?;
        // Independent negative control is checked after waiting for Store and
        // authenticating the actual sources, at the fixed fresh effect boundary.
        if stopped.load(std::sync::atomic::Ordering::Acquire) {
            return Err(Error::InvalidInput);
        }
        let result = prepared.apply(&tx, &self.key, &mut |_| Ok(()))?;
        if result.duplicate {
            return Err(Error::IntegrityFailed);
        }
        tx.commit()?;
        self.advance_namespace_cache_after_native_commit(&c, before, command);
        Ok(result)
    }
}
#[cfg(test)]
#[path = "execution_receipts_desktop_project_tests.rs"]
mod tests;
