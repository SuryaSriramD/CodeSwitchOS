//! Guarded read-only native reservation coverage. A terminal check remains a
//! held writer: the existing producer never proves descendant quiescence.
use super::*;
use crate::execution::reservations::{HeldReservationObservation, HeldReservationState};
use codeswitch_storage::{InventoryOwnership, NativeReservationKeyObservation, Store};
use std::collections::{BTreeMap, BTreeSet};

fn require(value: bool) -> Result<()> {
    if value {
        Ok(())
    } else {
        Err(invalid())
    }
}
pub(crate) fn authenticate(
    store: &Store,
    captured: &NativeReservationKeyObservation,
    state: &execution::ExecutionSnapshot,
) -> Result<Vec<HeldReservationObservation>> {
    require(captured.is_check_domain() && captured.event_coverage_complete())?;
    let mut seen = BTreeSet::new();
    let mut events = BTreeMap::new();
    let mut observations = Vec::new();
    for family in captured.entries() {
        let id = family
            .key()
            .strip_prefix("integration.check.batch.v1.")
            .and_then(|v| Uuid::parse_str(v).ok())
            .filter(|id| !id.is_nil() && family.key() == ledger::key(*id))
            .ok_or_else(invalid)?;
        require(
            seen.insert(id) && family.retained_family_complete() && !family.records().is_empty(),
        )?;
        let latest = family.latest().ok_or_else(invalid)?;
        // Preserve the existing complete native check ledger validation,
        // including prepared workspace, definitions and exact claim/result chain.
        let saved = ledger::read(store, id)?.ok_or_else(invalid)?;
        require(
            value(&saved.record)? == latest.projection
                && saved.record.revision == latest.result.revision,
        )?;
        let project = saved
            .record
            .preparation
            .command
            .selection
            .expected_project_id;
        let project_owner = InventoryOwnership::project(project.to_string());
        let application_owner = InventoryOwnership {
            application: true,
            projects: vec![],
        };
        let mut original = None;
        let mut last = None;
        for (index, proof) in family.records().iter().enumerate() {
            let revision = index as u64 + 1;
            require(
                proof.command_id() == ledger::command(id, revision)
                    && proof.proof().result.revision == revision
                    && proof.proof().ownership == project_owner
                    && *proof.primary_ownership() == project_owner
                    && proof.events().len() == if revision == 1 { 3 } else { 2 },
            )?;
            let record: IntegrationCheckRecord =
                serde_json::from_value(proof.proof().projection.clone()).map_err(persistence)?;
            ledger::validate(&record)?;
            require(
                record.request.command_id == id
                    && record.revision == revision
                    && ledger::immutable(&record)? == ledger::immutable(&saved.record)?,
            )?;
            for (n, captured_event) in proof.events().iter().enumerate() {
                let event = captured_event.event();
                require(
                    captured_event.schema_version() == 1
                        && captured_event.ownership()
                            == Some(if n == 2 {
                                &application_owner
                            } else {
                                &project_owner
                            })
                        && events.insert(event.sequence, value(event)?).is_none(),
                )?;
            }
            let run: CheckExecutionRun =
                serde_json::from_value(proof.events()[1].event().payload.clone())
                    .map_err(persistence)?;
            require(
                proof.events()[0].event().kind == "integrationCheckProgress"
                    && proof.events()[0].event().project_id == ledger::domain(id)
                    && proof.events()[0].event().payload == proof.proof().projection
                    && proof.events()[1].event().kind == "integrationCheckReservation"
                    && proof.events()[1].event().project_id == ledger::domain(id)
                    && run.id == id
                    && run.project_id == project
                    && run.lease == record.lease
                    && run.immutable_digest == ledger::immutable(&record)?,
            )?;
            if revision == 1 {
                let event = proof.events()[2].event();
                require(
                    event.kind == "localCheckReserved"
                        && event.project_id == "application:check-reservations"
                        && event.payload == value(&run)?
                        && run.claim_count == 0
                        && run.result_count == 0
                        && !run.unknown
                        && run.lease.state == LeaseState::Held,
                )?;
                original = Some(run.clone());
            }
            last = Some(run);
        }
        let original = original.ok_or_else(invalid)?;
        let last = last.ok_or_else(invalid)?;
        let current = state.check_runs.get(&id).ok_or_else(invalid)?;
        require(
            [
                original.id,
                original.project_id,
                original.workspace_id,
                original.candidate_id,
            ]
            .iter()
            .all(|id| !id.is_nil())
                && original.lease.generation > 0
                && original.lease.generation <= state.last_writer_generation
                && original.lease.admitted_core_generation > 0
                && original.lease.admitted_core_generation <= state.core_generation,
        )?;
        let mut expected = last;
        if original.lease.admitted_core_generation != state.core_generation {
            expected.unknown = true;
            expected.lease.state = LeaseState::ReconciliationRequired;
        }
        require(*current == expected && current.lease.state != LeaseState::Released)?;
        observations.push(HeldReservationObservation {
            run_id: id,
            project_id: project,
            state: if current.unknown {
                HeldReservationState::RecoveryRequired
            } else {
                HeldReservationState::Held
            },
        });
    }
    require(seen == state.check_runs.keys().copied().collect())?;
    let mut all = BTreeMap::new();
    for event in captured.events() {
        require(
            event.schema_version() == 1
                && event.ownership().is_some()
                && all
                    .insert(event.event().sequence, value(event.event())?)
                    .is_none(),
        )?;
    }
    require(events == all)?;
    Ok(observations)
}
