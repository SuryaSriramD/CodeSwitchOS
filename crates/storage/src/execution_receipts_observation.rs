//! Bounded global P/Q accounting. Overflow and missing private/original content
//! never establish complete native ownership or a quiescence capability.
use super::*;
use hmac::{Hmac, Mac};
use std::time::Instant;
const TRANSITIONS: usize = 4096;
const ROWS: usize = TRANSITIONS * 4 + 1;
const READ_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub enum ExecutionContinuityClassification {
    FreshComplete,
    LegacyUnproven,
    Unproven,
}
/// Storage-attested private routing observation, not a deserializable proof.
/// Exact keys may contain private names. Do not export or grant cleanup from it.
pub struct ExecutionContinuityProjectionWrite {
    write: footprint::Write,
}
impl ExecutionContinuityProjectionWrite {
    pub fn is_primary(&self) -> bool {
        self.write.primary
    }
    pub fn key(&self) -> &str {
        &self.write.key
    }
    pub fn before_revision(&self) -> u64 {
        self.write.before_revision
    }
    pub fn after_revision(&self) -> u64 {
        self.write.after_revision
    }
    pub fn value_digest(&self) -> &str {
        &self.write.value_digest
    }
    pub fn matches_after(&self, projection: &Projection) -> Result<bool> {
        Ok(self.write.after_revision == projection.revision
            && self.write.value_digest == footprint::value_digest(&projection.value)?)
    }
}
/// Storage-attested original bytes, not retroactively invented original
/// inventory ownership. Every returned event is authenticated as schema1.
pub struct ExecutionContinuityOriginal {
    row: OriginalRow,
    result: CommitResult,
    projection: Value,
    events: Vec<EventRecord>,
    writes: Vec<ExecutionContinuityProjectionWrite>,
}
impl ExecutionContinuityOriginal {
    pub fn projection_writes(&self) -> &[ExecutionContinuityProjectionWrite] {
        &self.writes
    }
    pub fn primary_key(&self) -> &str {
        &self.row.key
    }
    pub fn command_id(&self) -> &str {
        &self.row.command
    }
    pub fn request_fingerprint(&self) -> &str {
        &self.row.fingerprint
    }
    pub fn result(&self) -> &CommitResult {
        &self.result
    }
    pub fn projection(&self) -> &Value {
        &self.projection
    }
    /// Full event IDs, sequences and timestamps; SQL schema_version is exactly1.
    pub fn events(&self) -> &[EventRecord] {
        &self.events
    }
    fn binding(&self) -> Value {
        serde_json::json!([
            self.row,
            self.result,
            self.projection,
            self.events,
            self.writes.iter().map(|v| &v.write).collect::<Vec<_>>()
        ])
    }
}
pub struct ExecutionContinuityTransition {
    receipt: Receipt,
    original: ExecutionContinuityOriginal,
    after: Option<Projection>,
}
impl ExecutionContinuityTransition {
    pub fn sequence(&self) -> u64 {
        self.receipt.sequence
    }
    pub fn changed(&self) -> bool {
        self.receipt.content.is_some()
    }
    pub fn before_revision(&self) -> u64 {
        self.receipt.before.revision
    }
    pub fn before_digest(&self) -> &str {
        &self.receipt.before.digest
    }
    pub fn after_revision(&self) -> u64 {
        self.receipt.after.revision
    }
    pub fn after_digest(&self) -> &str {
        &self.receipt.after.digest
    }
    /// Changed source only. Missing/removed content makes the entire capture
    /// Unproven; callers may never fill it from the mutable current projection.
    pub fn after_projection(&self) -> Option<&Projection> {
        self.after.as_ref()
    }
    pub fn original(&self) -> &ExecutionContinuityOriginal {
        &self.original
    }
    fn binding(&self) -> Value {
        serde_json::json!([self.receipt, self.original.binding(), self.after])
    }
}
/// Opaque original Store capture. Neither Clone nor Serde nor public constructor
/// exists; classification is storage history only, never native release proof.
pub struct ExecutionContinuityObservation {
    instance: Uuid,
    classification: ExecutionContinuityClassification,
    anchor: Anchor,
    execution: Option<Projection>,
    transitions: Vec<ExecutionContinuityTransition>,
    database_digest: String,
    seal: Vec<u8>,
}
impl ExecutionContinuityObservation {
    pub fn classification(&self) -> ExecutionContinuityClassification {
        self.classification
    }
    pub fn anchor_kind(&self) -> ExecutionContinuityAnchorKind {
        self.anchor.kind
    }
    pub fn baseline_revision(&self) -> u64 {
        self.anchor.baseline.revision
    }
    pub fn baseline_digest(&self) -> &str {
        &self.anchor.baseline.digest
    }
    pub fn execution_projection(&self) -> Option<&Projection> {
        self.execution.as_ref()
    }
    pub fn transitions(&self) -> &[ExecutionContinuityTransition] {
        &self.transitions
    }
    fn mac(&self, key: &[u8; 32]) -> Result<Hmac<Sha256>> {
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
        mac.update(b"CodeSwitchOS/execution-continuity/observation/v1\0");
        mac.update(&serde_json::to_vec(&serde_json::json!([
            self.instance,
            self.classification,
            self.anchor,
            self.execution,
            self.database_digest
        ]))?);
        for transition in &self.transitions {
            mac.update(&serde_json::to_vec(&transition.binding())?);
        }
        Ok(mac)
    }
}
struct Budget {
    at: Instant,
    bytes: usize,
    digest: Sha256,
}
impl Budget {
    fn new() -> Self {
        Self {
            at: Instant::now(),
            bytes: 0,
            digest: Sha256::new(),
        }
    }
    fn add(&mut self, value: &impl Serialize) -> Result<()> {
        let bytes = serde_json::to_vec(value)?;
        self.bytes = self
            .bytes
            .checked_add(bytes.len())
            .ok_or(Error::InvalidInput)?;
        if self.bytes > READ_BYTES || self.at.elapsed() > Duration::from_secs(5) {
            return Err(Error::InvalidInput);
        }
        self.digest.update((bytes.len() as u64).to_le_bytes());
        self.digest.update(bytes);
        Ok(())
    }
}
fn global_names(c: &Connection, budget: &mut Budget) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for query in [
        "SELECT command_id FROM commands ORDER BY command_id LIMIT ?1",
        "SELECT record_id FROM data_inventory_records WHERE record_kind='command' ORDER BY record_id LIMIT ?1",
        "SELECT command_id FROM data_inventory_commits ORDER BY command_id LIMIT ?1",
    ] {
        let mut statement=c.prepare(query)?;
        let list=statement.query_map([ROWS as u64+1],|r|bounded(r,0,256))?.collect::<std::result::Result<Vec<_>,_>>()?;
        if list.len()>ROWS {return Err(Error::InvalidInput);}
        budget.add(&list)?; names.extend(list); if names.len()>ROWS {return Err(Error::InvalidInput);}
    }
    Ok(names)
}
fn inventory_state(c: &Connection, name: &str, budget: &mut Budget) -> Result<()> {
    let command=c.query_row("SELECT projection_key,request_hash,result_json,projection_json,recorded_at FROM commands WHERE command_id=?1",[name],|r|Ok((bounded(r,0,256)?,bounded(r,1,64)?,bounded(r,2,1024)?,bounded(r,3,MAX_COMMIT_BYTES)?,bounded(r,4,128)?))).optional()?;
    let record=c.query_row("SELECT origin_command_id,content_hash,ownership_json FROM data_inventory_records WHERE record_kind='command' AND record_id=?1",[name],|r|Ok((bounded(r,0,256)?,bounded(r,1,64)?,bounded(r,2,RECORD_BYTES)?))).optional()?;
    let commit=c.query_row("SELECT base_request_hash,inventory_json,projection_bindings_json FROM data_inventory_commits WHERE command_id=?1",[name],|r|Ok((bounded(r,0,64)?,bounded(r,1,RECORD_BYTES)?,bounded(r,2,RECORD_BYTES)?))).optional()?;
    budget.add(&serde_json::json!([name, command, record, commit]))
}
fn projection_state(c: &Connection, name: &str, budget: &mut Budget) -> Result<()> {
    let projection = c
        .query_row(
            "SELECT revision,value_json FROM projections WHERE projection_key=?1",
            [name],
            |r| Ok((r.get::<_, u64>(0)?, bounded(r, 1, MAX_COMMIT_BYTES)?)),
        )
        .optional()?;
    let inventory=c.query_row("SELECT origin_command_id,content_hash,ownership_json FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",[name],|r|Ok((bounded(r,0,256)?,bounded(r,1,64)?,bounded(r,2,RECORD_BYTES)?))).optional()?;
    budget.add(&serde_json::json!([name, projection, inventory]))
}
fn capture(
    c: &Connection,
    instance: Uuid,
    key: &[u8; 32],
) -> Result<ExecutionContinuityObservation> {
    let current = current(c, key)?;
    let mut budget = Budget::new();
    let names = global_names(c, &mut budget)?;
    for name in &names {
        inventory_state(c, name, &mut budget)?;
    }
    for name in [ANCHOR, HEAD, EXECUTION] {
        projection_state(c, name, &mut budget)?;
    }
    let mut query=c.prepare("SELECT command_id FROM commands INDEXED BY commands_projection_revision WHERE projection_key=?1 ORDER BY CAST(json_extract(result_json,'$.revision') AS INTEGER) LIMIT ?2")?;
    let receipt_ids = query
        .query_map(params![HEAD, TRANSITIONS as u64 + 1], |r| {
            bounded(r, 0, 256)
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if receipt_ids.len() > TRANSITIONS {
        return Err(Error::InvalidInput);
    }
    let mut complete = true;
    let mut expected = BTreeSet::from([ANCHOR_COMMAND.to_owned()]);
    let mut previous_digest = current.anchor_digest.clone();
    let mut before = current.anchor.baseline.clone();
    let mut through = current.anchor.through_event_sequence;
    let mut transitions = vec![];
    let mut event_ids = BTreeSet::new();
    for (index, command) in receipt_ids.iter().enumerate() {
        let proof = inventory::authenticated_command_projection_in(c, HEAD, command)?
            .ok_or(Error::IntegrityFailed)?;
        if proof.ownership != application()
            || proof.result.revision != index as u64 + 1
            || proof.result.first_sequence.is_some()
            || proof.result.last_sequence.is_some()
        {
            return Err(Error::IntegrityFailed);
        }
        let receipt: Receipt = serde_json::from_value(proof.projection.clone())?;
        validate_receipt(&receipt, command, index as u64 + 1, key)?;
        if receipt.anchor_digest != current.anchor_digest
            || receipt.previous_digest != previous_digest
            || receipt.before != before
            || receipt.through_event_sequence < through
        {
            return Err(Error::IntegrityFailed);
        }
        expected.insert(command.clone());
        expected.insert(receipt.original.command_id.clone());
        previous_digest = digest(
            "CodeSwitchOS/execution-continuity/receipt/v1",
            &proof.projection,
        )?;
        before = receipt.after.clone();
        through = receipt.through_event_sequence;
        expected.insert(receipt.footprint.command.clone());
        projection_state(c, &receipt.footprint.key, &mut budget)?;
        let footprint = footprint::read(c, &receipt)?;
        if let Some(footprint) = &footprint {
            budget.add(footprint)?;
        }
        let row = original(c, &receipt.original.command_id)?;
        let mut after = None;
        if let Some(reference) = &receipt.content {
            expected.insert(reference.command.clone());
            projection_state(c, &reference.key, &mut budget)?;
            match fixed(c, &reference.key, &reference.command)? {
                Some(proof) => {
                    let value: SnapshotContent = serde_json::from_value(proof.projection)?;
                    if value.format != FORMAT
                        || value.receipt_command != *command
                        || value.attribution != "applicationSharedUnresolved"
                        || value.execution.revision != receipt.after.revision
                        || state(Some(&value.execution))? != receipt.after
                        || serde_json::to_vec(&value)?.len() as u64 != reference.bytes
                        || digest(
                            "CodeSwitchOS/execution-continuity/private-snapshot/v1",
                            &value,
                        )? != reference.digest
                    {
                        return Err(Error::IntegrityFailed);
                    }
                    after = Some(value.execution);
                }
                None => complete = false,
            }
        }
        let Some(footprint) = footprint else {
            complete = false;
            continue;
        };
        if let Some(after) = &after {
            footprint::validate_execution(&footprint, after)?;
        }
        let Some(row) = row else {
            complete = false;
            continue;
        };
        if row.key != receipt.original.primary_key
            || row.fingerprint != receipt.original.request_fingerprint
            || original_digest(&row)? != receipt.original.content_digest
        {
            return Err(Error::IntegrityFailed);
        }
        footprint::validate_original(&footprint, &row)?;
        let result: CommitResult = serde_json::from_str(&row.result_json)?;
        let projection: Value = serde_json::from_str(&row.projection_json)?;
        let events = row
            .events
            .iter()
            .map(|(event, _)| event.clone())
            .collect::<Vec<_>>();
        for event in &events {
            if !event_ids.insert(event.id.clone()) {
                return Err(Error::IntegrityFailed);
            }
        }
        budget.add(&row.events)?;
        transitions.push(ExecutionContinuityTransition {
            receipt,
            original: ExecutionContinuityOriginal {
                row,
                result,
                projection,
                events,
                writes: footprint
                    .writes
                    .into_iter()
                    .map(|write| ExecutionContinuityProjectionWrite { write })
                    .collect(),
            },
            after,
        });
    }
    let expected_head = current
        .head
        .as_ref()
        .map_or((0, current.anchor_digest.as_str()), |h| {
            (h.receipt.sequence, h.digest.as_str())
        });
    if receipt_ids.len() as u64 != expected_head.0
        || previous_digest != expected_head.1
        || before != state(execution(c)?.as_ref())?
    {
        return Err(Error::IntegrityFailed);
    }
    if names != expected {
        complete = false;
    }
    // Event inventory is keyed by sequence (not the event UUID). Capture exact
    // attribution and outbox linkage too; acknowledgment timestamps may change
    // independently and are not historical ownership evidence.
    let sequences: BTreeSet<String> = transitions
        .iter()
        .flat_map(|t| t.original.events.iter().map(|e| e.sequence.to_string()))
        .collect();
    let mut statement = c.prepare("SELECT event_id FROM events ORDER BY event_id LIMIT ?1")?;
    let events = statement
        .query_map([ROWS as u64 + 1], |r| bounded(r, 0, 256))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if events.len() > ROWS {
        return Err(Error::InvalidInput);
    }
    if events.iter().cloned().collect::<BTreeSet<_>>() != event_ids {
        complete = false;
    }
    budget.add(&events)?;
    let mut statement = c.prepare("SELECT record_id,origin_command_id,content_hash,ownership_json FROM data_inventory_records WHERE record_kind='event' ORDER BY record_id LIMIT ?1")?;
    let mut cursor = statement.query([ROWS as u64 + 1])?;
    let mut count = 0;
    while let Some(r) = cursor.next()? {
        count += 1;
        if count > ROWS {
            return Err(Error::InvalidInput);
        }
        let row = (
            bounded(r, 0, 256)?,
            bounded(r, 1, 256)?,
            bounded(r, 2, 64)?,
            bounded(r, 3, RECORD_BYTES)?,
        );
        if !sequences.contains(&row.0) {
            complete = false;
        }
        budget.add(&row)?;
    }
    let mut statement =
        c.prepare("SELECT delivery_id,event_sequence FROM outbox ORDER BY delivery_id LIMIT ?1")?;
    let outbox = statement
        .query_map([ROWS as u64 + 1], |r| {
            Ok((bounded(r, 0, 256)?, r.get::<_, u64>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if outbox.len() > ROWS {
        return Err(Error::InvalidInput);
    }
    let event_pairs: BTreeSet<(String, u64)> = transitions
        .iter()
        .flat_map(|t| t.original.events.iter().map(|e| (e.id.clone(), e.sequence)))
        .collect();
    if outbox.iter().any(|r| !event_pairs.contains(r)) {
        complete = false;
    }
    budget.add(&outbox)?;
    let classification = if current.anchor.kind == ExecutionContinuityAnchorKind::LegacyUnproven {
        ExecutionContinuityClassification::LegacyUnproven
    } else if complete {
        ExecutionContinuityClassification::FreshComplete
    } else {
        ExecutionContinuityClassification::Unproven
    };
    Ok(ExecutionContinuityObservation {
        instance,
        classification,
        anchor: current.anchor,
        execution: execution(c)?,
        transitions,
        database_digest: hex::encode(budget.digest.finalize()),
        seal: vec![],
    })
}
impl Store {
    pub fn observe_execution_continuity(
        &self,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<ExecutionContinuityObservation> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut observation = capture(&tx, self.archive_instance, &self.key)?;
        observation.seal = observation.mac(&self.key)?.finalize().into_bytes().to_vec();
        tx.commit()?;
        Ok(observation)
    }
    pub fn validate_execution_continuity(
        &self,
        dispatch: &DispatchGuard<'_>,
        observation: &ExecutionContinuityObservation,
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
        let current = capture(&tx, self.archive_instance, &self.key)?;
        let current_seal = current.mac(&self.key)?.finalize().into_bytes();
        if current_seal[..] != observation.seal[..] {
            return Err(Error::IntegrityFailed);
        }
        tx.commit()?;
        Ok(())
    }
}
