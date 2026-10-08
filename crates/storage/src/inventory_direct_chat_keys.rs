//! Fixed native writer discovery; a candidate key or matching read observation
//! never turns an unclassified original into authenticated ownership.
use super::*;
use hmac::{Hmac, Mac};
const PREFIX: &str = "direct.chat.writer.v1.";
const END: &str = "direct.chat.writer.v1/";
const MAX_WRITERS: usize = 4096;
#[path = "inventory_ordinary_send_starts.rs"]
mod ordinary_send_starts;
pub use ordinary_send_starts::{OrdinarySendStartFamily, OrdinarySendStartObservation};
#[path = "inventory_native_reservations.rs"]
mod native_reservations;
pub use native_reservations::{
    CapturedReservationCommand, NativeReservationFamily, NativeReservationKeyObservation,
};
// Reuse bounded native capture internals without exposing a caller-selected
// namespace. SCM has its own fixed receipt family and independent seal domain.
#[path = "inventory_scm_keys.rs"]
mod scm;
pub use scm::{ScmOperationEvidence, ScmOperationKeyObservation};
#[path = "inventory_direct_chat_evidence.rs"]
mod evidence;
#[path = "inventory_direct_chat_retained.rs"]
mod retained;
pub use evidence::{
    CapturedNativeCommand, CapturedNativeEvent, DirectChatWriterEvidence, NativeCommandEvidence,
    NativeLatestEvidence,
};
/// Nonserializable read snapshot of all retained candidate writer keys and their
/// exact current/first/latest original bytes. Native semantics remain separate.
pub struct DirectChatWriterKeyObservation {
    keys: Vec<String>,
    heads: Vec<String>,
    retained_anchors: Vec<Value>,
    entries: Vec<DirectChatWriterEvidence>,
    reservation_events: Vec<CapturedNativeEvent>,
    association_events: Vec<CapturedNativeEvent>,
    execution_projection: Option<Projection>,
    execution_state: Value,
    seal: Vec<u8>,
}
impl DirectChatWriterKeyObservation {
    pub(crate) fn observation_seal(&self) -> &[u8] {
        &self.seal
    }
    pub fn keys(&self) -> &[String] {
        &self.keys
    }
    pub fn entries(&self) -> &[DirectChatWriterEvidence] {
        &self.entries
    }
    pub fn reservation_events(&self) -> &[CapturedNativeEvent] {
        &self.reservation_events
    }
    pub fn association_events(&self) -> &[CapturedNativeEvent] {
        &self.association_events
    }
    /// Raw consistency observation only. Per-run originals/current primaries,
    /// not this mutable aggregate companion, establish native owner evidence.
    pub fn execution_projection(&self) -> Option<&Projection> {
        self.execution_projection.as_ref()
    }
    fn mac(&self, key: &[u8; 32]) -> Result<Hmac<Sha256>> {
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
        mac.update(b"CodeSwitchOS/direct-chat-writer-key-observation/v2\0");
        mac.update(&serde_json::to_vec(&(
            &self.keys,
            &self.heads,
            &self.retained_anchors,
            &self.reservation_events,
            &self.association_events,
            &self.execution_projection,
            &self.execution_state,
        ))?);
        for entry in &self.entries {
            mac.update(&serde_json::to_vec(&entry.binding())?);
        }
        Ok(mac)
    }
}
const KEY_QUERIES:[&str;3]=[
    "SELECT projection_key FROM commands INDEXED BY commands_projection_revision WHERE projection_key>=?1 AND projection_key<?2 AND projection_key>?3 ORDER BY projection_key LIMIT 1",
    "SELECT projection_key FROM projections WHERE projection_key>=?1 AND projection_key<?2 AND projection_key>?3 ORDER BY projection_key LIMIT 1",
    "SELECT record_id FROM data_inventory_records WHERE record_kind='projection' AND record_id>=?1 AND record_id<?2 AND record_id>?3 ORDER BY record_id LIMIT 1",
];
fn keys(c: &Connection, budget: &mut ReadBudget) -> Result<Vec<String>> {
    let mut result = vec![];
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
                Some(candidate) if next.as_ref().is_none_or(|prior| candidate < *prior) => {
                    next = Some(candidate)
                }
                _ => {}
            }
        }
        let Some(next) = next else {
            break;
        };
        if !next.starts_with(PREFIX) || next <= after {
            return Err(Error::IntegrityFailed);
        }
        if result.len() == MAX_WRITERS {
            return Err(Error::InvalidInput);
        }
        budget.add(next.len())?;
        after = next.clone();
        result.push(next);
    }
    Ok(result)
}
fn inventory_row(
    c: &Connection,
    kind: &str,
    id: &str,
    budget: &mut ReadBudget,
) -> Result<Option<(String, String, String)>> {
    let value=c.query_row("SELECT content_hash,ownership_json,origin_command_id FROM data_inventory_records WHERE record_kind=?1 AND record_id=?2",params![kind,id],|r|Ok((bounded_text(r,0,64)?,bounded_text(r,1,4096)?,bounded_text(r,2,256)?))).optional()?;
    if let Some(v) = &value {
        budget.add(v.0.len() + v.1.len() + v.2.len())?;
    }
    Ok(value)
}
fn inventory_commit(c: &Connection, id: &str, budget: &mut ReadBudget) -> Result<Option<String>> {
    let value=c.query_row("SELECT base_request_hash,inventory_json,projection_bindings_json FROM data_inventory_commits WHERE command_id=?1",[id],|r|Ok((bounded_text(r,0,64)?,bounded_text(r,1,METADATA_BYTES)?,bounded_text(r,2,BINDINGS_BYTES)?))).optional()?;
    value
        .map(|v| {
            budget.add(v.0.len() + v.1.len() + v.2.len())?;
            Ok(hex::encode(Sha256::digest(serde_json::to_vec(&v)?)))
        })
        .transpose()
}
fn command_state(c: &Connection, id: Option<&str>, budget: &mut ReadBudget) -> Result<Value> {
    let Some(id) = id else {
        return Ok(Value::Null);
    };
    let hash = record_hash(c, InventoryRecordKind::Command, id, budget)?;
    let inventory = inventory_row(c, "command", id, budget)?;
    let commit = inventory_commit(c, id, budget)?;
    Ok(serde_json::json!([id, hash, inventory, commit]))
}
fn edge_command(c: &Connection, key: &str, latest: bool) -> Result<Option<String>> {
    let sql = if latest {
        "SELECT command_id,CAST(json_extract(result_json,'$.revision') AS INTEGER) FROM commands INDEXED BY commands_projection_revision WHERE projection_key=?1 ORDER BY CAST(json_extract(result_json,'$.revision') AS INTEGER) DESC LIMIT 2"
    } else {
        "SELECT command_id,CAST(json_extract(result_json,'$.revision') AS INTEGER) FROM commands INDEXED BY commands_projection_revision WHERE projection_key=?1 ORDER BY CAST(json_extract(result_json,'$.revision') AS INTEGER) ASC LIMIT 2"
    };
    let mut statement = c.prepare(sql)?;
    let rows = statement
        .query_map([key], |r| {
            Ok((bounded_text(r, 0, 256)?, r.get::<_, i64>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if rows.iter().any(|(_, revision)| *revision <= 0)
        || (rows.len() == 2 && rows[0].1 == rows[1].1)
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(rows.into_iter().next().map(|(id, _)| id))
}
fn observe(c: &Connection, key: &[u8; 32]) -> Result<DirectChatWriterKeyObservation> {
    let mut budget = ReadBudget::new();
    let mut known = keys(c, &mut budget)?.into_iter().collect::<BTreeSet<_>>();
    let retained_anchors = retained::observe(c, &mut known, &mut budget)?;
    let association_events = evidence::associations(c, &mut budget)?;
    retained::include_associations(&association_events, &mut known)?;
    let keys = known.into_iter().collect::<Vec<_>>();
    let mut heads = Vec::with_capacity(keys.len());
    let mut entries = Vec::with_capacity(keys.len());
    for name in &keys {
        let projection = record_hash(c, InventoryRecordKind::Projection, name, &mut budget)?;
        let inventory = inventory_row(c, "projection", name, &mut budget)?;
        let origin = inventory.as_ref().map(|v| v.2.as_str());
        let origin_state = command_state(c, origin, &mut budget)?;
        let first = edge_command(c, name, false)?;
        let latest = edge_command(c, name, true)?;
        let first_state = command_state(c, first.as_deref(), &mut budget)?;
        let latest_state = command_state(c, latest.as_deref(), &mut budget)?;
        entries.push(evidence::entry(c, name, &mut budget)?);
        heads.push(hex::encode(Sha256::digest(serde_json::to_vec(&(
            "direct-chat-writer-head-observation/v1",
            name,
            projection,
            inventory,
            origin_state,
            first_state,
            latest_state,
        ))?)));
    }
    let reservation_events = evidence::reservations(c, &mut budget)?;
    let (execution_projection, execution_state) = evidence::execution(c, &mut budget)?;
    budget.check()?;
    let mut result = DirectChatWriterKeyObservation {
        keys,
        heads,
        retained_anchors,
        entries,
        reservation_events,
        association_events,
        execution_projection,
        execution_state,
        seal: vec![],
    };
    result.seal = result.mac(key)?.finalize().into_bytes().to_vec();
    Ok(result)
}
pub(crate) fn validate_direct_chat_writer_keys_in(
    c: &Connection,
    key: &[u8; 32],
    observation: &DirectChatWriterKeyObservation,
) -> Result<()> {
    observation
        .mac(key)?
        .verify_slice(&observation.seal)
        .map_err(|_| Error::IntegrityFailed)?;
    if observe(c, key)?.seal != observation.seal {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
impl Store {
    /// Fixed domain only; union of indexed retained primary commands, current
    /// heads and retained projection inventory. 4096+1 refuses overflow. No
    /// clipping, arbitrary prefix, DISTINCT scan or owner/settlement inference.
    pub fn observe_direct_chat_writer_keys(
        &self,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<DirectChatWriterKeyObservation> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let value = observe(&tx, &self.key)?;
        tx.commit()?;
        Ok(value)
    }
    pub fn validate_direct_chat_writer_keys(
        &self,
        dispatch: &DispatchGuard<'_>,
        observation: &DirectChatWriterKeyObservation,
    ) -> Result<()> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        validate_direct_chat_writer_keys_in(&tx, &self.key, observation)?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "inventory_direct_chat_keys_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "inventory_direct_chat_evidence_tests.rs"]
mod evidence_tests;
