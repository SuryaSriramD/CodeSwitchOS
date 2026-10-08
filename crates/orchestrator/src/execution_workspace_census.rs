//! Known retained workspace source accounting, never physical settlement.
//! Current registry absence and terminal display phases cannot release owners.
use super::*;
use codeswitch_storage::{ExecutionContinuityOriginal, Projection, WorkspaceHeadObservation};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

#[path = "execution_workspace_lifecycle.rs"]
mod lifecycle;
#[path = "execution_workspace_preparation.rs"]
mod preparation;
#[path = "execution_workspace_publication.rs"]
mod publication;
#[path = "execution_workspace_resources.rs"]
mod resources;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceReservationKind {
    VolumeStorage,
    ManagedMount,
    ManagedRepository,
    ManagedDetach,
    Lifecycle,
    AssignmentPreparation,
    ValidationPreparation,
    IntegrationPreparation,
    DependencyConsumption,
    CapturePublication,
    WorkspaceObservation,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceReservationState {
    /// Exact retained original metadata exists. This does not establish an
    /// absent process, settled native effect, released writer or live owner.
    RecoveryRequired,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceReservationObservation {
    pub source_key: String,
    pub original_command_id: String,
    pub latest_revision: u64,
    pub kind: WorkspaceReservationKind,
    pub state: WorkspaceReservationState,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceReservationCensus {
    continuity: SharedExecutionContinuityState,
    reservations: Vec<WorkspaceReservationObservation>,
}
impl WorkspaceReservationCensus {
    /// Covers only the fixed workspace namespaces, with every original primary
    /// and companion write joined. This is not physical/live producer exclusion.
    pub fn original_write_coverage_complete(&self) -> bool {
        self.continuity == SharedExecutionContinuityState::Complete
    }
    pub fn continuity(&self) -> SharedExecutionContinuityState {
        self.continuity
    }
    pub fn reservations(&self) -> &[WorkspaceReservationObservation] {
        &self.reservations
    }
}
fn invalid() -> Error {
    Error::Permission(
        "Original workspace or volume source accounting is incomplete; recovery is required."
            .into(),
    )
}
fn require(value: bool) -> Result<()> {
    if value {
        Ok(())
    } else {
        Err(invalid())
    }
}
fn canonical<T: DeserializeOwned + Serialize>(value: &Value) -> Result<T> {
    let typed: T = serde_json::from_value(value.clone()).map_err(|_| invalid())?;
    require(serde_json::to_value(&typed).map_err(persistence)? == *value)?;
    Ok(typed)
}
fn encoded(value: &impl Serialize) -> Result<Value> {
    serde_json::to_value(value).map_err(persistence)
}
fn hash(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persistence)?)
    ))
}
fn text_hash(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}
fn derived_id(value: &str) -> Uuid {
    let hash = Sha256::digest(value.as_bytes());
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash[..16]);
    Uuid::from_bytes(bytes)
}
fn equal_except(a: &Value, b: &Value, fields: &[&str]) -> Result<()> {
    let mut a = a.as_object().ok_or_else(invalid)?.clone();
    let mut b = b.as_object().ok_or_else(invalid)?.clone();
    for field in fields {
        a.remove(*field);
        b.remove(*field);
    }
    require(a == b)
}
fn valid_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
}
fn identifier(value: &str) -> Result<Uuid> {
    let id = Uuid::parse_str(value).map_err(|_| invalid())?;
    require(!id.is_nil() && id.to_string() == value)?;
    Ok(id)
}
fn key_id(key: &str, prefix: &str) -> Result<Uuid> {
    identifier(key.strip_prefix(prefix).ok_or_else(invalid)?)
}
fn value_id(value: &Value) -> Result<Uuid> {
    identifier(value.as_str().ok_or_else(invalid)?)
}
fn field<'a>(value: &'a Value, key: &str) -> Result<&'a Value> {
    value.get(key).ok_or_else(invalid)
}
fn number(value: &Value, key: &str) -> Result<u64> {
    field(value, key)?
        .as_u64()
        .filter(|v| *v > 0 && *v <= i64::MAX as u64)
        .ok_or_else(invalid)
}
fn string<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    field(value, key)?.as_str().ok_or_else(invalid)
}
fn only_fields(value: &Value, keys: &[&str]) -> Result<()> {
    let object = value.as_object().ok_or_else(invalid)?;
    require(object.len() == keys.len() && keys.iter().all(|key| object.contains_key(*key)))
}
fn family(key: &str) -> bool {
    [
        "workspace.",
        "validation.workspace.",
        "integration.workspace.",
        "artifact.consumption.v1.",
    ]
    .iter()
    .any(|p| key.starts_with(p))
}
fn same_core(
    value: &Value,
    instance: &str,
    generation: &str,
    core: &ExecutionSnapshot,
) -> Result<()> {
    require(
        Some(value_id(field(value, instance)?)?) == core.core_instance
            && number(value, generation)? == core.core_generation,
    )
}
fn event(
    original: &ExecutionContinuityOriginal,
    index: usize,
    stream: &str,
    kind: &str,
    value: &Value,
) -> Result<()> {
    let row = original.events().get(index).ok_or_else(invalid)?;
    require(row.project_id == stream && row.kind == kind && row.payload == *value)
}
fn one_event(
    original: &ExecutionContinuityOriginal,
    stream: &str,
    kind: &str,
    value: &Value,
) -> Result<()> {
    require(original.events().len() == 1)?;
    event(original, 0, stream, kind, value)
}
fn fixed_event(kind: &str) -> bool {
    kind.starts_with("workspace.storage.")
        || kind.starts_with("workspace.mount.")
        || kind.starts_with("workspace.repository.")
        || matches!(
            kind,
            "managedDetachIntent"
                | "managedDetachObserved"
                | "allocationRegistered"
                | "lifecycleIntent"
                | "lifecycleObserved"
                | "lifecycleUnstartedCancelled"
                | "workspacePreparationCreated"
                | "workspacePreparationAdvanced"
                | "validationWorkspaceProgress"
                | "validationWorkspaceBound"
                | "integrationWorkspaceProgress"
                | "integrationWorkspaceBound"
                | "artifactConsumed"
                | "baselineCaptured"
                | "workspaceObservationIntent"
                | "workspaceObservationEvidenceExpected"
                | "workspaceEditedObserved"
        )
}

struct History {
    heads: BTreeMap<String, Projection>,
    writes: BTreeMap<String, Projection>,
    reservations: BTreeMap<String, WorkspaceReservationObservation>,
}
impl History {
    fn prior(&self, key: &str) -> Option<&Projection> {
        self.heads.get(key)
    }
    fn insert(&mut self, key: String, revision: u64, value: Value) -> Result<()> {
        require(
            revision
                == self
                    .heads
                    .get(&key)
                    .map_or(Ok(1), |p| p.revision.checked_add(1).ok_or_else(invalid))?,
        )?;
        if let Some(entry) = self.reservations.get_mut(&key) {
            entry.latest_revision = revision;
        }
        let projection = Projection { revision, value };
        require(
            self.writes
                .insert(key.clone(), projection.clone())
                .is_none(),
        )?;
        self.heads.insert(key, projection);
        Ok(())
    }
    fn primary(
        &mut self,
        original: &ExecutionContinuityOriginal,
        kind: Option<WorkspaceReservationKind>,
    ) -> Result<()> {
        self.insert(
            original.primary_key().into(),
            original.result().revision,
            original.projection().clone(),
        )?;
        if let Some(kind) = kind {
            let entry = self
                .reservations
                .entry(original.primary_key().into())
                .or_insert_with(|| WorkspaceReservationObservation {
                    source_key: original.primary_key().into(),
                    original_command_id: original.command_id().into(),
                    latest_revision: original.result().revision,
                    kind,
                    state: WorkspaceReservationState::RecoveryRequired,
                });
            require(entry.kind == kind)?;
            entry.latest_revision = original.result().revision;
        }
        Ok(())
    }
    fn require_value(&self, key: &str, value: &Value) -> Result<()> {
        require(self.heads.get(key).is_some_and(|p| &p.value == value))
    }
}

pub(crate) fn authenticate(
    captured: &ExecutionContinuityObservation,
    heads: &WorkspaceHeadObservation,
    session: &CoreSession,
) -> Result<WorkspaceReservationCensus> {
    let structural = super::authenticate(captured, session)?;
    require(captured.execution_projection() == heads.execution_projection())?;
    if structural.state() != SharedExecutionContinuityState::Complete {
        return Ok(WorkspaceReservationCensus {
            continuity: structural.state(),
            reservations: vec![],
        });
    }
    let mut history = History {
        heads: BTreeMap::new(),
        writes: BTreeMap::new(),
        reservations: BTreeMap::new(),
    };
    let mut before = ExecutionSnapshot::default();
    for transition in captured.transitions() {
        history.writes.clear();
        let original = transition.original();
        let after = if transition.changed() {
            native::decode(transition.after_projection())?
        } else {
            before.clone()
        };
        if family(original.primary_key()) {
            require(!transition.changed())?;
            let known = resources::step(&mut history, original, &before)?
                || lifecycle::step(&mut history, original, &before)?
                || preparation::step(&mut history, original, &before)?
                || publication::step(&mut history, original, &before)?;
            require(known)?;
        } else {
            require(!original.events().iter().any(|e| fixed_event(&e.kind)))?;
        }
        let writes: Vec<_> = original
            .projection_writes()
            .iter()
            .filter(|w| family(w.key()))
            .collect();
        require(writes.len() == history.writes.len())?;
        for write in writes {
            let expected = history.writes.get(write.key()).ok_or_else(invalid)?;
            require(
                write.is_primary() == (write.key() == original.primary_key())
                    && write.before_revision().checked_add(1) == Some(expected.revision)
                    && write.after_revision() == expected.revision
                    && write.matches_after(expected).map_err(persistence)?,
            )?;
        }
        before = after;
    }
    require(heads.entries().len() == history.heads.len())?;
    for entry in heads.entries() {
        // Membership is mandatory: an unrelated inventory-only None must never
        // balance the missing current head of another original operation.
        let expected = history.heads.get(entry.key()).ok_or_else(invalid)?;
        require(entry.projection() == Some(expected))?;
    }
    Ok(WorkspaceReservationCensus {
        continuity: SharedExecutionContinuityState::Complete,
        reservations: history.reservations.into_values().collect(),
    })
}

#[cfg(test)]
#[path = "execution_workspace_tests.rs"]
mod tests;
