//! Read-only SCM membership from a complete captured retained family. Neither
//! a current aggregate nor a serialized operation is native process authority.
use super::*;
use codeswitch_storage::{
    CapturedNativeCommand, InventoryOwnership, NativeCommandEvidence, NativeLatestEvidence,
    ScmOperationKeyObservation,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScmReservationState {
    RejectedBeforeReservation,
    Released,
    Held,
    RecoveryRequired,
}

/// Historical classification only; cannot be exchanged for a live Git owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScmReservationObservation {
    pub request_id: Uuid,
    pub project_id: Uuid,
    pub state: ScmReservationState,
}

fn require(value: bool) -> Result<()> {
    if value {
        Ok(())
    } else {
        Err(invalid())
    }
}

fn captured_record(proof: &CapturedNativeCommand, id: Uuid) -> Result<Record> {
    let record: Record =
        serde_json::from_value(proof.proof().projection.clone()).map_err(persist)?;
    let ownership = InventoryOwnership::project(record.view.project_id.to_string());
    require(
        !record.view.project_id.is_nil()
            && record.revision > 0
            && record.revision == proof.proof().result.revision
            && record.command_id == command(id, record.revision)
            && record.command_id == proof.command_id()
            && proof.proof().ownership == ownership
            && *proof.projection_ownership() == ownership
            && record.request.request_id == id
            && record.view.request_id == id
            && record.view.project_id == record.request.scope.expected_project_id
            && record.view.repository_id == record.request.scope.repository_id
            && !record.core_instance.is_nil()
            && record.core_generation > 0
            && request_digest(&record.request)? == record.request_digest
            && action_kind(&record.request)? == record.view.kind
            && proof.events().len() == 1,
    )?;
    let captured = &proof.events()[0];
    let event = captured.event();
    require(
        captured.schema_version() == 1
            && captured.ownership() == Some(&ownership)
            && event.project_id == record.view.project_id.to_string()
            && event.payload == serde_json::to_value(&record.view).map_err(persist)?
            && if record.owner.is_none() {
                record.revision == 1
                    && event.kind == "sourceControlRejected"
                    && record.stage == Stage::Finished
                    && record.view.phase == ScmOperationPhase::Failed
                    && record.view.finished_at.is_some()
                    && record.view.reconciliation.is_none()
                    && record.preimage.is_none()
            } else {
                matches!(
                    event.kind.as_str(),
                    "sourceControlOperation" | "sourceControlReconciliation"
                ) && (record.revision != 1 || event.kind == "sourceControlOperation")
            },
    )?;
    Ok(record)
}

fn immutable(original: &Record, next: &Record) -> Result<()> {
    require(
        serde_json::to_value(&original.request).map_err(persist)?
            == serde_json::to_value(&next.request).map_err(persist)?
            && original.request_digest == next.request_digest
            && original.core_instance == next.core_instance
            && original.core_generation == next.core_generation
            && original.owner == next.owner
            && serde_json::to_value(&original.preimage).map_err(persist)?
                == serde_json::to_value(&next.preimage).map_err(persist)?
            && original.view.request_id == next.view.request_id
            && original.view.project_id == next.view.project_id
            && original.view.repository_id == next.view.repository_id
            && original.view.kind == next.view.kind
            && original.view.started_at == next.view.started_at,
    )
}

fn transition(previous: &Record, next: &Record, event_kind: &str) -> Result<()> {
    require(next.revision == previous.revision + 1)?;
    match (&previous.stage, &next.stage) {
        (Stage::Intent, Stage::Started) => require(
            event_kind == "sourceControlOperation"
                && next.view.phase == ScmOperationPhase::Running
                && next.view.finished_at.is_none()
                && next.view.reconciliation.is_none(),
        ),
        (Stage::Intent | Stage::Started, Stage::Finished) => require(
            event_kind == "sourceControlOperation"
                && next.view.phase != ScmOperationPhase::Running
                && (previous.stage != Stage::Intent
                    || next.view.phase != ScmOperationPhase::Succeeded)
                && next.view.finished_at.is_some()
                && next.view.reconciliation.is_none(),
        ),
        (Stage::Finished, Stage::Finished) => {
            let mut without_findings = next.view.clone();
            without_findings.reconciliation = previous.view.reconciliation.clone();
            require(
                event_kind == "sourceControlReconciliation"
                    && previous.view.phase == ScmOperationPhase::Unknown
                    && without_findings == previous.view
                    && next.view.reconciliation.as_ref().is_some_and(|r| {
                        !r.evidence.settlement_verified
                            && r.evidence.evidence_digest.len() == 64
                            && r.evidence
                                .evidence_digest
                                .bytes()
                                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
                    }),
            )
        }
        _ => Err(invalid()),
    }
}

pub(crate) fn authenticate(
    captured: &ScmOperationKeyObservation,
    state: &execution::ExecutionSnapshot,
) -> Result<Vec<ScmReservationObservation>> {
    let mut seen = BTreeSet::new();
    let mut admitted = BTreeSet::new();
    let mut events = BTreeMap::new();
    let mut observations = Vec::new();
    require(
        captured.event_coverage_complete() && captured.keys().len() == captured.entries().len(),
    )?;
    for entry in captured.entries() {
        let id = entry
            .key()
            .strip_prefix(PREFIX)
            .and_then(|v| Uuid::parse_str(v).ok())
            .filter(|v| !v.is_nil() && entry.key() == key(*v))
            .ok_or_else(invalid)?;
        require(
            seen.insert(id)
                && captured.keys().iter().any(|key| key == entry.key())
                && entry.retained_family_complete(),
        )?;
        let NativeCommandEvidence::Authenticated(original_proof) = entry.original() else {
            return Err(invalid());
        };
        let NativeLatestEvidence::Authenticated(latest_proof) = entry.latest() else {
            return Err(invalid());
        };
        let original = captured_record(original_proof, id)?;
        require(original.revision == 1 && !entry.records().is_empty())?;
        let mut previous = None;
        let mut started = false;
        for (offset, proof) in entry.records().iter().enumerate() {
            let record = captured_record(proof, id)?;
            require(record.revision == offset as u64 + 1)?;
            immutable(&original, &record)?;
            let event = proof.events()[0].event();
            require(
                events
                    .insert(
                        event.sequence,
                        serde_json::to_value(event).map_err(persist)?,
                    )
                    .is_none(),
            )?;
            if let Some(prior) = previous.as_ref() {
                transition(prior, &record, &event.kind)?;
            } else {
                require(proof.proof().projection == original_proof.proof().projection)?;
            }
            started |= record.stage == Stage::Started;
            previous = Some(record);
        }
        let latest = previous.ok_or_else(invalid)?;
        require(
            latest_proof.projection == serde_json::to_value(&latest).map_err(persist)?
                && latest_proof.result.revision == latest.revision
                && latest_proof.command_id == latest.command_id
                && latest_proof.ownership
                    == InventoryOwnership::project(latest.view.project_id.to_string()),
        )?;
        let observed = match original.owner.as_ref() {
            None => {
                require(latest.revision == 1 && !state.scm_runs.contains_key(&id))?;
                ScmReservationState::RejectedBeforeReservation
            }
            Some(owner) => {
                admitted.insert(id);
                require(
                    original.stage == Stage::Intent
                        && original.view.phase == ScmOperationPhase::Running
                        && original.view.finished_at.is_none()
                        && original.view.reconciliation.is_none()
                        && owner.id == id
                        && owner.project_id == original.view.project_id
                        && owner.request_digest == original.request_digest
                        && !owner.started
                        && !owner.finished
                        && !owner.unknown
                        && !owner.leases.is_empty()
                        && owner.leases.len() <= 128
                        && owner.leases.iter().all(|lease| {
                            lease.state == execution::LeaseState::Held
                                && lease.generation > 0
                                && lease.generation <= state.last_writer_generation
                                && lease.admitted_core_generation == original.core_generation
                        })
                        && original.core_generation <= state.core_generation
                        && (original.core_generation != state.core_generation
                            || state.core_instance == Some(original.core_instance)),
                )?;
                let current = state.scm_runs.get(&id).ok_or_else(invalid)?;
                require(
                    current.id == owner.id
                        && current.project_id == owner.project_id
                        && current.request_digest == owner.request_digest
                        && current.started == started
                        && current.leases.len() == owner.leases.len()
                        && current.leases.iter().zip(&owner.leases).all(|(a, b)| {
                            a.scope == b.scope
                                && a.generation == b.generation
                                && a.admitted_core_generation == b.admitted_core_generation
                        }),
                )?;
                if latest.stage == Stage::Finished
                    && latest.view.phase != ScmOperationPhase::Unknown
                {
                    require(
                        current.finished
                            && !current.unknown
                            && current
                                .leases
                                .iter()
                                .all(|lease| lease.state == execution::LeaseState::Released),
                    )?;
                    ScmReservationState::Released
                } else if current.unknown {
                    require(
                        !current.finished
                            && current.leases.iter().all(|lease| {
                                lease.state == execution::LeaseState::ReconciliationRequired
                            }),
                    )?;
                    ScmReservationState::RecoveryRequired
                } else {
                    require(
                        !current.finished
                            && latest.stage != Stage::Finished
                            && current
                                .leases
                                .iter()
                                .all(|lease| lease.state == execution::LeaseState::Held),
                    )?;
                    ScmReservationState::Held
                }
            }
        };
        observations.push(ScmReservationObservation {
            request_id: id,
            project_id: original.view.project_id,
            state: observed,
        });
    }
    require(admitted == state.scm_runs.keys().copied().collect())?;
    let mut captured_events = BTreeMap::new();
    for event in captured.events() {
        require(
            event.schema_version() == 1
                && event.ownership().is_some()
                && captured_events
                    .insert(
                        event.event().sequence,
                        serde_json::to_value(event.event()).map_err(persist)?,
                    )
                    .is_none(),
        )?;
    }
    require(events == captured_events)?;
    Ok(observations)
}

#[cfg(test)]
#[path = "reservations_tests.rs"]
mod tests;
