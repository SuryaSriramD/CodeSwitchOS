//! Fixed retained ordinary-send families, including bodyless named originals.
//! This is a read capsule, never freshness, settlement, or an all-writer proof.
//! Unnamed orphan inventory needs the independent all-original continuity gate.
use super::*;
const SEND_PRIMARY: &str = "ordinary.chat.send-start.v1.";
const SEND_COMMAND: &str = "ordinary-chat-send-start:v1:";
const SEND_EVENTS: [&str; 5] = [
    "ordinarySendOriginRetainedV1",
    "ordinarySendWriterReservationClaimedV1",
    "ordinarySendRunRegistrationClaimedV1",
    "ordinarySendArchivePublicationClaimedV1",
    "ordinarySendProviderStartupClaimedV1",
];
const MAX_STARTS: usize = 4096;
const MAX_STAGES: usize = 5;
const MAX_ROWS: usize = MAX_STARTS * MAX_STAGES;
const COMMAND_QUERIES: [&str; 3] = [
    "SELECT command_id FROM commands WHERE command_id>=?1 AND command_id<?2 AND command_id>?3 ORDER BY command_id LIMIT 1",
    "SELECT record_id FROM data_inventory_records WHERE record_kind='command' AND record_id>=?1 AND record_id<?2 AND record_id>?3 ORDER BY record_id LIMIT 1",
    "SELECT command_id FROM data_inventory_commits WHERE command_id>=?1 AND command_id<?2 AND command_id>?3 ORDER BY command_id LIMIT 1",
];

pub struct OrdinarySendStartFamily {
    key: String,
    latest: Option<AuthenticatedLatestProjection>,
    commands: Vec<CapturedNativeCommand>,
    complete: bool,
    state: Value,
}
impl OrdinarySendStartFamily {
    pub fn key(&self) -> &str {
        &self.key
    }
    pub fn latest(&self) -> Option<&AuthenticatedLatestProjection> {
        self.latest.as_ref()
    }
    pub fn commands(&self) -> &[CapturedNativeCommand] {
        &self.commands
    }
    pub fn retained_family_complete(&self) -> bool {
        self.complete
    }
    fn binding(&self) -> Value {
        serde_json::json!([
            self.key,
            self.complete,
            self.latest.as_ref().map(|v| serde_json::json!([
                v.command_id,
                v.projection,
                v.result,
                v.ownership
            ])),
            self.commands
                .iter()
                .map(|v| serde_json::json!([
                    v.command_id(),
                    v.proof().projection,
                    v.proof().result,
                    v.proof().ownership,
                    v.projection_ownership(),
                    v.events()
                ]))
                .collect::<Vec<_>>(),
            self.state
        ])
    }
}
/// One consistent, bounded, Store-instance-bound snapshot. No Clone/Serde or
/// caller-selected namespace. A complete family is not a released native owner.
pub struct OrdinarySendStartObservation {
    instance: Uuid,
    families: Vec<OrdinarySendStartFamily>,
    events: Vec<CapturedNativeEvent>,
    retained: Value,
    seal: Vec<u8>,
}
impl OrdinarySendStartObservation {
    pub fn families(&self) -> &[OrdinarySendStartFamily] {
        &self.families
    }
    pub fn events(&self) -> &[CapturedNativeEvent] {
        &self.events
    }
    fn mac(&self, key: &[u8; 32]) -> Result<Hmac<Sha256>> {
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
        mac.update(b"CodeSwitchOS/ordinary-send-start-observation/v1\0");
        mac.update(&serde_json::to_vec(&(
            self.instance,
            &self.events,
            &self.retained,
        ))?);
        for family in &self.families {
            mac.update(&serde_json::to_vec(&family.binding())?);
        }
        Ok(mac)
    }
}
fn uuid(value: &str) -> Option<Uuid> {
    Uuid::parse_str(value)
        .ok()
        .filter(|id| !id.is_nil() && id.to_string() == value)
}
fn end(prefix: &str) -> String {
    let mut v = prefix.as_bytes().to_vec();
    *v.last_mut().expect("fixed nonempty ASCII prefix") += 1;
    String::from_utf8(v).expect("fixed ASCII prefix")
}
fn command_key(id: &str) -> Option<String> {
    let tail = id.strip_prefix(SEND_COMMAND)?;
    let request = uuid(tail.get(..36)?)?;
    (tail.as_bytes().get(36) == Some(&b':')).then(|| format!("{SEND_PRIMARY}{request}"))
}
fn stream_key(stream: &str) -> Option<String> {
    stream
        .strip_prefix(SEND_COMMAND)
        .and_then(uuid)
        .map(|id| format!("{SEND_PRIMARY}{id}"))
}
fn unknown(value: &str) -> String {
    format!(
        "{SEND_PRIMARY}unrecognized.{}",
        hex::encode(Sha256::digest(value.as_bytes()))
    )
}
fn insert(keys: &mut BTreeSet<String>, key: String) -> Result<()> {
    keys.insert(key);
    if keys.len() > MAX_STARTS {
        return Err(Error::InvalidInput);
    }
    Ok(())
}
fn next(c: &Connection, queries: &[&str], prefix: &str, after: &str) -> Result<Option<String>> {
    let mut result = None;
    for query in queries {
        let candidate = c
            .query_row(query, params![prefix, end(prefix), after], |r| {
                bounded_text(r, 0, 256)
            })
            .optional()?;
        if let Some(candidate) = candidate {
            if result.as_ref().is_none_or(|prior| candidate < *prior) {
                result = Some(candidate);
            }
        }
    }
    Ok(result)
}
struct Discovery {
    keys: BTreeSet<String>,
    commands: BTreeMap<String, BTreeSet<String>>,
    retained: Value,
}
fn discover(c: &Connection, budget: &mut ReadBudget) -> Result<Discovery> {
    let mut keys = BTreeSet::new();
    let mut after = String::new();
    while let Some(name) = next(c, &KEY_QUERIES, SEND_PRIMARY, &after)? {
        budget.add(name.len())?;
        after = name.clone();
        insert(&mut keys, name)?;
    }
    let mut commands = BTreeMap::<String, BTreeSet<String>>::new();
    let mut retained = Vec::new();
    after.clear();
    while let Some(id) = next(c, &COMMAND_QUERIES, SEND_COMMAND, &after)? {
        if retained.len() == MAX_ROWS {
            return Err(Error::InvalidInput);
        }
        budget.add(id.len())?;
        let name = command_key(&id).unwrap_or_else(|| unknown(&id));
        insert(&mut keys, name.clone())?;
        commands.entry(name).or_default().insert(id.clone());
        retained.push(command_state(c, Some(&id), budget)?);
        after = id;
    }
    Ok(Discovery {
        keys,
        commands,
        retained: serde_json::json!(retained),
    })
}
fn capture_events(
    c: &Connection,
    keys: &mut BTreeSet<String>,
    budget: &mut ReadBudget,
) -> Result<Vec<CapturedNativeEvent>> {
    crate::verify_event_kind_index(c)?;
    let mut sequences = BTreeSet::new();
    // Stream catches unknown event kinds; the fixed kind index catches orphan
    // native events moved to a foreign/malformed stream. Neither is filtered out.
    let rows=c.prepare("SELECT sequence FROM events INDEXED BY events_project_sequence WHERE project_id>=?1 AND project_id<?2 ORDER BY project_id,sequence LIMIT ?3")?
        .query_map(params![SEND_COMMAND,end(SEND_COMMAND),MAX_ROWS+1],|r|r.get::<_,u64>(0))?
        .collect::<std::result::Result<Vec<_>,_>>()?;
    sequences.extend(rows);
    for kind in SEND_EVENTS {
        budget.check()?;
        let rows=c.prepare("SELECT sequence FROM events INDEXED BY events_kind_sequence WHERE kind=?1 ORDER BY sequence LIMIT ?2")?
            .query_map(params![kind,MAX_ROWS+1],|r|r.get::<_,u64>(0))?
            .collect::<std::result::Result<Vec<_>,_>>()?;
        sequences.extend(rows);
        if sequences.len() > MAX_ROWS {
            return Err(Error::InvalidInput);
        }
    }
    if sequences.len() > MAX_ROWS {
        return Err(Error::InvalidInput);
    }
    let mut result = Vec::new();
    for sequence in sequences {
        let event = evidence::event(c, sequence, None, budget)?.ok_or(Error::IntegrityFailed)?;
        insert(
            keys,
            stream_key(&event.event().project_id)
                .unwrap_or_else(|| unknown(&format!("event:{sequence}"))),
        )?;
        result.push(event);
    }
    Ok(result)
}
fn proven<T>(value: Result<T>) -> Result<Option<T>> {
    match value {
        Ok(value) => Ok(Some(value)),
        Err(Error::IntegrityFailed | Error::IdempotencyConflict) => Ok(None),
        Err(error) => Err(error),
    }
}
fn family(
    c: &Connection,
    name: String,
    mut ids: BTreeSet<String>,
    budget: &mut ReadBudget,
) -> Result<OrdinarySendStartFamily> {
    let request = name.strip_prefix(SEND_PRIMARY).and_then(uuid);
    let primary=c.prepare("SELECT command_id FROM commands INDEXED BY commands_projection_revision WHERE projection_key=?1 ORDER BY CAST(json_extract(result_json,'$.revision') AS INTEGER),command_id LIMIT ?2")?
        .query_map(params![&name,MAX_STAGES+1],|r|bounded_text(r,0,256))?
        .collect::<std::result::Result<Vec<_>,_>>()?;
    ids.extend(primary.iter().cloned());
    // Native producer has exactly five possible original commands. Overflow
    // refuses the whole read; no retained family is clipped into completeness.
    if ids.len() > MAX_STAGES || primary.len() > MAX_STAGES {
        return Err(Error::InvalidInput);
    }
    let mut latest = proven(authenticated_latest_projection_in(c, &name))?.flatten();
    let mut complete = request.is_some() && latest.is_some();
    let mut commands = Vec::new();
    let mut states = Vec::new();
    let mut revisions = BTreeSet::new();
    for id in &ids {
        budget.add(id.len())?;
        states.push(command_state(c, Some(id), budget)?);
        match evidence::command(c, &name, id, budget)? {
            NativeCommandEvidence::Authenticated(command) => {
                let revision = command.proof().result.revision;
                let canonical = request
                    .is_some_and(|request| *id == format!("{SEND_COMMAND}{request}:{revision}"));
                complete &= canonical
                    && (1..=5).contains(&revision)
                    && revisions.insert(revision)
                    && latest.as_ref().is_some_and(|v| {
                        revision <= v.result.revision && v.ownership == command.proof().ownership
                    })
                    && command.events().len() == 1
                    && command
                        .events()
                        .iter()
                        .all(|event| event.schema_version() == 1 && event.ownership().is_some());
                commands.push(command);
            }
            NativeCommandEvidence::Unproven => complete = false,
        }
    }
    complete &= commands.len() == primary.len();
    if let Some(last) = &latest {
        complete &= (1..=5).contains(&last.result.revision)
            && revisions.len() as u64 == last.result.revision
            && revisions.iter().copied().eq(1..=last.result.revision);
        budget.add(
            serde_json::to_vec(&(
                &last.command_id,
                &last.projection,
                &last.result,
                &last.ownership,
            ))?
            .len(),
        )?;
    }
    commands.sort_by_key(|v| v.proof().result.revision);
    if !complete {
        latest = None;
    }
    let hash = record_hash(c, InventoryRecordKind::Projection, &name, budget)?;
    let inventory = inventory_row(c, "projection", &name, budget)?;
    let origin = command_state(c, inventory.as_ref().map(|v| v.2.as_str()), budget)?;
    Ok(OrdinarySendStartFamily {
        key: name,
        latest,
        commands,
        complete,
        state: serde_json::json!([ids, states, primary, hash, inventory, origin]),
    })
}
fn observe(c: &Connection, key: &[u8; 32], instance: Uuid) -> Result<OrdinarySendStartObservation> {
    let mut budget = ReadBudget::new();
    let Discovery {
        mut keys,
        mut commands,
        retained,
    } = discover(c, &mut budget)?;
    let events = capture_events(c, &mut keys, &mut budget)?;
    let mut families = Vec::new();
    for name in keys {
        let ids = commands.remove(&name).unwrap_or_default();
        families.push(family(c, name, ids, &mut budget)?);
    }
    budget.check()?;
    let mut result = OrdinarySendStartObservation {
        instance,
        families,
        events,
        retained,
        seal: vec![],
    };
    result.seal = result.mac(key)?.finalize().into_bytes().to_vec();
    Ok(result)
}
impl Store {
    /// Exact fixed-family capture for an already retained native owner. This
    /// does not establish global absence or turn an empty family into freshness.
    pub fn observe_ordinary_send_start(
        &self,
        dispatch: &DispatchGuard<'_>,
        request: Uuid,
    ) -> Result<OrdinarySendStartFamily> {
        self.dispatch_gate.validate(dispatch)?;
        if request.is_nil() {
            return Err(Error::InvalidInput);
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = ReadBudget::new();
        let prefix = format!("{SEND_COMMAND}{request}:");
        let mut after = String::new();
        let mut ids = BTreeSet::new();
        while let Some(id) = next(&tx, &COMMAND_QUERIES, &prefix, &after)? {
            budget.add(id.len())?;
            after = id.clone();
            ids.insert(id);
            if ids.len() > MAX_STAGES {
                return Err(Error::InvalidInput);
            }
        }
        let result = family(&tx, format!("{SEND_PRIMARY}{request}"), ids, &mut budget)?;
        budget.check()?;
        tx.commit()?;
        Ok(result)
    }
    pub fn observe_ordinary_send_starts(
        &self,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<OrdinarySendStartObservation> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let result = observe(&tx, &self.key, self.archive_instance)?;
        tx.commit()?;
        Ok(result)
    }
    pub fn validate_ordinary_send_starts(
        &self,
        dispatch: &DispatchGuard<'_>,
        observation: &OrdinarySendStartObservation,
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
#[path = "inventory_ordinary_send_starts_tests.rs"]
mod tests;
