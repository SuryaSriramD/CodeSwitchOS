//! Fixed check/application retained families. Discovery is never authority or
//! settlement. Legacy uninventoried facts and every incomplete family block.
use super::*;

const STOP_KEY: &str = "application.execution.stop.v1";
const STOP_PREFIX: &str = "application-stop:";
const SOURCES: [&str; 3] = [
    "SELECT command_id FROM commands WHERE command_id>=?1 AND command_id<?2 AND command_id>?3 ORDER BY command_id LIMIT 1",
    "SELECT record_id FROM data_inventory_records WHERE record_kind='command' AND record_id>=?1 AND record_id<?2 AND record_id>?3 ORDER BY record_id LIMIT 1",
    "SELECT command_id FROM data_inventory_commits WHERE command_id>=?1 AND command_id<?2 AND command_id>?3 ORDER BY command_id LIMIT 1",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Check,
    Application,
}
impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Check => "checks",
            Self::Application => "application",
        }
    }
    fn primary(self) -> &'static str {
        match self {
            Self::Check => "integration.check.batch.v1.",
            Self::Application => "application.journal.v1.",
        }
    }
    fn command(self) -> &'static str {
        match self {
            Self::Check => "integration-check:",
            Self::Application => "application-journal:",
        }
    }
    fn kinds(self) -> &'static [&'static str] {
        match self {
            Self::Check => &[
                "integrationCheckProgress",
                "integrationCheckReservation",
                "localCheckReserved",
            ],
            Self::Application => &[
                "applicationWriterProgress",
                "applicationWriterReserved",
                "applicationWriterFenced",
                "applicationExecutionAuthorityChanged",
                "applicationWriterCompanionSealed",
            ],
        }
    }
    fn command_id(self, id: Uuid, revision: u64) -> String {
        match self {
            Self::Check => format!("{}{id}:{revision:03}", self.command()),
            Self::Application => format!("{}{id}:{revision:09}", self.command()),
        }
    }
}

/// Exact authenticated command/event bytes; no native owner constructor.
pub struct CapturedReservationCommand {
    id: String,
    proof: AuthenticatedCommandProjection,
    primary_ownership: InventoryOwnership,
    events: Vec<CapturedNativeEvent>,
}
impl CapturedReservationCommand {
    pub fn command_id(&self) -> &str {
        &self.id
    }
    pub fn proof(&self) -> &AuthenticatedCommandProjection {
        &self.proof
    }
    pub fn primary_ownership(&self) -> &InventoryOwnership {
        &self.primary_ownership
    }
    pub fn events(&self) -> &[CapturedNativeEvent] {
        &self.events
    }
    fn binding(&self) -> Value {
        serde_json::json!([
            self.id,
            self.proof.projection,
            self.proof.result,
            self.proof.ownership,
            self.primary_ownership,
            self.events
        ])
    }
}
pub struct NativeReservationFamily {
    key: String,
    latest: Option<AuthenticatedLatestProjection>,
    records: Vec<CapturedReservationCommand>,
    complete: bool,
    state: Value,
}
impl NativeReservationFamily {
    pub fn key(&self) -> &str {
        &self.key
    }
    pub fn latest(&self) -> Option<&AuthenticatedLatestProjection> {
        self.latest.as_ref()
    }
    pub fn records(&self) -> &[CapturedReservationCommand] {
        &self.records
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
            self.records
                .iter()
                .map(CapturedReservationCommand::binding)
                .collect::<Vec<_>>(),
            self.state
        ])
    }
}
/// Bound to one original Store instance and one consistent read transaction.
/// Holds complete native families only within the explicit 4096/32MiB/deadline
/// bounds. Never a globally-latest shared execution proof or quiescence token.
pub struct NativeReservationKeyObservation {
    kind: Kind,
    instance: Uuid,
    entries: Vec<NativeReservationFamily>,
    events: Vec<CapturedNativeEvent>,
    event_complete: bool,
    execution: Option<Projection>,
    state: Value,
    seal: Vec<u8>,
}
impl NativeReservationKeyObservation {
    pub fn entries(&self) -> &[NativeReservationFamily] {
        &self.entries
    }
    pub fn events(&self) -> &[CapturedNativeEvent] {
        &self.events
    }
    pub fn event_coverage_complete(&self) -> bool {
        self.event_complete
    }
    pub fn execution_projection(&self) -> Option<&Projection> {
        self.execution.as_ref()
    }
    pub fn is_check_domain(&self) -> bool {
        self.kind == Kind::Check
    }
    fn mac(&self, key: &[u8; 32]) -> Result<Hmac<Sha256>> {
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
        mac.update(b"CodeSwitchOS/native-reservation-key-observation/v1\0");
        mac.update(&serde_json::to_vec(&(
            self.kind.name(),
            self.instance,
            &self.events,
            self.event_complete,
            &self.execution,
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
fn end(prefix: &str) -> String {
    let mut value = prefix.as_bytes().to_vec();
    *value.last_mut().expect("fixed nonempty ASCII prefix") += 1;
    String::from_utf8(value).expect("fixed ASCII prefix")
}
fn unknown(kind: Kind, input: &str) -> String {
    format!(
        "{}unrecognized.{}",
        kind.primary(),
        hex::encode(Sha256::digest(input.as_bytes()))
    )
}
fn insert(keys: &mut BTreeSet<String>, key: String) -> Result<()> {
    keys.insert(key);
    if keys.len() > MAX_WRITERS {
        return Err(Error::InvalidInput);
    }
    Ok(())
}
fn primary_keys(c: &Connection, kind: Kind, budget: &mut ReadBudget) -> Result<BTreeSet<String>> {
    let mut keys = BTreeSet::new();
    let mut after = String::new();
    loop {
        budget.check()?;
        let mut next: Option<String> = None;
        for query in KEY_QUERIES {
            let value = c
                .query_row(
                    query,
                    params![kind.primary(), end(kind.primary()), &after],
                    |r| bounded_text(r, 0, 256),
                )
                .optional()?;
            if let Some(value) = value {
                if next.as_ref().is_none_or(|v| value < *v) {
                    next = Some(value);
                }
            }
        }
        let Some(next) = next else { break };
        if next <= after {
            return Err(Error::IntegrityFailed);
        }
        budget.add(next.len())?;
        after = next.clone();
        insert(&mut keys, next)?;
    }
    if kind == Kind::Application {
        let present:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM commands WHERE projection_key=?1 UNION ALL SELECT 1 FROM projections WHERE projection_key=?1 UNION ALL SELECT 1 FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1)",[STOP_KEY],|r|r.get(0))?;
        if present {
            insert(&mut keys, STOP_KEY.into())?;
        }
    }
    Ok(keys)
}
fn key_for_command(kind: Kind, id: &str) -> Option<String> {
    if kind == Kind::Application && id.strip_prefix(STOP_PREFIX).and_then(uuid).is_some() {
        return Some(STOP_KEY.into());
    }
    let tail = id.strip_prefix(kind.command())?;
    let run = uuid(tail.get(..36)?)?;
    (tail.as_bytes().get(36) == Some(&b':')).then(|| format!("{}{run}", kind.primary()))
}
fn retained_keys(
    c: &Connection,
    kind: Kind,
    keys: &mut BTreeSet<String>,
    budget: &mut ReadBudget,
) -> Result<Value> {
    let mut states = Vec::new();
    let mut prefixes = vec![kind.command()];
    if kind == Kind::Application {
        prefixes.push(STOP_PREFIX);
    }
    for prefix in prefixes {
        // Fixed namespace only. Discover every retained identity; bounded refusal
        // avoids trusting a current map or silently dropping a late orphan.
        let mut after = String::new();
        loop {
            budget.check()?;
            let mut next: Option<String> = None;
            for query in SOURCES {
                let value = c
                    .query_row(query, params![prefix, end(prefix), &after], |r| {
                        bounded_text(r, 0, 256)
                    })
                    .optional()?;
                if let Some(value) = value {
                    if next.as_ref().is_none_or(|v| value < *v) {
                        next = Some(value);
                    }
                }
            }
            let Some(id) = next else { break };
            if states.len() == MAX_WRITERS {
                return Err(Error::InvalidInput);
            }
            insert(
                keys,
                key_for_command(kind, &id).unwrap_or_else(|| unknown(kind, &id)),
            )?;
            budget.add(id.len())?;
            states.push(command_state(c, Some(&id), budget)?);
            after = id;
        }
    }
    Ok(serde_json::json!(states))
}
fn proven<T>(value: Result<T>) -> Result<Option<T>> {
    match value {
        Ok(v) => Ok(Some(v)),
        Err(Error::IntegrityFailed | Error::IdempotencyConflict) => Ok(None),
        Err(e) => Err(e),
    }
}
fn capture_command(
    c: &Connection,
    primary: &str,
    id: &str,
    budget: &mut ReadBudget,
) -> Result<Option<CapturedReservationCommand>> {
    proven((|| {
        let proof =
            authenticated_command_projection_in(c, primary, id)?.ok_or(Error::IntegrityFailed)?;
        budget.add(
            serde_json::to_vec(&(&proof.projection, &proof.result, &proof.ownership))?.len(),
        )?;
        let inventory = authenticate_inventory_proof(c, id, budget)?;
        if inventory.projection_key != primary {
            return Err(Error::IntegrityFailed);
        }
        validate_attribution(&inventory.inventory.primary)?;
        let mut events = Vec::new();
        match (proof.result.first_sequence, proof.result.last_sequence) {
            (Some(first), Some(last))
                if first > 0 && last >= first && last - first < MAX_WRITERS as u64 =>
            {
                for n in first..=last {
                    let event =
                        evidence::event(c, n, Some(id), budget)?.ok_or(Error::IntegrityFailed)?;
                    if event.schema_version() != 1 || event.ownership().is_none() {
                        return Err(Error::IntegrityFailed);
                    }
                    events.push(event);
                }
            }
            _ => return Err(Error::IntegrityFailed),
        }
        if events.len() != inventory.inventory.events.len() {
            return Err(Error::IntegrityFailed);
        }
        Ok(CapturedReservationCommand {
            id: id.into(),
            proof,
            primary_ownership: inventory.inventory.primary.ownership,
            events,
        })
    })())
}
fn family(
    c: &Connection,
    kind: Kind,
    name: &str,
    budget: &mut ReadBudget,
) -> Result<NativeReservationFamily> {
    let run = name.strip_prefix(kind.primary()).and_then(uuid);
    let stop = kind == Kind::Application && name == STOP_KEY;
    let mut latest = proven(authenticated_latest_projection_in(c, name))?.flatten();
    let mut complete = latest.is_some() && (run.is_some() || stop);
    let mut ids = BTreeSet::new();
    let prefix = run
        .map(|run| format!("{}{run}:", kind.command()))
        .unwrap_or_else(|| STOP_PREFIX.into());
    if run.is_some() || stop {
        let mut after = String::new();
        loop {
            budget.check()?;
            let mut next: Option<String> = None;
            for query in SOURCES {
                let value = c
                    .query_row(query, params![&prefix, end(&prefix), &after], |r| {
                        bounded_text(r, 0, 256)
                    })
                    .optional()?;
                if let Some(value) = value {
                    if next.as_ref().is_none_or(|v| value < *v) {
                        next = Some(value);
                    }
                }
            }
            let Some(next) = next else { break };
            if ids.len() == MAX_WRITERS {
                return Err(Error::InvalidInput);
            }
            after = next.clone();
            ids.insert(next);
        }
    }
    // Wrong-name primary commands are also retained anchors, never skipped.
    let primary=c.prepare("SELECT command_id FROM commands INDEXED BY commands_projection_revision WHERE projection_key=?1 ORDER BY CAST(json_extract(result_json,'$.revision') AS INTEGER),command_id LIMIT ?2")?.query_map(params![name,MAX_WRITERS+1],|r|bounded_text(r,0,256))?.collect::<std::result::Result<Vec<_>,_>>()?;
    if primary.len() > MAX_WRITERS {
        return Err(Error::InvalidInput);
    }
    ids.extend(primary.iter().cloned());
    if ids.len() > MAX_WRITERS {
        return Err(Error::InvalidInput);
    }
    let mut records = Vec::new();
    let mut states = Vec::new();
    let mut revisions = BTreeSet::new();
    for id in &ids {
        budget.check()?;
        budget.add(id.len())?;
        states.push(command_state(c, Some(id), budget)?);
        if let Some(record) = capture_command(c, name, id, budget)? {
            let revision = record.proof.result.revision;
            let canonical = match run {
                Some(run) => kind.command_id(run, revision) == *id,
                None => stop && id.strip_prefix(STOP_PREFIX).and_then(uuid).is_some(),
            };
            complete &= canonical
                && revision > 0
                && revision <= MAX_WRITERS as u64
                && revisions.insert(revision)
                && latest.as_ref().is_some_and(|v| {
                    revision <= v.result.revision && v.ownership == record.proof.ownership
                });
            records.push(record);
        } else {
            complete = false;
        }
    }
    complete &= primary.len() == records.len();
    if let Some(value) = &latest {
        complete &= value.result.revision <= MAX_WRITERS as u64
            && revisions.len() as u64 == value.result.revision
            && revisions.iter().copied().eq(1..=value.result.revision);
    }
    records.sort_by_key(|record| record.proof.result.revision);
    if !complete {
        latest = None;
    }
    let hash = record_hash(c, InventoryRecordKind::Projection, name, budget)?;
    let inventory = inventory_row(c, "projection", name, budget)?;
    let origin = command_state(c, inventory.as_ref().map(|v| v.2.as_str()), budget)?;
    Ok(NativeReservationFamily {
        key: name.into(),
        latest,
        records,
        complete,
        state: serde_json::json!([ids, states, primary, hash, inventory, origin]),
    })
}
fn events(
    c: &Connection,
    kind: Kind,
    keys: &mut BTreeSet<String>,
    budget: &mut ReadBudget,
) -> Result<(Vec<CapturedNativeEvent>, bool, Value)> {
    crate::verify_event_kind_index(c)?;
    let mut rows = Vec::new();
    for event_kind in kind.kinds() {
        let remaining = MAX_WRITERS + 1 - rows.len();
        if remaining == 0 {
            break;
        }
        budget.check()?;
        rows.extend(c.prepare("SELECT sequence FROM events INDEXED BY events_kind_sequence WHERE kind=?1 ORDER BY sequence LIMIT ?2")?.query_map(params![event_kind,remaining],|r|r.get::<_,u64>(0))?.collect::<std::result::Result<Vec<_>,_>>()?);
    }
    rows.sort_unstable();
    let complete = rows.len() <= MAX_WRITERS;
    let mut result = Vec::new();
    for sequence in rows.iter().take(MAX_WRITERS) {
        let event = evidence::event(c, *sequence, None, budget)?.ok_or(Error::IntegrityFailed)?;
        let payload = &event.event().payload;
        let named = match (kind, event.event().kind.as_str()) {
            (Kind::Check, "integrationCheckProgress") => payload
                .get("request")
                .and_then(|v| v.get("commandId"))
                .and_then(Value::as_str)
                .and_then(uuid)
                .map(|id| format!("{}{id}", kind.primary())),
            (Kind::Check, _)
            | (Kind::Application, "applicationWriterProgress" | "applicationWriterReserved") => {
                payload
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(uuid)
                    .map(|id| format!("{}{id}", kind.primary()))
            }
            (Kind::Application, "applicationWriterFenced") => {
                insert(keys, STOP_KEY.into())?;
                payload
                    .get("runId")
                    .and_then(Value::as_str)
                    .and_then(uuid)
                    .map(|id| format!("{}{id}", kind.primary()))
            }
            (Kind::Application, _) => {
                let origin = inventory_row(c, "event", &sequence.to_string(), budget)?;
                origin.and_then(|v| key_for_command(kind, &v.2))
            }
        };
        insert(
            keys,
            named.unwrap_or_else(|| unknown(kind, &format!("event:{sequence}"))),
        )?;
        result.push(event);
    }
    Ok((result, complete, serde_json::json!(rows)))
}
fn observe(
    c: &Connection,
    key: &[u8; 32],
    instance: Uuid,
    kind: Kind,
) -> Result<NativeReservationKeyObservation> {
    let mut budget = ReadBudget::new();
    let mut keys = primary_keys(c, kind, &mut budget)?;
    let retained = retained_keys(c, kind, &mut keys, &mut budget)?;
    let (events, event_complete, event_state) = events(c, kind, &mut keys, &mut budget)?;
    let mut entries = Vec::new();
    for key in keys {
        entries.push(family(c, kind, &key, &mut budget)?);
    }
    let (execution, execution_state) = evidence::execution(c, &mut budget)?;
    budget.check()?;
    let mut value = NativeReservationKeyObservation {
        kind,
        instance,
        entries,
        events,
        event_complete,
        execution,
        state: serde_json::json!([retained, event_state, execution_state]),
        seal: Vec::new(),
    };
    value.seal = value.mac(key)?.finalize().into_bytes().to_vec();
    Ok(value)
}
impl Store {
    pub fn observe_check_reservation_keys(
        &self,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<NativeReservationKeyObservation> {
        self.observe_fixed_reservation_keys(dispatch, Kind::Check)
    }
    pub fn observe_application_reservation_keys(
        &self,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<NativeReservationKeyObservation> {
        self.observe_fixed_reservation_keys(dispatch, Kind::Application)
    }
    fn observe_fixed_reservation_keys(
        &self,
        dispatch: &DispatchGuard<'_>,
        kind: Kind,
    ) -> Result<NativeReservationKeyObservation> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let value = observe(&tx, &self.key, self.archive_instance, kind)?;
        tx.commit()?;
        Ok(value)
    }
    pub fn validate_native_reservation_keys(
        &self,
        dispatch: &DispatchGuard<'_>,
        observation: &NativeReservationKeyObservation,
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
        if observe(&tx, &self.key, self.archive_instance, observation.kind)?.seal
            != observation.seal
        {
            return Err(Error::IntegrityFailed);
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "inventory_native_reservations_tests.rs"]
mod tests;
