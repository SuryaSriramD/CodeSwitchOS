//! Complete authenticated original application journals and stop receipts within
//! bounded capture. No journal phase or result can release these native leases.
use super::*;
use crate::execution::reservations::{HeldReservationObservation, HeldReservationState};
use codeswitch_storage::{
    CapturedReservationCommand, InventoryOwnership, NativeReservationKeyObservation,
};
use std::collections::{BTreeMap, BTreeSet};
const STOP: &str = "application.execution.stop.v1";
const KINDS: &[&str] = &[
    "applicationWriterProgress",
    "applicationWriterReserved",
    "applicationWriterFenced",
    "applicationExecutionAuthorityChanged",
    "applicationWriterCompanionSealed",
];

fn require(value: bool) -> Result<()> {
    if value {
        Ok(())
    } else {
        Err(invalid())
    }
}
fn application() -> InventoryOwnership {
    InventoryOwnership {
        application: true,
        projects: vec![],
    }
}
fn source(record: &CapturedReservationCommand) -> Result<Source> {
    Ok(Source {
        key: String::new(),
        command_id: record.command_id().into(),
        revision: record.proof().result.revision,
        projection_digest: bounded_digest(&record.proof().projection, MAX_HEAD)?,
    })
}
fn record_events(
    record: &CapturedReservationCommand,
    events: &mut BTreeMap<u64, Value>,
) -> Result<()> {
    let app = application();
    for captured in record.events() {
        let event = captured.event();
        require(captured.schema_version() == 1 && captured.ownership().is_some())?;
        if KINDS.contains(&event.kind.as_str()) {
            require(
                captured.ownership() == Some(&app)
                    && events.insert(event.sequence, value(event)?).is_none(),
            )?;
        }
    }
    let changed = record
        .events()
        .iter()
        .filter(|event| event.event().kind == "applicationExecutionAuthorityChanged")
        .collect::<Vec<_>>();
    let seals = record
        .events()
        .iter()
        .filter(|event| event.event().kind == "applicationWriterCompanionSealed")
        .collect::<Vec<_>>();
    require(
        changed.len() == 1
            && seals.len() == 1
            && changed[0].event().project_id == EVENTS
            && seals[0].event().project_id == EVENTS
            && record
                .events()
                .last()
                .is_some_and(|last| last.event() == seals[0].event())
            && seals[0]
                .event()
                .payload
                .get("digest")
                .and_then(Value::as_str)
                .is_some_and(hex_digest),
    )?;
    Ok(())
}
fn progress(record: &CapturedReservationCommand, key: &str) -> Result<ApplicationExecutionRun> {
    let selected = record
        .events()
        .iter()
        .filter(|event| event.event().kind == "applicationWriterProgress")
        .collect::<Vec<_>>();
    require(selected.len() == 1)?;
    let run: ApplicationExecutionRun =
        serde_json::from_value(selected[0].event().payload.clone()).map_err(persistence)?;
    let mut expected = source(record)?;
    expected.key = key.into();
    require(
        run.source == expected
            && selected[0].event().project_id == domain(run.id)
            && record.command_id()
                == format!("application-journal:{}:{:09}", run.id, run.source.revision)
            && key == journal_key(run.id)
            && [
                run.id,
                run.dispatch_id,
                run.project_id,
                run.candidate_id,
                run.operation_id,
            ]
            .iter()
            .all(|id| !id.is_nil())
            && hex_digest(&run.manifest_digest)
            && hex_digest(&run.immutable_digest)
            && run.lease.generation > 0
            && run.lease.admitted_core_generation > 0
            && run.claim_count <= MAX_STEPS
            && run.observation_count <= run.claim_count
            && run.claim_count - run.observation_count <= 1
            && run.pending_claim.is_some() == (run.claim_count != run.observation_count)
            && run.pending_claim.as_ref().is_none_or(|v| hex_digest(v))
            && run.last_observation.is_some() == (run.observation_count != 0)
            && run.last_observation.as_ref().is_none_or(|v| hex_digest(v))
            && run.source.revision == 1 + run.claim_count + run.observation_count
            && run.lease.state != LeaseState::Released,
    )?;
    let ownership = record.proof().ownership.clone();
    require(
        *record.primary_ownership() == ownership
            && (ownership == application()
                || ownership == InventoryOwnership::project(run.project_id.to_string())),
    )?;
    let changed = record
        .events()
        .iter()
        .find(|event| event.event().kind == "applicationExecutionAuthorityChanged")
        .ok_or_else(invalid)?;
    require(
        changed.event().payload.get("source") == Some(&value(&run.source)?)
            && changed
                .event()
                .payload
                .get("coreGeneration")
                .and_then(Value::as_u64)
                == Some(run.lease.admitted_core_generation),
    )?;
    Ok(run)
}
fn advance(old: &ApplicationExecutionRun, new: &ApplicationExecutionRun) -> Result<()> {
    require(
        same_immutable(old, new)
            && new.source.revision == old.source.revision + 1
            && (!old.journal_unknown || new.journal_unknown)
            && (!old.unknown || new.unknown)
            && (!old.stop_requested || new.stop_requested),
    )?;
    if new.claim_count == old.claim_count + 1 {
        require(
            old.claim_count == old.observation_count
                && !old.unknown
                && !old.stop_requested
                && old.lease.state == LeaseState::Held
                && new.lease.state == LeaseState::Held
                && !new.unknown
                && !new.stop_requested
                && !new.journal_unknown
                && new.observation_count == old.observation_count
                && new.last_observation == old.last_observation,
        )?;
    } else {
        require(
            new.claim_count == old.claim_count
                && old.claim_count == old.observation_count + 1
                && new.observation_count == old.observation_count + 1
                && new.pending_claim.is_none()
                && new.unknown == (new.journal_unknown || new.stop_requested)
                && new.lease.state
                    == if new.unknown {
                        LeaseState::ReconciliationRequired
                    } else {
                        LeaseState::Held
                    },
        )?;
    }
    Ok(())
}
pub(crate) fn authenticate(
    captured: &NativeReservationKeyObservation,
    state: &ExecutionSnapshot,
) -> Result<Vec<HeldReservationObservation>> {
    require(!captured.is_check_domain() && captured.event_coverage_complete())?;
    let mut original = BTreeMap::new();
    let mut last = BTreeMap::new();
    let mut stopped = BTreeMap::new();
    let mut events = BTreeMap::new();
    let mut stop_seen = false;
    let mut dispatches = BTreeSet::new();
    for family in captured.entries() {
        require(family.retained_family_complete() && !family.records().is_empty())?;
        let latest = family.latest().ok_or_else(invalid)?;
        let last_record = family.records().last().ok_or_else(invalid)?;
        require(
            latest.projection == last_record.proof().projection
                && latest.result.revision == last_record.proof().result.revision
                && latest.command_id == last_record.command_id(),
        )?;
        if family.key() == STOP {
            require(!stop_seen)?;
            stop_seen = true;
            for (index, record) in family.records().iter().enumerate() {
                require(
                    record.proof().result.revision == index as u64 + 1
                        && record.proof().ownership == application()
                        && *record.primary_ownership() == application(),
                )?;
                record_events(record, &mut events)?;
                let mut expected = source(record)?;
                expected.key = STOP.into();
                require(
                    record
                        .command_id()
                        .strip_prefix("application-stop:")
                        .and_then(|s| Uuid::parse_str(s).ok())
                        .is_some_and(|id| {
                            !id.is_nil() && record.command_id() == format!("application-stop:{id}")
                        }),
                )?;
                let changed = record
                    .events()
                    .iter()
                    .find(|event| event.event().kind == "applicationExecutionAuthorityChanged")
                    .ok_or_else(invalid)?;
                require(
                    changed.event().payload.get("source") == Some(&value(&expected)?)
                        && changed
                            .event()
                            .payload
                            .get("coreGeneration")
                            .and_then(Value::as_u64)
                            .is_some_and(|generation| {
                                generation > 0 && generation <= state.core_generation
                            }),
                )?;
                let mut fences = 0;
                for event in record
                    .events()
                    .iter()
                    .filter(|event| event.event().kind == "applicationWriterFenced")
                {
                    require(event.event().project_id == FENCES)?;
                    let fence: Fence = serde_json::from_value(event.event().payload.clone())
                        .map_err(persistence)?;
                    require(
                        fence.source == expected && stopped.insert(fence.run_id, fence).is_none(),
                    )?;
                    fences += 1;
                }
                require(
                    fences > 0
                        && record.events().iter().all(|event| {
                            !matches!(
                                event.event().kind.as_str(),
                                "applicationWriterProgress" | "applicationWriterReserved"
                            )
                        }),
                )?;
            }
            continue;
        }
        let id = family
            .key()
            .strip_prefix("application.journal.v1.")
            .and_then(|v| Uuid::parse_str(v).ok())
            .filter(|id| !id.is_nil() && family.key() == journal_key(*id))
            .ok_or_else(invalid)?;
        require(!original.contains_key(&id))?;
        let mut prior = None;
        for (index, record) in family.records().iter().enumerate() {
            require(record.proof().result.revision == index as u64 + 1)?;
            record_events(record, &mut events)?;
            let run = progress(record, family.key())?;
            require(
                run.id == id
                    && !record
                        .events()
                        .iter()
                        .any(|event| event.event().kind == "applicationWriterFenced"),
            )?;
            let reservations = record
                .events()
                .iter()
                .filter(|event| event.event().kind == "applicationWriterReserved")
                .collect::<Vec<_>>();
            if let Some(old) = prior.as_ref() {
                require(reservations.is_empty())?;
                advance(old, &run)?;
            } else {
                require(
                    reservations.len() == 1
                        && reservations[0].event().project_id == RESERVATIONS
                        && reservations[0].event().payload == value(&run)?
                        && run.claim_count == 0
                        && run.observation_count == 0
                        && !run.journal_unknown
                        && !run.unknown
                        && !run.stop_requested
                        && run.lease.state == LeaseState::Held
                        && dispatches.insert(run.dispatch_id),
                )?;
                original.insert(id, run.clone());
            }
            prior = Some(run);
        }
        last.insert(id, prior.ok_or_else(invalid)?);
    }
    require(
        original.keys().copied().collect::<BTreeSet<_>>()
            == state.application_runs.keys().copied().collect(),
    )?;
    let mut observations = Vec::new();
    for (id, first) in original {
        let current = state.application_runs.get(&id).ok_or_else(invalid)?;
        let recorded = last.remove(&id).ok_or_else(invalid)?;
        require(
            same_immutable(&first, &recorded)
                && same_immutable(&first, current)
                && first.lease.generation <= state.last_writer_generation
                && first.lease.admitted_core_generation <= state.core_generation,
        )?;
        let fence = stopped.remove(&id);
        if let Some(fence) = &fence {
            require(
                fence.immutable_digest == first.immutable_digest
                    && fence.writer_generation == first.lease.generation,
            )?;
        }
        let stop = fence.is_some() || first.lease.admitted_core_generation != state.core_generation;
        require(!recorded.stop_requested || stop)?;
        let mut expected = recorded;
        expected.stop_requested = stop;
        expected.unknown = expected.journal_unknown || stop;
        expected.lease.state = if expected.unknown {
            LeaseState::ReconciliationRequired
        } else {
            LeaseState::Held
        };
        require(*current == expected)?;
        observations.push(HeldReservationObservation {
            run_id: id,
            project_id: first.project_id,
            state: if expected.unknown {
                HeldReservationState::RecoveryRequired
            } else {
                HeldReservationState::Held
            },
        });
    }
    require(stopped.is_empty())?;
    let mut all = BTreeMap::new();
    for event in captured.events() {
        require(
            event.schema_version() == 1
                && event.ownership() == Some(&application())
                && all
                    .insert(event.event().sequence, value(event.event())?)
                    .is_none(),
        )?;
    }
    require(all == events)?;
    Ok(observations)
}

#[cfg(test)]
#[path = "execution_application_census_tests.rs"]
mod tests;
