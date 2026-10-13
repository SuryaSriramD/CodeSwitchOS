//! Closed compatibility fence for memory-aware future-turn admission. The
//! activation and first genuine control are one native transaction. No marker,
//! restored receipt, or historical control grants inference authority.
use super::*;
pub(super) const KEY: &str = "learning.memory.controls-activation.v1";
pub(super) const COMMAND: &str = "learning-memory-controls:v1:activation";
const FORMAT: &str = "conversation_admission";
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Activation {
    format: u32,
    project: Uuid,
    proposal: Uuid,
    original: Uuid,
    control_digest: String,
    guards: Vec<ProjectionGuard>,
}
fn record(control: &memory::NativeMemoryControlRecord) -> Result<Activation> {
    control.validate()?;
    if control.revision != 1 {
        return Err(Error::IntegrityFailed);
    }
    let mut guards = control.guards.clone();
    guards.push(ProjectionGuard {
        key: NativeNamespaceSelection::LearningMemoryControl {
            project: control.project,
            proposal: control.proposal,
        }
        .selected()?,
        expected_revision: 1,
    });
    guards.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(Activation {
        format: 1,
        project: control.project,
        proposal: control.proposal,
        original: control.original,
        control_digest: control.digest()?,
        guards,
    })
}
fn inventory() -> CommitInventory {
    CommitInventory {
        primary: app(),
        command: app(),
        companions: Default::default(),
        events: vec![],
    }
}
fn occupied(c: &Connection, budget: &mut Budget) -> Result<bool> {
    execution_receipts::fixed_original_evidence_present(c, KEY, COMMAND, &mut |n| budget.charge(n))
}
/// Formats 1/3 omit memory activation; any fixed witness forbids that state.
/// Formats 2/4 require the actual original first control and full fixed recipe.
pub(crate) fn verify(c: &Connection, key: &[u8; 32]) -> Result<bool> {
    let mut budget = Budget::new();
    budget.charge(4096)?;
    let format: i64 = c.query_row(
        "SELECT version FROM storage_format_versions WHERE format=?1",
        [FORMAT],
        |r| r.get(0),
    )?;
    if matches!(format, 1 | 3) {
        if occupied(c, &mut budget)? {
            return Err(Error::IntegrityFailed);
        }
        return Ok(false);
    }
    if !matches!(format, 2 | 4) {
        return Err(Error::IntegrityFailed);
    }
    original_companion::charge_original(c, KEY, COMMAND, &mut |n| budget.charge(n))?;
    let original = inventory::authenticated_command_projection_in(c, KEY, COMMAND)?
        .ok_or(Error::IntegrityFailed)?;
    let saved: Activation = serde_json::from_value(original.projection.clone())?;
    if saved.format != 1 || original.result.revision != 1 || original.ownership != app().ownership {
        return Err(Error::IntegrityFailed);
    }
    let selected = NativeNamespaceSelection::LearningMemoryControl {
        project: saved.project,
        proposal: saved.proposal,
    };
    let name = selected.selected()?;
    let command = selected.command(saved.original)?;
    original_companion::charge_original(c, &name, &command, &mut |n| budget.charge(n))?;
    let control = inventory::authenticated_command_projection_in(c, &name, &command)?
        .ok_or(Error::IntegrityFailed)?;
    let value: memory::NativeMemoryControlRecord =
        serde_json::from_value(control.projection.clone())?;
    if control.result.revision != 1
        || control.ownership != InventoryOwnership::project(saved.project.to_string())
        || record(&value)? != saved
    {
        return Err(Error::IntegrityFailed);
    }
    original_companion::authenticate_primary(
        c,
        key,
        &name,
        &command,
        &Projection {
            revision: 1,
            value: control.projection,
        },
        &mut |n| budget.charge(n),
    )?;
    let value = serde_json::to_value(&saved)?;
    let inventory = inventory();
    let prepared = PreparedCommit::new(
        KEY,
        0,
        COMMAND,
        &value,
        &[],
        &[],
        &saved.guards,
        Some(&inventory),
        0,
    )?;
    budget.charge(prepared.commit_bytes)?;
    execution_receipts::authenticate_guarded_witness_charged(c, key, &prepared, &mut |n| {
        budget.charge(n)
    })?;
    // Public head is a locator; both its exact value and original remain required.
    let head: Option<(u64, String)> = c
        .query_row(
            "SELECT revision,value_json FROM projections WHERE projection_key=?1",
            [KEY],
            |r| Ok((r.get(0)?, bounded_text(r, 1, 16384)?)),
        )
        .optional()?;
    let Some((revision, json)) = head else {
        return Err(Error::IntegrityFailed);
    };
    if revision != 1 || serde_json::from_str::<Value>(&json)? != value {
        return Err(Error::IntegrityFailed);
    }
    budget.charge(0)?;
    Ok(true)
}
pub(super) fn publish(
    c: &rusqlite::Transaction<'_>,
    key: &[u8; 32],
    control: &memory::NativeMemoryControlRecord,
    observer: &mut impl FnMut(observation::CommitBoundary) -> Result<()>,
) -> Result<bool> {
    // A combined marker is meaningful only when the independent provider bit
    // already has its exact protected original. Never upgrade a forged 3 to 4.
    provider_connections::verify(c, key)?;
    if verify(c, key)? {
        return Ok(false);
    }
    let saved = record(control)?;
    let value = serde_json::to_value(&saved)?;
    let inventory = inventory();
    let prepared = PreparedCommit::new(
        KEY,
        0,
        COMMAND,
        &value,
        &[],
        &[],
        &saved.guards,
        Some(&inventory),
        0,
    )?;
    let permit = Permit {
        fingerprint: prepared.namespace_fingerprint().into(),
    };
    if prepared
        .with_namespace(permit)
        .apply(c, key, observer)?
        .duplicate
    {
        return Err(Error::IntegrityFailed);
    }
    if c.execute(
        "UPDATE storage_format_versions SET version=CASE version WHEN 1 THEN 2 WHEN 3 THEN 4 END WHERE format=?1 AND version IN (1,3)",
        [FORMAT],
    )? != 1
    {
        return Err(Error::IntegrityFailed);
    }
    if !verify(c, key)? {
        return Err(Error::IntegrityFailed);
    }
    Ok(true)
}
impl Store {
    /// Historical compatibility observation only; does not warm current sources
    /// or issue context, promotion, reviewer, or dispatch authority.
    pub fn learning_memory_controls_activated_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
    ) -> Result<bool> {
        self.validate_dispatch_guard(gate)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let ready = verify(&tx, &self.key)?;
        tx.commit()?;
        Ok(ready)
    }
}
