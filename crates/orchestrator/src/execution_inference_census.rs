//! Worker/supervisor resource history, never original-owner reconstruction.
//! Dense original P/Q evidence and fixed current heads are both mandatory.
use super::*;
use crate::admission::{AdmissionSnapshot, AdmissionState, AdmissionSubject, AdmittedAttempt};
use codeswitch_storage::{ExecutionContinuityOriginal, InferenceHeadObservation, Projection};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[path = "execution_inference_admission.rs"]
mod admission;
#[path = "execution_inference_history.rs"]
mod history;
#[path = "execution_inference_records.rs"]
mod records;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InferenceReservationKind {
    Worker,
    Supervisor,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InferenceReservationState {
    Held,
    RecoveryRequired,
    Released,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InferenceReservationObservation {
    pub run_id: Uuid,
    pub kind: InferenceReservationKind,
    pub state: InferenceReservationState,
}
/// Historical classification only. Live producer exclusion remains separate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InferenceReservationCensus {
    continuity: SharedExecutionContinuityState,
    reservations: Vec<InferenceReservationObservation>,
}
impl InferenceReservationCensus {
    pub fn continuity(&self) -> SharedExecutionContinuityState {
        self.continuity
    }
    pub fn reservations(&self) -> &[InferenceReservationObservation] {
        &self.reservations
    }
}
fn invalid() -> Error {
    Error::Permission(
        "Original worker or supervisor ownership is incomplete; recovery is required.".into(),
    )
}
fn require(condition: bool) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(invalid())
    }
}
fn uuid(value: &Value) -> Result<Uuid> {
    let text = value.as_str().ok_or_else(invalid)?;
    let id = Uuid::parse_str(text).map_err(|_| invalid())?;
    require(!id.is_nil() && id.to_string() == text)?;
    Ok(id)
}
fn canonical<T: DeserializeOwned + Serialize>(value: &Value) -> Result<T> {
    let typed: T = serde_json::from_value(value.clone()).map_err(|_| invalid())?;
    require(serde_json::to_value(&typed).map_err(persistence)? == *value)?;
    Ok(typed)
}
fn hash(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persistence)?)
    ))
}
struct AdmissionOrigin {
    attempt: AdmittedAttempt,
    event_sequence: u64,
}
fn family(key: &str) -> bool {
    key == crate::admission::KEY
        || [
            "worker.request.v1.",
            "worker.request.command.v1.",
            "supervisor.request.v1.",
            "native.worker.setup.v1:",
            "native.dispatch.v1.",
            "supervisor.native.setup.v1.",
            "supervisor.native.evidence.v1.",
        ]
        .iter()
        .any(|prefix| key.starts_with(prefix))
}
fn family_event(kind: &str) -> bool {
    matches!(
        kind,
        "assignmentWorkerPrepared"
            | "supervisorRequestPrepared"
            | "nativeWorkerSetupPrepared"
            | "nativeWorkerFramePrepared"
            | "nativeDispatchObserved"
            | "supervisorSetupIntent"
            | "supervisorNativeObserved"
            | "inferenceAdmitted"
            | "transportSubmissionClaimed"
            | "admissionReservationReconciled"
            | "conversationInferenceAdmitted"
            | "conversationSubmissionClaimed"
    )
}
fn event(
    original: &ExecutionContinuityOriginal,
    project: &str,
    kind: &str,
    payload: &Value,
) -> Result<()> {
    require(original.events().len() == 1)?;
    let e = &original.events()[0];
    require(e.project_id == project && e.kind == kind && e.payload == *payload)
}

pub(crate) fn authenticate(
    captured: &ExecutionContinuityObservation,
    heads: &InferenceHeadObservation,
    session: &CoreSession,
) -> Result<InferenceReservationCensus> {
    let structural = super::authenticate(captured, session)?;
    require(captured.execution_projection() == heads.execution_projection())?;
    if structural.state() != SharedExecutionContinuityState::Complete {
        return Ok(InferenceReservationCensus {
            continuity: structural.state(),
            reservations: vec![],
        });
    }
    let mut expected_heads: BTreeMap<String, Projection> = BTreeMap::new();
    let mut families: BTreeMap<String, Vec<&ExecutionContinuityOriginal>> = BTreeMap::new();
    let mut before = ExecutionSnapshot::default();
    let mut admissions = AdmissionSnapshot::default();
    let mut admitted = BTreeMap::new();
    for transition in captured.transitions() {
        let original = transition.original();
        let after = if transition.changed() {
            native::decode(transition.after_projection())?
        } else {
            before.clone()
        };
        if transition.changed() && matches!(original.primary_key(), KEY | crate::admission::KEY) {
            if let Some(operation) = original
                .events()
                .iter()
                .find(|e| e.kind == "executionAuthorityChanged")
                .and_then(|e| e.payload.get("operation"))
            {
                history::transition(&before, &after, operation)?;
            }
        }
        let relevant = family(original.primary_key());
        authenticate_writes(original)?;
        require(relevant || !original.events().iter().any(|e| family_event(&e.kind)))?;
        if relevant {
            // A locator is a companion of the original worker intent, never an
            // independent primary that may silently replace that association.
            require(
                !original
                    .primary_key()
                    .starts_with("worker.request.command.v1."),
            )?;
            if let Some(core) = original.projection().get("coreInstance") {
                require(
                    Some(uuid(core)?) == before.core_instance
                        && original.projection().get("coreGeneration")
                            == Some(&json!(before.core_generation)),
                )?;
            }
            let prior = expected_heads
                .get(original.primary_key())
                .map_or(0, |p| p.revision);
            require(original.result().revision == prior.checked_add(1).ok_or_else(invalid)?)?;
            expected_heads.insert(
                original.primary_key().into(),
                Projection {
                    revision: original.result().revision,
                    value: original.projection().clone(),
                },
            );
            families
                .entry(original.primary_key().into())
                .or_default()
                .push(original);
            if original.primary_key() == crate::admission::KEY {
                let next: AdmissionSnapshot = canonical(original.projection())?;
                admission::step(&admissions, &next, &before, &after, original, &mut admitted)?;
                admissions = next;
            }
        }
        before = after;
    }
    let mut runs = BTreeSet::new();
    let mut prepared_runs = BTreeSet::new();
    for (key, originals) in &families {
        if key == crate::admission::KEY {
            continue;
        }
        if key.starts_with("worker.request.v1.") || key.starts_with("supervisor.request.v1.") {
            let run = uuid(
                originals[0]
                    .projection()
                    .pointer("/view/runId")
                    .ok_or_else(invalid)?,
            )?;
            require(prepared_runs.insert(run))?;
        }
        records::family(
            key,
            originals,
            &families,
            &before,
            &admitted,
            &mut expected_heads,
            &mut runs,
        )?;
    }
    require(heads.entries().len() == expected_heads.len())?;
    for entry in heads.entries() {
        let expected = expected_heads.get(entry.key()).ok_or_else(invalid)?;
        require(entry.projection() == Some(expected))?;
    }
    // Preparation/setup/evidence cannot outlive a missing execution owner. The
    // independently complete all-P chain supplies owners without preparation too.
    for run in runs {
        require(before.runs.contains_key(&run) || before.supervisor_runs.contains_key(&run))?;
    }
    let unresolved: BTreeSet<_> = admissions
        .attempts
        .values()
        .filter(|a| a.state != AdmissionState::Reconciled)
        .filter(|a| !matches!(a.subject, AdmissionSubject::Conversation { .. }))
        .map(|a| a.subject.run_id())
        .collect();
    let mut reservations = vec![];
    for run in before.runs.values() {
        let state = if unresolved.contains(&run.id)
            || run.lease.state == LeaseState::ReconciliationRequired
            || run
                .actions
                .values()
                .any(|a| a.state == ExecutionActionState::Unknown)
        {
            InferenceReservationState::RecoveryRequired
        } else if run.lease.state == LeaseState::Released {
            require(
                run.release_evidence.is_some() && run.actions.values().all(|a| a.state.terminal()),
            )?;
            InferenceReservationState::Released
        } else {
            require(run.lease.admitted_core_generation == before.core_generation)?;
            InferenceReservationState::Held
        };
        reservations.push(InferenceReservationObservation {
            run_id: run.id,
            kind: InferenceReservationKind::Worker,
            state,
        });
    }
    for run in before.supervisor_runs.values() {
        let state = if unresolved.contains(&run.id)
            || run.state == SupervisorRunState::ReconciliationRequired
            || run
                .actions
                .values()
                .any(|a| a.state == ExecutionActionState::Unknown)
        {
            InferenceReservationState::RecoveryRequired
        } else if run.state == SupervisorRunState::Closed {
            require(
                run.close_evidence.is_some() && run.actions.values().all(|a| a.state.terminal()),
            )?;
            InferenceReservationState::Released
        } else {
            require(run.admitted_core_generation == before.core_generation)?;
            InferenceReservationState::Held
        };
        reservations.push(InferenceReservationObservation {
            run_id: run.id,
            kind: InferenceReservationKind::Supervisor,
            state,
        });
    }
    reservations.sort_by_key(|v| v.run_id);
    Ok(InferenceReservationCensus {
        continuity: SharedExecutionContinuityState::Complete,
        reservations,
    })
}

/// Exact storage-derived writes are mandatory even for a foreign primary. A
/// removed hidden companion must not vanish from the native namespace union.
fn authenticate_writes(original: &ExecutionContinuityOriginal) -> Result<()> {
    let mut expected = BTreeMap::new();
    if family(original.primary_key()) {
        expected.insert(
            original.primary_key().to_owned(),
            Projection {
                revision: original.result().revision,
                value: original.projection().clone(),
            },
        );
        if original.primary_key().starts_with("worker.request.v1.")
            && original.result().revision == 1
        {
            let first: crate::worker_request::Record = canonical(original.projection())?;
            let key = format!(
                "worker.request.command.v1.{:x}",
                Sha256::digest(first.command.command_id.as_bytes())
            );
            require(
                expected
                    .insert(
                        key,
                        Projection {
                            revision: 1,
                            value: serde_json::to_value(&first.command).map_err(persistence)?,
                        },
                    )
                    .is_none(),
            )?;
        }
    }
    let writes: Vec<_> = original
        .projection_writes()
        .iter()
        .filter(|w| family(w.key()))
        .collect();
    require(writes.len() == expected.len())?;
    for write in writes {
        let expected = expected.get(write.key()).ok_or_else(invalid)?;
        require(
            write.is_primary() == (write.key() == original.primary_key())
                && write.before_revision().checked_add(1) == Some(expected.revision)
                && write.after_revision() == expected.revision
                && write.matches_after(expected).map_err(persistence)?,
        )?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "execution_inference_tests.rs"]
mod tests;
