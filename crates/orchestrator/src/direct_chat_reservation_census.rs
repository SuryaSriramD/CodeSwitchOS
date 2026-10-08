//! Resource ownership across chat, native terminal and native file writers.
//! Exact retained native receipts are observations; no token is reconstructed.
use super::*;
use codeswitch_storage::{DirectChatWriterKeyObservation, NativeCommandEvidence};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectChatReservationKind {
    Agent,
    HumanWorkspace,
    NativeFileOperation,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectChatReservationState {
    Held,
    RecoveryRequired,
    Released,
}
/// Historical classification only. Release requires the exact original native
/// writer's revision2; a chat phase, association or empty map cannot supply it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectChatReservationObservation {
    pub run_id: Uuid,
    pub project_id: Uuid,
    pub kind: DirectChatReservationKind,
    pub state: DirectChatReservationState,
}

fn require(value: bool) -> Result<()> {
    if value {
        Ok(())
    } else {
        Err(invalid())
    }
}
fn strict_native(native: &NativeWriterObservation, state: &ExecutionSnapshot) -> Result<()> {
    let first = &native.original.run;
    let last = &native.current.run;
    let lease = first.leases.first().ok_or_else(invalid)?;
    require(
        first.leases.len() <= 128
            && lease.generation <= state.last_writer_generation
            && lease.admitted_core_generation <= state.core_generation,
    )?;
    let mut scopes = BTreeSet::new();
    for item in &first.leases {
        require(
            item.generation == lease.generation
                && item.admitted_core_generation == lease.admitted_core_generation
                && item.scope.canonical_path.is_absolute()
                && item.scope.ancestors.first() == Some(&item.scope.identity)
                && scopes.insert(item.scope.canonical_path.clone()),
        )?;
    }
    match native.current.revision {
        1 => require(
            serde_json::to_value(&native.original).map_err(persistence)?
                == serde_json::to_value(&native.current).map_err(persistence)?
                && native.current_projection.result == native.original_command.result,
        ),
        2 => require(
            native.current_projection.result.first_sequence.is_none()
                && native.current_projection.result.last_sequence.is_none()
                && (last.finished != last.unknown)
                && last.leases.iter().all(|lease| {
                    lease.state
                        == if last.finished {
                            LeaseState::Released
                        } else {
                            LeaseState::ReconciliationRequired
                        }
                }),
        ),
        // Current producer writes original1 and exactly one result2. Retained
        // unknown cannot be followed by a guessed settled revision3.
        _ => Err(invalid()),
    }
}

pub(crate) fn authenticate(
    captured: &DirectChatWriterKeyObservation,
    state: &ExecutionSnapshot,
    session: &CoreSession,
) -> Result<Vec<DirectChatReservationObservation>> {
    validate_session(state, session)?;
    require(
        captured.entries().len() <= MAX_RUNS && captured.keys().len() == captured.entries().len(),
    )?;
    let mut seen = BTreeSet::new();
    let mut generations = BTreeSet::new();
    let mut reserved = BTreeMap::new();
    let mut associations = BTreeMap::new();
    let mut result = Vec::new();
    for (key, entry) in captured.keys().iter().zip(captured.entries()) {
        require(key == entry.key())?;
        let native = writer_from_capture(entry)?;
        strict_native(&native, state)?;
        let first = &native.original.run;
        let lease = first.leases.first().ok_or_else(invalid)?;
        require(seen.insert(first.id) && generations.insert(lease.generation))?;
        let current = state.direct_chat_runs.get(&first.id).ok_or_else(invalid)?;
        let mut expected = native.current.run.clone();
        if !expected.finished && lease.admitted_core_generation != state.core_generation {
            expected.unknown = true;
            for lease in &mut expected.leases {
                lease.state = LeaseState::ReconciliationRequired;
            }
        }
        require(*current == expected)?;
        let event = &native.original_command.events[0];
        require(
            reserved
                .insert(
                    event.sequence,
                    serde_json::to_value(event).map_err(persistence)?,
                )
                .is_none(),
        )?;

        match entry.registration() {
            NativeCommandEvidence::Authenticated(proof) => {
                let original = crate::project_activity::historical::original(proof, first.id)?;
                let value = original.value();
                require(
                    !first.human_workspace
                        && !first.native_file_operation
                        && value.project_id == first.project_id
                        && value.core_generation == lease.admitted_core_generation
                        && (value.core_generation != state.core_generation
                            || value.core_instance == session.instance())
                        && value.working_copy.project_id == first.project_id,
                )?;
                let event = original
                    .evidence()
                    .events
                    .iter()
                    .find(|event| event.kind == "projectRunRegistered")
                    .ok_or_else(invalid)?;
                require(
                    associations
                        .insert(
                            event.sequence,
                            serde_json::to_value(event).map_err(persistence)?,
                        )
                        .is_none(),
                )?;
            }
            NativeCommandEvidence::Unproven => require(entry.registration_command_absent())?,
        }
        result.push(DirectChatReservationObservation {
            run_id: first.id,
            project_id: first.project_id,
            kind: if first.native_file_operation {
                DirectChatReservationKind::NativeFileOperation
            } else if first.human_workspace {
                DirectChatReservationKind::HumanWorkspace
            } else {
                DirectChatReservationKind::Agent
            },
            state: if expected.finished {
                DirectChatReservationState::Released
            } else if expected.unknown {
                DirectChatReservationState::RecoveryRequired
            } else {
                DirectChatReservationState::Held
            },
        });
    }
    require(seen == state.direct_chat_runs.keys().copied().collect())?;
    for (captured_events, expected) in [
        (captured.reservation_events(), reserved),
        (captured.association_events(), associations),
    ] {
        let mut actual = BTreeMap::new();
        for event in captured_events {
            let owner = event.ownership().ok_or_else(invalid)?;
            require(
                event.schema_version() == 1
                    && !owner.application
                    && owner.projects.len() == 1
                    && actual
                        .insert(
                            event.event().sequence,
                            serde_json::to_value(event.event()).map_err(persistence)?,
                        )
                        .is_none(),
            )?;
        }
        require(actual == expected)?;
    }
    Ok(result)
}
