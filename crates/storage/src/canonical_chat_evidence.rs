//! Format-2 canonical native transport observations. The fixed compatibility
//! original and first receipt are one transaction. These are non-content
//! historical facts, never an inference permit or restored native output owner.
use super::*;
use crate::commit_engine::{
    execution_receipts::{self, original_companion},
    PreparedCommit,
};
const CONTROL: &str = "native.canonical-chat-evidence.v2";
const ACTIVATION: &str = "native-canonical-chat-evidence:v2:activation";
const FORMAT_NAME: &str = "canonical_chat_evidence";
const MAX_NATIVE_RECEIPT: usize = 64 * 1024;
/// Both legacy provider evidence and the closed native transport codec are read.
pub const SUPPORTED_CANONICAL_CHAT_EVIDENCE_FORMATS: u64 = (1 << 1) | (1 << 2);
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Activation {
    format: u32,
    evidence_key: String,
    evidence_command: String,
    evidence_fingerprint: String,
}
/// Only this fixed publisher can admit the reserved first-activation original
/// or a new typed transport event to the shared transactional receipt engine.
pub(crate) struct Permit {
    fingerprint: String,
}
pub(crate) fn check_reserved(
    key: &str,
    command: &str,
    events: &[NewEvent],
    updates: &[&ProjectionUpdate],
    fingerprint: &str,
    permit: Option<&Permit>,
) -> Result<()> {
    let reserved = key == CONTROL
        || command == ACTIVATION
        || updates.iter().any(|u| u.key == CONTROL)
        || events.iter().any(|e| {
            e.kind == "ordinaryChatEvidence"
                && e.payload.pointer("/data/kind").and_then(Value::as_str)
                    == Some("nativeTransportBatch")
        });
    if reserved != permit.is_some() || permit.is_some_and(|p| p.fingerprint != fingerprint) {
        return Err(Error::InvalidInput);
    }
    Ok(())
}
fn app() -> InventoryAttribution {
    InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    }
}
fn inventory() -> CommitInventory {
    CommitInventory {
        primary: app(),
        command: app(),
        events: vec![],
        companions: Default::default(),
    }
}
struct Budget {
    at: std::time::Instant,
    bytes: usize,
}
impl Budget {
    fn new() -> Self {
        Self {
            at: std::time::Instant::now(),
            bytes: 0,
        }
    }
    fn charge(&mut self, n: usize) -> Result<()> {
        self.bytes = self.bytes.checked_add(n).ok_or(Error::InvalidInput)?;
        if self.bytes > 32 * 1024 * 1024 || self.at.elapsed() > Duration::from_secs(5) {
            return Err(Error::InvalidInput);
        }
        evidence_read_budget::charge(n).map_err(Into::into)
    }
}
fn bounded_text(
    row: &rusqlite::Row<'_>,
    column: usize,
    maximum: usize,
) -> rusqlite::Result<String> {
    let value = row.get_ref(column)?.as_str()?;
    if value.len() > maximum {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(value.to_owned())
}
fn fixed_projection(
    c: &Connection,
    key: &[u8; 32],
    name: &str,
    command: &str,
    b: &mut Budget,
) -> Result<Projection> {
    // The activation and each exact transport receipt are historical originals.
    // Later valid provider/native evidence may own this shared mutable head.
    // Precharge the original without requiring its primary to remain current;
    // the inventory and protected P/Q/private checks below remain mandatory.
    original_companion::charge_original(c, name, command, &mut |n| b.charge(n))?;
    let proof = inventory::authenticated_command_projection_in(c, name, command)?
        .ok_or(Error::IntegrityFailed)?;
    let projection = Projection {
        revision: proof.result.revision,
        value: proof.projection,
    };
    original_companion::authenticate_primary(c, key, name, command, &projection, &mut |n| {
        b.charge(n)
    })?;
    Ok(projection)
}
fn witness(c: &Connection, name: &str, command: &str, b: &mut Budget) -> Result<bool> {
    b.charge(512)?;
    if c.query_row(
        "SELECT EXISTS(SELECT 1 FROM commands WHERE command_id=?1)",
        [command],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(true);
    }
    execution_receipts::fixed_original_evidence_present(c, name, command, &mut |n| b.charge(n))
}
/// Rechecked on opening, restore and every native transport publication/read.
/// An old format with a retained activation witness is damaged, never unused.
pub(crate) fn verify(c: &Connection, key: &[u8; 32]) -> Result<i64> {
    let version: Option<i64> = c
        .query_row(
            "SELECT version FROM storage_format_versions WHERE format=?1",
            [FORMAT_NAME],
            |r| r.get(0),
        )
        .optional()?;
    let mut b = Budget::new();
    let occupied = witness(c, CONTROL, ACTIVATION, &mut b)?;
    match version {
        Some(1) if !occupied => {
            if c.query_row("SELECT EXISTS(SELECT 1 FROM projections WHERE projection_key=?1) OR EXISTS(SELECT 1 FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1)",[CONTROL],|r|r.get::<_,bool>(0))? {return Err(Error::IntegrityFailed)}
            Ok(1)
        }
        Some(2) if occupied => {
            let projection = fixed_projection(c, key, CONTROL, ACTIVATION, &mut b)?;
            let activation: Activation = serde_json::from_value(projection.value.clone())?;
            if projection.revision != 1 || activation.format != 2 {
                return Err(Error::IntegrityFailed);
            }
            let control: Option<(u64, String)> = c
                .query_row(
                    "SELECT revision,value_json FROM projections WHERE projection_key=?1",
                    [CONTROL],
                    |r| Ok((r.get(0)?, bounded_text(r, 1, MAX_NATIVE_RECEIPT)?)),
                )
                .optional()?;
            let Some((revision, value)) = control else {
                return Err(Error::IntegrityFailed);
            };
            b.charge(value.len())?;
            if revision != 1 || serde_json::from_str::<Value>(&value)? != projection.value {
                return Err(Error::IntegrityFailed);
            }
            let first = fixed_projection(
                c,
                key,
                &activation.evidence_key,
                &activation.evidence_command,
                &mut b,
            )?;
            b.charge(512)?;
            let fingerprint: String = c.query_row(
                "SELECT request_hash FROM commands WHERE command_id=?1",
                [&activation.evidence_command],
                |r| bounded_text(r, 0, 64),
            )?;
            if fingerprint != activation.evidence_fingerprint
                || first.value.get("format") != Some(&Value::from(2))
            {
                return Err(Error::IntegrityFailed);
            }
            validate_identity(
                &activation.evidence_key,
                &activation.evidence_command,
                &first.value,
            )?;
            b.charge(0)?;
            Ok(2)
        }
        _ => Err(Error::IntegrityFailed),
    }
}
fn validate_identity(name: &str, command: &str, value: &Value) -> Result<(Uuid, Uuid, Uuid)> {
    let conversation = name
        .strip_prefix("ordinary-chat.evidence.v1:")
        .and_then(|v| Uuid::parse_str(v).ok())
        .filter(|v| !v.is_nil())
        .ok_or(Error::InvalidInput)?;
    let original = command
        .strip_prefix("ordinary-chat.evidence:")
        .and_then(|v| Uuid::parse_str(v).ok())
        .filter(|v| !v.is_nil())
        .ok_or(Error::InvalidInput)?;
    let receipt = value.get("receipt").ok_or(Error::InvalidInput)?;
    let project = receipt
        .get("projectId")
        .and_then(Value::as_str)
        .and_then(|v| Uuid::parse_str(v).ok())
        .filter(|v| !v.is_nil())
        .ok_or(Error::InvalidInput)?;
    if name != format!("ordinary-chat.evidence.v1:{conversation}")
        || command != format!("ordinary-chat.evidence:{original}")
        || receipt.get("commandId") != Some(&Value::from(original.to_string()))
        || receipt.get("conversationId") != Some(&Value::from(conversation.to_string()))
    {
        return Err(Error::InvalidInput);
    }
    Ok((project, conversation, original))
}
impl Store {
    /// Native adapter entry point only: the caller must already retain the exact
    /// consumed batch and this fixed AppendChatEvidence original. No dispatch or
    /// acknowledgment authority is returned by this persistence operation.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_native_transport_evidence_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        name: &str,
        expected_revision: u64,
        command: &str,
        value: &Value,
        events: &[NewEvent],
        guards: &[ProjectionGuard],
        attribution: &CommitInventory,
    ) -> Result<CommitResult> {
        self.commit_native_transport_evidence_observed(
            gate,
            name,
            expected_revision,
            command,
            value,
            events,
            guards,
            attribution,
            &mut |_| Ok(()),
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn commit_native_transport_evidence_observed(
        &self,
        gate: &DispatchGuard<'_>,
        name: &str,
        expected_revision: u64,
        command: &str,
        value: &Value,
        events: &[NewEvent],
        guards: &[ProjectionGuard],
        attribution: &CommitInventory,
        observer: &mut impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<CommitResult> {
        self.validate_dispatch_guard(gate)?;
        let (project, conversation, original) = validate_identity(name, command, value)?;
        let expected_owner = InventoryOwnership {
            application: true,
            projects: vec![project.to_string()],
        };
        if value.get("format") != Some(&Value::from(2))
            || events.len() != 1
            || guards.is_empty()
            || guards.len() > 16
            || !guards
                .iter()
                .any(|g| g.key == "execution.authority.v1" && g.expected_revision > 0)
            || !guards
                .iter()
                .any(|g| g.key == format!("project.lifecycle.v1.{project}"))
            || attribution.primary.ownership != expected_owner
            || attribution.command.ownership != expected_owner
            || attribution.events.len() != 1
            || attribution.events[0].ownership != expected_owner
            || !attribution.primary.resources.is_empty()
            || !attribution.command.resources.is_empty()
            || !attribution.events[0].resources.is_empty()
            || !attribution.companions.is_empty()
        {
            return Err(Error::InvalidInput);
        }
        let event = &events[0];
        if event.kind != "ordinaryChatEvidence"
            || event.project_id != project.to_string()
            || event.payload.get("format") != Some(&Value::from(2))
            || event.payload.get("commandId") != Some(&Value::from(original.to_string()))
            || event.payload.pointer("/identity/projectId")
                != Some(&Value::from(project.to_string()))
            || event.payload.pointer("/identity/conversationId")
                != Some(&Value::from(conversation.to_string()))
            || event.payload.pointer("/data/kind").and_then(Value::as_str)
                != Some("nativeTransportBatch")
            || event.payload.pointer("/raw/status").and_then(Value::as_str) != Some("omitted")
            || serde_json::to_vec(value)?.len() + serde_json::to_vec(&event.payload)?.len()
                > MAX_NATIVE_RECEIPT
        {
            return Err(Error::InvalidInput);
        }
        let batch = PreparedCommit::new(
            name,
            expected_revision,
            command,
            value,
            events,
            &[],
            guards,
            Some(attribution),
            0,
        )?;
        let batch_fingerprint = batch.namespace_fingerprint().to_owned();
        let batch = batch.with_canonical(Permit {
            fingerprint: batch_fingerprint.clone(),
        });
        let mut c = self.lock()?;
        let before = namespace_initialization::current::stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version = verify(&tx, &self.key)?;
        let activation = Activation {
            format: 2,
            evidence_key: name.into(),
            evidence_command: command.into(),
            evidence_fingerprint: batch_fingerprint,
        };
        let activation_value = serde_json::to_value(&activation)?;
        let activation_inventory = inventory();
        let control = PreparedCommit::new(
            CONTROL,
            0,
            ACTIVATION,
            &activation_value,
            &[],
            &[],
            &[],
            Some(&activation_inventory),
            0,
        )?;
        batch.check_batch_dependencies(&[&control])?;
        let result = batch.apply(&tx, &self.key, observer)?;
        if version == 1 {
            if result.duplicate {
                return Err(Error::IntegrityFailed);
            }
            let permit = Permit {
                fingerprint: control.namespace_fingerprint().into(),
            };
            if control
                .with_canonical(permit)
                .apply(&tx, &self.key, observer)?
                .duplicate
            {
                return Err(Error::IntegrityFailed);
            }
            if tx.execute(
                "UPDATE storage_format_versions SET version=2 WHERE format=?1 AND version=1",
                [FORMAT_NAME],
            )? != 1
            {
                return Err(Error::IntegrityFailed);
            }
        }
        verify(&tx, &self.key)?;
        observer(observation::CommitBoundary::BeforeCommit)?;
        tx.commit()?;
        if !result.duplicate {
            if version == 1 {
                self.advance_namespace_cache_after_native_batch(&c, before, &[command, ACTIVATION]);
            } else {
                self.advance_namespace_cache_after_native_commit(&c, before, command);
            }
        }
        observer(observation::CommitBoundary::Committed)?;
        Ok(result)
    }
    /// The original protected receipt is required before a native consumer can
    /// acknowledge a held output batch. Missing public records never mean fresh.
    pub fn authenticate_native_transport_evidence_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        name: &str,
        command: &str,
        projection: &Projection,
    ) -> Result<()> {
        self.validate_dispatch_guard(gate)?;
        self.authenticate_native_transport_evidence(name, command, projection)
    }
    /// Historical authentication only. Current scope/access is checked by the
    /// native reader holding its dispatch guard; this grants no current permit.
    pub fn authenticate_native_transport_evidence(
        &self,
        name: &str,
        command: &str,
        projection: &Projection,
    ) -> Result<()> {
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        if verify(&tx, &self.key)? != 2 {
            return Err(Error::IntegrityFailed);
        }
        validate_identity(name, command, &projection.value)?;
        let mut b = Budget::new();
        if fixed_projection(&tx, &self.key, name, command, &mut b)? != *projection {
            return Err(Error::IntegrityFailed);
        }
        b.charge(0)?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "canonical_chat_evidence_tests.rs"]
pub(crate) mod tests;
