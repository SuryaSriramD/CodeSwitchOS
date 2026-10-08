//! Captured native facts for a pure domain validator. Authentication is not a
//! settlement verdict, and unproven original history never becomes an empty run.
use super::*;
#[path = "inventory_direct_chat_census.rs"]
mod census;
const RESERVATIONS: &str = "application:direct-chat-reservations";
const ACTIVITY_PRIMARY: &str = "project.activity.commit-head.v1";
const EXECUTION: &str = "execution.authority.v1";
const EVENT_SELECT: &str = "SELECT sequence,event_id,project_id,kind,payload_json,recorded_at,schema_version FROM events WHERE sequence=?1";

pub enum NativeCommandEvidence {
    Authenticated(CapturedNativeCommand),
    Unproven,
}
pub enum NativeLatestEvidence {
    Authenticated(AuthenticatedLatestProjection),
    Unproven,
}
pub struct CapturedNativeCommand {
    command_id: String,
    proof: AuthenticatedCommandProjection,
    projection_ownership: InventoryOwnership,
    events: Vec<CapturedNativeEvent>,
}
impl CapturedNativeCommand {
    pub fn command_id(&self) -> &str {
        &self.command_id
    }
    pub fn proof(&self) -> &AuthenticatedCommandProjection {
        &self.proof
    }
    pub fn projection_ownership(&self) -> &InventoryOwnership {
        &self.projection_ownership
    }
    pub fn events(&self) -> &[CapturedNativeEvent] {
        &self.events
    }
}
/// Exact immutable row plus independently authenticated original attribution.
/// None ownership explicitly means unproven; callers must not infer a project.
#[derive(Serialize)]
pub struct CapturedNativeEvent {
    event: EventRecord,
    schema_version: u32,
    ownership: Option<InventoryOwnership>,
    state_digest: String,
}
impl CapturedNativeEvent {
    pub fn event(&self) -> &EventRecord {
        &self.event
    }
    pub fn schema_version(&self) -> u32 {
        self.schema_version
    }
    pub fn ownership(&self) -> Option<&InventoryOwnership> {
        self.ownership.as_ref()
    }
}
pub struct DirectChatWriterEvidence {
    key: String,
    original: NativeCommandEvidence,
    latest: NativeLatestEvidence,
    registration: NativeCommandEvidence,
    original_state: Value,
    registration_state: Value,
    family_state: Value,
    retained_family_complete: bool,
}
impl DirectChatWriterEvidence {
    pub fn key(&self) -> &str {
        &self.key
    }
    pub fn original(&self) -> &NativeCommandEvidence {
        &self.original
    }
    pub fn latest(&self) -> &NativeLatestEvidence {
        &self.latest
    }
    pub fn registration(&self) -> &NativeCommandEvidence {
        &self.registration
    }
    /// True only when every retained original in the fixed UUID family was
    /// authenticated and the complete primary revision range was contiguous.
    pub fn retained_family_complete(&self) -> bool {
        self.retained_family_complete
    }
    pub(super) fn binding(&self) -> Value {
        let latest = match &self.latest {
            NativeLatestEvidence::Authenticated(v) => serde_json::json!([
                "authenticated",
                v.command_id,
                v.projection,
                v.result,
                v.ownership
            ]),
            NativeLatestEvidence::Unproven => Value::Null,
        };
        serde_json::json!([
            self.key,
            command_binding(&self.original),
            latest,
            command_binding(&self.registration),
            self.original_state,
            self.registration_state,
            self.family_state,
            self.retained_family_complete
        ])
    }
}
pub(super) fn command_binding(value: &NativeCommandEvidence) -> Value {
    match value {
        NativeCommandEvidence::Authenticated(v) => serde_json::json!([
            "authenticated",
            v.command_id,
            v.proof.projection,
            v.proof.result,
            v.proof.ownership,
            v.projection_ownership,
            v.events
        ]),
        NativeCommandEvidence::Unproven => Value::Null,
    }
}
/// An authentication failure remains an explicit unresolved observation. Resource
/// limits, database failures and malformed data abort the entire bounded audit.
fn unproven<T>(value: Result<T>) -> Result<Option<T>> {
    match value {
        Ok(value) => Ok(Some(value)),
        Err(Error::IntegrityFailed | Error::IdempotencyConflict) => Ok(None),
        Err(error) => Err(error),
    }
}
pub(super) fn event(
    c: &Connection,
    sequence: u64,
    origin: Option<&str>,
    budget: &mut ReadBudget,
) -> Result<Option<CapturedNativeEvent>> {
    let raw = c
        .query_row(EVENT_SELECT, [sequence], |r| {
            Ok((
                r.get::<_, u64>(0)?,
                bounded_text(r, 1, 256)?,
                bounded_text(r, 2, 256)?,
                bounded_text(r, 3, 256)?,
                bounded_text(r, 4, METADATA_BYTES)?,
                bounded_text(r, 5, 128)?,
                r.get::<_, u32>(6)?,
            ))
        })
        .optional()?;
    let Some(raw) = raw else {
        return Ok(None);
    };
    budget.add(raw.1.len() + raw.2.len() + raw.3.len() + raw.4.len() + raw.5.len() + 12)?;
    let id = sequence.to_string();
    let hash = record_hash(c, InventoryRecordKind::Event, &id, budget)?;
    let saved = inventory_row(c, "event", &id, budget)?;
    let state = command_state(c, saved.as_ref().map(|v| v.2.as_str()), budget)?;
    let ownership = unproven((|| {
        let saved = saved.as_ref().ok_or(Error::IntegrityFailed)?;
        if hash.as_ref() != Some(&saved.0) || origin.is_some_and(|v| v != saved.2) {
            return Err(Error::IntegrityFailed);
        }
        let attribution =
            authenticated_attribution(c, InventoryRecordKind::Event, &id, &saved.2, budget)?;
        if serde_json::from_str::<InventoryOwnership>(&saved.1)? != attribution.ownership {
            return Err(Error::IntegrityFailed);
        }
        Ok(attribution.ownership)
    })())?;
    Ok(Some(CapturedNativeEvent {
        event: EventRecord {
            sequence: raw.0,
            id: raw.1,
            project_id: raw.2,
            kind: raw.3,
            payload: serde_json::from_str(&raw.4)?,
            recorded_at: raw.5,
        },
        schema_version: raw.6,
        ownership,
        state_digest: hex::encode(Sha256::digest(serde_json::to_vec(&(hash, saved, state))?)),
    }))
}
pub(super) fn command(
    c: &Connection,
    primary: &str,
    id: &str,
    budget: &mut ReadBudget,
) -> Result<NativeCommandEvidence> {
    let value = unproven((|| {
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
            (None, None) => {}
            (Some(first), Some(last)) if first > 0 && last >= first && last - first < 2 => {
                for n in first..=last {
                    events.push(event(c, n, Some(id), budget)?.ok_or(Error::IntegrityFailed)?);
                }
            }
            _ => return Err(Error::IntegrityFailed),
        }
        if events.len() != inventory.inventory.events.len() {
            return Err(Error::IntegrityFailed);
        }
        Ok(CapturedNativeCommand {
            command_id: id.into(),
            proof,
            projection_ownership: inventory.inventory.primary.ownership,
            events,
        })
    })())?;
    Ok(value.map_or(
        NativeCommandEvidence::Unproven,
        NativeCommandEvidence::Authenticated,
    ))
}
pub(super) fn entry(
    c: &Connection,
    name: &str,
    budget: &mut ReadBudget,
) -> Result<DirectChatWriterEvidence> {
    let run = name
        .strip_prefix(PREFIX)
        .and_then(|v| Uuid::parse_str(v).ok())
        .filter(|v| !v.is_nil() && name == format!("{PREFIX}{v}"));
    let (original, registration, original_state, registration_state) = match run {
        Some(run) => {
            let original_id = format!("direct-chat-writer:{run}:1");
            let registration_id = format!("project-run-registration:v1:{run}");
            (
                command(c, name, &original_id, budget)?,
                command(c, ACTIVITY_PRIMARY, &registration_id, budget)?,
                command_state(c, Some(&original_id), budget)?,
                command_state(c, Some(&registration_id), budget)?,
            )
        }
        None => (
            NativeCommandEvidence::Unproven,
            NativeCommandEvidence::Unproven,
            Value::Null,
            Value::Null,
        ),
    };
    let mut latest = unproven(authenticated_latest_projection_in(c, name))?.flatten();
    let (retained_family_complete, family_state) = match &latest {
        Some(latest) => retained::family(c, name, latest, budget)?,
        None => (false, Value::Null),
    };
    if !retained_family_complete {
        latest = None;
    }
    if let Some(v) = &latest {
        budget.add(
            serde_json::to_vec(&(&v.command_id, &v.projection, &v.result, &v.ownership))?.len(),
        )?;
    }
    Ok(DirectChatWriterEvidence {
        key: name.into(),
        original,
        registration,
        original_state,
        registration_state,
        family_state,
        retained_family_complete,
        latest: latest.map_or(
            NativeLatestEvidence::Unproven,
            NativeLatestEvidence::Authenticated,
        ),
    })
}
pub(super) fn reservations(
    c: &Connection,
    budget: &mut ReadBudget,
) -> Result<Vec<CapturedNativeEvent>> {
    // Query the exact stream directly: Store::replay intentionally clips ordinary
    // pages to 1000, which is not a complete native-owner coverage proof.
    let sequences = c
        .prepare("SELECT sequence FROM events WHERE project_id=?1 ORDER BY sequence LIMIT ?2")?
        .query_map(params![RESERVATIONS, MAX_WRITERS + 1], |r| {
            r.get::<_, u64>(0)
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if sequences.len() > MAX_WRITERS {
        return Err(Error::InvalidInput);
    }
    let mut result = Vec::with_capacity(sequences.len());
    for sequence in sequences {
        result.push(event(c, sequence, None, budget)?.ok_or(Error::IntegrityFailed)?);
    }
    Ok(result)
}
pub(super) fn execution(
    c: &Connection,
    budget: &mut ReadBudget,
) -> Result<(Option<Projection>, Value)> {
    let raw = c
        .query_row(
            "SELECT revision,value_json FROM projections WHERE projection_key=?1",
            [EXECUTION],
            |r| Ok((r.get::<_, u64>(0)?, bounded_text(r, 1, METADATA_BYTES)?)),
        )
        .optional()?;
    let projection = raw
        .map(|(revision, json)| {
            budget.add(json.len())?;
            Ok::<_, Error>(Projection {
                revision,
                value: serde_json::from_str(&json)?,
            })
        })
        .transpose()?;
    let hash = record_hash(c, InventoryRecordKind::Projection, EXECUTION, budget)?;
    let inventory = inventory_row(c, "projection", EXECUTION, budget)?;
    let origin = command_state(c, inventory.as_ref().map(|v| v.2.as_str()), budget)?;
    Ok((projection, serde_json::json!([hash, inventory, origin])))
}

/// Complete original-association event namespace, including rows whose writer,
/// original registration command, or current registry entry has disappeared.
pub(super) fn associations(
    c: &Connection,
    budget: &mut ReadBudget,
) -> Result<Vec<CapturedNativeEvent>> {
    let sequences=c.prepare("SELECT sequence FROM events INDEXED BY events_project_sequence WHERE project_id>=?1 AND project_id<?2 ORDER BY project_id,sequence LIMIT ?3")?
        .query_map(params!["project.run.association.v1.","project.run.association.v1/",MAX_WRITERS+1],|r|r.get::<_,u64>(0))?
        .collect::<std::result::Result<Vec<_>,_>>()?;
    if sequences.len() > MAX_WRITERS {
        return Err(Error::InvalidInput);
    }
    sequences
        .into_iter()
        .map(|sequence| event(c, sequence, None, budget)?.ok_or(Error::IntegrityFailed))
        .collect()
}

impl Store {
    /// Exact original native registration only. Missing/uninventoried evidence
    /// stays Unproven; no run handle, admission or complete census is produced.
    pub fn observe_project_run_registration(
        &self,
        dispatch: &DispatchGuard<'_>,
        run: Uuid,
    ) -> Result<NativeCommandEvidence> {
        self.dispatch_gate.validate(dispatch)?;
        if run.is_nil() {
            return Err(Error::InvalidInput);
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = ReadBudget::new();
        let value = command(
            &tx,
            ACTIVITY_PRIMARY,
            &format!("project-run-registration:v1:{run}"),
            &mut budget,
        )?;
        budget.check()?;
        tx.commit()?;
        Ok(value)
    }
}
