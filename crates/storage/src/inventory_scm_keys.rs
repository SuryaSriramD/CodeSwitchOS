//! Fixed SCM retained-family census. Authenticated history is not current native
//! ownership, a release verdict, or complete application quiescence.
use super::*;
const PREFIX: &str = "source.control.operation.v1.";
const END: &str = "source.control.operation.v1/";
const COMMAND_PREFIX: &str = "scm:";
const COMMAND_END: &str = "scm;";
const KINDS: [&str; 3] = [
    "sourceControlOperation",
    "sourceControlRejected",
    "sourceControlReconciliation",
];
const SOURCES: [&str; 3] = [
    "SELECT command_id FROM commands WHERE command_id>=?1 AND command_id<?2 AND command_id>=?3 ORDER BY command_id LIMIT 1",
    "SELECT record_id FROM data_inventory_records WHERE record_kind='command' AND record_id>=?1 AND record_id<?2 AND record_id>=?3 ORDER BY record_id LIMIT 1",
    "SELECT command_id FROM data_inventory_commits WHERE command_id>=?1 AND command_id<?2 AND command_id>=?3 ORDER BY command_id LIMIT 1",
];

pub struct ScmOperationEvidence {
    key: String,
    original: NativeCommandEvidence,
    latest: NativeLatestEvidence,
    records: Vec<CapturedNativeCommand>,
    retained_family_complete: bool,
    state: Value,
}
impl ScmOperationEvidence {
    pub fn key(&self) -> &str {
        &self.key
    }
    pub fn original(&self) -> &NativeCommandEvidence {
        &self.original
    }
    pub fn latest(&self) -> &NativeLatestEvidence {
        &self.latest
    }
    /// Partial authenticated facts remain readable, but never establish complete
    /// history unless retained_family_complete is true.
    pub fn records(&self) -> &[CapturedNativeCommand] {
        &self.records
    }
    pub fn retained_family_complete(&self) -> bool {
        self.retained_family_complete
    }
    fn binding(&self) -> Value {
        let latest = match &self.latest {
            NativeLatestEvidence::Authenticated(v) => {
                serde_json::json!([v.command_id, v.projection, v.result, v.ownership])
            }
            NativeLatestEvidence::Unproven => Value::Null,
        };
        serde_json::json!([
            self.key,
            evidence::command_binding(&self.original),
            latest,
            self.retained_family_complete,
            self.state,
            self.records
                .iter()
                .map(|record| serde_json::json!([
                    record.command_id(),
                    record.proof().projection,
                    record.proof().result,
                    record.proof().ownership,
                    record.projection_ownership(),
                    record.events()
                ]))
                .collect::<Vec<_>>()
        ])
    }
}
/// Original Store observation, never reconstructible from serialized flags.
/// Native domain code must validate every exact record/event and current Core.
pub struct ScmOperationKeyObservation {
    instance: Uuid,
    keys: Vec<String>,
    entries: Vec<ScmOperationEvidence>,
    events: Vec<CapturedNativeEvent>,
    event_coverage_complete: bool,
    execution_projection: Option<Projection>,
    state: Value,
    seal: Vec<u8>,
}
impl ScmOperationKeyObservation {
    pub fn keys(&self) -> &[String] {
        &self.keys
    }
    pub fn entries(&self) -> &[ScmOperationEvidence] {
        &self.entries
    }
    pub fn events(&self) -> &[CapturedNativeEvent] {
        &self.events
    }
    /// False is an explicit census blocker, never an empty event domain.
    pub fn event_coverage_complete(&self) -> bool {
        self.event_coverage_complete
    }
    /// Raw consistency bytes only; not a globally-latest companion proof.
    pub fn execution_projection(&self) -> Option<&Projection> {
        self.execution_projection.as_ref()
    }
    fn mac(&self, key: &[u8; 32]) -> Result<Hmac<Sha256>> {
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
        mac.update(b"CodeSwitchOS/scm-operation-key-observation/v1\0");
        mac.update(&serde_json::to_vec(&(
            self.instance,
            &self.keys,
            &self.events,
            self.event_coverage_complete,
            &self.execution_projection,
            &self.state,
        ))?);
        for entry in &self.entries {
            mac.update(&serde_json::to_vec(&entry.binding())?);
        }
        Ok(mac)
    }
}
fn uuid(value: &str) -> Option<Uuid> {
    Uuid::parse_str(value)
        .ok()
        .filter(|id| !id.is_nil() && id.to_string() == value)
}
fn insert(known: &mut BTreeSet<String>, name: String) -> Result<()> {
    known.insert(name);
    if known.len() > MAX_WRITERS {
        return Err(Error::InvalidInput);
    }
    Ok(())
}
fn unknown(value: &str) -> String {
    format!(
        "{PREFIX}unrecognized.{}",
        hex::encode(Sha256::digest(value.as_bytes()))
    )
}
fn primary_keys(c: &Connection, budget: &mut ReadBudget) -> Result<BTreeSet<String>> {
    let mut known = BTreeSet::new();
    let mut after = String::new();
    loop {
        budget.check()?;
        let mut next: Option<String> = None;
        for sql in KEY_QUERIES {
            let candidate = c
                .query_row(sql, params![PREFIX, END, &after], |r| {
                    bounded_text(r, 0, 256)
                })
                .optional()?;
            match candidate {
                Some(candidate) if next.as_ref().is_none_or(|v| candidate < *v) => {
                    next = Some(candidate)
                }
                _ => {}
            }
        }
        let Some(next) = next else { break };
        if next <= after || !next.starts_with(PREFIX) {
            return Err(Error::IntegrityFailed);
        }
        budget.add(next.len())?;
        after = next.clone();
        insert(&mut known, next)?;
    }
    Ok(known)
}
fn retained(
    c: &Connection,
    known: &mut BTreeSet<String>,
    budget: &mut ReadBudget,
) -> Result<Vec<Value>> {
    let mut anchors = Vec::new();
    for (source, sql) in SOURCES.iter().enumerate() {
        let exclusive = sql.replace(">=?3", ">?3");
        let reverse = sql
            .replace("ORDER BY record_id LIMIT", "ORDER BY record_id DESC LIMIT")
            .replace(
                "ORDER BY command_id LIMIT",
                "ORDER BY command_id DESC LIMIT",
            );
        let mut after = COMMAND_PREFIX.to_owned();
        let mut inclusive = true;
        loop {
            budget.check()?;
            let next = c
                .query_row(
                    if inclusive { sql } else { &exclusive },
                    params![COMMAND_PREFIX, COMMAND_END, &after],
                    |r| bounded_text(r, 0, 256),
                )
                .optional()?;
            let Some(id) = next else { break };
            let group = id
                .strip_prefix(COMMAND_PREFIX)
                .and_then(|tail| {
                    Some((
                        uuid(tail.get(..36)?)?,
                        tail.as_bytes().get(36) == Some(&b':'),
                    ))
                })
                .filter(|v| v.1)
                .map(|v| v.0);
            let (name, last, next, inclusive_next) = if let Some(run) = group {
                let start = format!("{COMMAND_PREFIX}{run}:");
                let end = format!("{COMMAND_PREFIX}{run};");
                let last = c.query_row(&reverse, params![&start, &end, &start], |r| {
                    bounded_text(r, 0, 256)
                })?;
                (format!("{PREFIX}{run}"), last, end, true)
            } else {
                (unknown(&id), id.clone(), id.clone(), false)
            };
            insert(known, name.clone())?;
            budget.add(id.len() + last.len() + name.len())?;
            anchors.push(serde_json::json!([
                source,
                name,
                command_state(c, Some(&id), budget)?,
                if last == id {
                    Value::Null
                } else {
                    command_state(c, Some(&last), budget)?
                }
            ]));
            after = next;
            inclusive = inclusive_next;
        }
    }
    Ok(anchors)
}
fn proven<T>(value: Result<T>) -> Result<Option<T>> {
    match value {
        Ok(v) => Ok(Some(v)),
        Err(Error::IntegrityFailed | Error::IdempotencyConflict) => Ok(None),
        Err(e) => Err(e),
    }
}
struct FamilyObservation {
    complete: bool,
    records: Vec<CapturedNativeCommand>,
    state: Value,
}
fn family(
    c: &Connection,
    name: &str,
    run: Uuid,
    latest: Option<&AuthenticatedLatestProjection>,
    budget: &mut ReadBudget,
) -> Result<FamilyObservation> {
    let start = format!("{COMMAND_PREFIX}{run}:");
    let end = format!("{COMMAND_PREFIX}{run};");
    let mut after = start.clone();
    let mut inclusive = true;
    let mut states = Vec::new();
    let mut records = Vec::new();
    let mut revisions = BTreeSet::new();
    let mut complete = latest.is_some();
    loop {
        budget.check()?;
        let mut next: Option<String> = None;
        for sql in SOURCES {
            let exclusive = sql.replace(">=?3", ">?3");
            let value = c
                .query_row(
                    if inclusive { sql } else { &exclusive },
                    params![&start, &end, &after],
                    |r| bounded_text(r, 0, 256),
                )
                .optional()?;
            match value {
                Some(value) if next.as_ref().is_none_or(|v| value < *v) => next = Some(value),
                _ => {}
            }
        }
        let Some(id) = next else { break };
        if states.len() == MAX_WRITERS {
            complete = false;
            break;
        }
        let revision = id.strip_prefix(&start).and_then(|s| {
            s.parse::<u64>()
                .ok()
                .filter(|n| *n > 0 && *n <= i64::MAX as u64 && n.to_string() == s)
        });
        let captured = evidence::command(c, name, &id, budget)?;
        match captured {
            NativeCommandEvidence::Authenticated(command) => {
                let valid = revision.is_some_and(|r| {
                    command.proof().result.revision == r
                        && latest.is_some_and(|v| {
                            r <= v.result.revision && command.proof().ownership == v.ownership
                        })
                });
                complete &= valid
                    && command.projection_ownership() == &command.proof().ownership
                    && command.events().iter().all(|event| {
                        event.schema_version() == 1
                            && event.ownership() == Some(&command.proof().ownership)
                    });
                if let Some(revision) = revision {
                    revisions.insert(revision);
                }
                records.push(command);
            }
            NativeCommandEvidence::Unproven => complete = false,
        }
        states.push(command_state(c, Some(&id), budget)?);
        after = id;
        inclusive = false;
    }
    // Also inspect every surviving primary command, including IDs outside the
    // native canonical family. A wrong-name/duplicate interior cannot disappear.
    let ids=c.prepare("SELECT command_id FROM commands INDEXED BY commands_projection_revision WHERE projection_key=?1 ORDER BY CAST(json_extract(result_json,'$.revision') AS INTEGER),command_id LIMIT ?2")?.query_map(params![name,MAX_WRITERS+1],|r|bounded_text(r,0,256))?.collect::<std::result::Result<Vec<_>,_>>()?;
    complete &= ids.len() <= MAX_WRITERS;
    let expected: BTreeSet<_> = records.iter().map(|r| r.command_id()).collect();
    complete &= ids.iter().all(|id| expected.contains(id.as_str())) && ids.len() == revisions.len();
    for id in &ids {
        budget.add(id.len())?;
    }
    if let Some(latest) = latest {
        complete &= latest.result.revision <= MAX_WRITERS as u64
            && latest.command_id == format!("{COMMAND_PREFIX}{run}:{}", latest.result.revision)
            && revisions.len() as u64 == latest.result.revision
            && revisions.iter().copied().eq(1..=latest.result.revision);
    }
    records.sort_by_key(|record| record.proof().result.revision);
    Ok(FamilyObservation {
        complete,
        records,
        state: serde_json::json!([complete, states, ids]),
    })
}
fn entry(c: &Connection, name: &str, budget: &mut ReadBudget) -> Result<ScmOperationEvidence> {
    let run = name.strip_prefix(PREFIX).and_then(uuid);
    let projection = record_hash(c, InventoryRecordKind::Projection, name, budget)?;
    let inventory = inventory_row(c, "projection", name, budget)?;
    let origin = command_state(c, inventory.as_ref().map(|v| v.2.as_str()), budget)?;
    let mut latest = proven(authenticated_latest_projection_in(c, name))?.flatten();
    let (original, complete, records, family_state) = if let Some(run) = run {
        let original = evidence::command(c, name, &format!("{COMMAND_PREFIX}{run}:1"), budget)?;
        let family = family(c, name, run, latest.as_ref(), budget)?;
        (original, family.complete, family.records, family.state)
    } else {
        (
            NativeCommandEvidence::Unproven,
            false,
            Vec::new(),
            Value::Null,
        )
    };
    if !complete {
        latest = None;
    }
    if let Some(v) = &latest {
        budget.add(
            serde_json::to_vec(&(&v.command_id, &v.projection, &v.result, &v.ownership))?.len(),
        )?;
    }
    Ok(ScmOperationEvidence {
        key: name.into(),
        original,
        latest: latest.map_or(
            NativeLatestEvidence::Unproven,
            NativeLatestEvidence::Authenticated,
        ),
        records,
        retained_family_complete: complete,
        state: serde_json::json!([projection, inventory, origin, family_state]),
    })
}
struct EventObservation {
    events: Vec<CapturedNativeEvent>,
    complete: bool,
    state: Value,
}
fn events(
    c: &Connection,
    known: &mut BTreeSet<String>,
    budget: &mut ReadBudget,
) -> Result<EventObservation> {
    crate::verify_event_kind_index(c)?;
    let mut rows = Vec::new();
    for kind in KINDS {
        budget.check()?;
        let remaining = MAX_WRITERS + 1 - rows.len();
        if remaining == 0 {
            break;
        }
        let selected = c.prepare("SELECT sequence,kind FROM events INDEXED BY events_kind_sequence WHERE kind=?1 ORDER BY sequence LIMIT ?2")?
            .query_map(params![kind,remaining],|row|Ok((row.get::<_,u64>(0)?,bounded_text(row,1,256)?)))?
            .collect::<std::result::Result<Vec<_>,_>>()?;
        rows.extend(selected);
    }
    rows.sort_by_key(|row| row.0);
    let complete = rows.len() <= MAX_WRITERS;
    let mut captured = Vec::new();
    for (sequence, kind) in rows.iter().take(MAX_WRITERS) {
        budget.add(kind.len() + 8)?;
        if KINDS.contains(&kind.as_str()) {
            let event =
                evidence::event(c, *sequence, None, budget)?.ok_or(Error::IntegrityFailed)?;
            let name = event
                .event()
                .payload
                .get("requestId")
                .and_then(Value::as_str)
                .and_then(uuid)
                .map_or_else(
                    || unknown(&format!("event:{sequence}")),
                    |id| format!("{PREFIX}{id}"),
                );
            insert(known, name)?;
            captured.push(event);
        }
    }
    Ok(EventObservation {
        events: captured,
        complete,
        state: serde_json::json!(rows),
    })
}
fn observe(c: &Connection, key: &[u8; 32], instance: Uuid) -> Result<ScmOperationKeyObservation> {
    let mut budget = ReadBudget::new();
    let mut known = primary_keys(c, &mut budget)?;
    let anchors = retained(c, &mut known, &mut budget)?;
    let observed_events = events(c, &mut known, &mut budget)?;
    let keys = known.into_iter().collect::<Vec<_>>();
    let mut entries = Vec::with_capacity(keys.len());
    for name in &keys {
        entries.push(entry(c, name, &mut budget)?);
    }
    let (execution_projection, execution_state) = evidence::execution(c, &mut budget)?;
    budget.check()?;
    let mut value = ScmOperationKeyObservation {
        instance,
        keys,
        entries,
        events: observed_events.events,
        event_coverage_complete: observed_events.complete,
        execution_projection,
        state: serde_json::json!([anchors, observed_events.state, execution_state]),
        seal: Vec::new(),
    };
    value.seal = value.mac(key)?.finalize().into_bytes().to_vec();
    Ok(value)
}
impl Store {
    pub fn observe_scm_operation_keys(
        &self,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<ScmOperationKeyObservation> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let result = observe(&tx, &self.key, self.archive_instance)?;
        tx.commit()?;
        Ok(result)
    }
    /// Rechecks the exact captured sources in one snapshot under the same Store
    /// exclusion. Success grants neither settled ownership nor all-domain census.
    pub fn validate_scm_operation_keys(
        &self,
        dispatch: &DispatchGuard<'_>,
        observation: &ScmOperationKeyObservation,
    ) -> Result<()> {
        self.dispatch_gate.validate(dispatch)?;
        if observation.instance != self.archive_instance {
            return Err(Error::IntegrityFailed);
        }
        observation
            .mac(&self.key)?
            .verify_slice(&observation.seal)
            .map_err(|_| Error::IntegrityFailed)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        if observe(&tx, &self.key, self.archive_instance)?.seal != observation.seal {
            return Err(Error::IntegrityFailed);
        }
        tx.commit()?;
        Ok(())
    }
}
#[cfg(test)]
#[path = "inventory_scm_keys_tests.rs"]
mod tests;
