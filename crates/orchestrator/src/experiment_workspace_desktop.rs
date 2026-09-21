//! Path-free journal history. A saved fact never recreates its effect owner.
use super::{current, identity, integrity, key, read_history, storage, ExperimentEffectIdentity};
use crate::{
    execution::CoreSession,
    experiment_workspace::ExperimentWorkspacePhase,
    native_qualification_experiment::{read_reservation, ExperimentReservationSource},
    service::CoordinatorService,
    Result,
};
use serde::Serialize;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ExperimentWorkspaceViewState {
    Empty,
    ReservedWithoutJournal,
    SavedJournal,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentWorkspaceView {
    pub state: ExperimentWorkspaceViewState,
    pub read_core_instance: Uuid,
    pub read_core_generation: u64,
    pub reservation_revision: u64,
    pub reserved: Option<ExperimentWorkspaceReservationView>,
    pub journal: Option<ExperimentWorkspaceJournalView>,
    pub execution_available: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentWorkspaceReservationView {
    pub command_id: Uuid,
    pub identity: ExperimentEffectIdentity,
    pub source: ExperimentReservationSource,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentWorkspaceJournalView {
    pub revision: u64,
    pub phase: ExperimentWorkspacePhase,
    pub allocation_may_have_started: bool,
    pub preparation_may_have_started: bool,
    pub allocation_digest: Option<String>,
    pub preparation_digest: Option<String>,
    pub preparation_fixture_manifest_digest: Option<String>,
    pub stop_requested: bool,
    pub source: ExperimentReservationSource,
}

impl CoordinatorService {
    /// One current-core gated observation of the original reservation and at
    /// most eight exact journal receipts. No renderer supplies an experiment ID.
    pub fn experiment_workspace_view(
        &self,
        session: &CoreSession,
    ) -> Result<ExperimentWorkspaceView> {
        let _gate = self.store.dispatch_guard().map_err(storage)?;
        current(&self.store, session)?;
        let reserved = read_reservation(&self.store)?;
        let keys = self
            .store
            .projection_keys_page("qualification.experiment.workspace.v1.", None, None, 2)
            .map_err(storage)?;
        let commands = self
            .store
            .command_ids_with_prefix("experiment-workspace:", 9)
            .map_err(storage)?;
        if keys.has_more || keys.keys.len() > 1 || commands.len() > 8 {
            return Err(integrity());
        }
        let (state, reserved, journal) = match reserved {
            None => {
                if !keys.keys.is_empty() || !commands.is_empty() {
                    return Err(integrity());
                }
                (ExperimentWorkspaceViewState::Empty, None, None)
            }
            Some(reserved) => {
                let id = reserved.record.identity.experiment_id;
                // Index entries locate evidence only; all selected records and
                // their exact event associations are authenticated below.
                let saved = read_history(&self.store, &reserved)?;
                let revision = saved.as_ref().map_or(0, |item| item.record.revision);
                let expected_keys = if revision == 0 { vec![] } else { vec![key(id)] };
                let expected_commands: Vec<_> =
                    (1..=revision).map(|r| super::command(id, r)).collect();
                if keys.keys != expected_keys || commands != expected_commands {
                    return Err(integrity());
                }
                let journal = saved.map(|saved| {
                    let record = saved.record;
                    ExperimentWorkspaceJournalView {
                        revision: record.revision,
                        phase: record.phase,
                        allocation_may_have_started: record.allocation_may_have_started,
                        preparation_may_have_started: record.preparation_may_have_started,
                        allocation_digest: record.allocation.map(|o| o.digest),
                        preparation_digest: record.preparation.as_ref().map(|o| o.digest.clone()),
                        preparation_fixture_manifest_digest: record
                            .preparation
                            .and_then(|o| o.fixture_manifest_digest),
                        stop_requested: record.stop_requested,
                        source: ExperimentReservationSource {
                            command_id: saved.command_id,
                            event_id: saved.event_id,
                            event_sequence: saved.event_sequence,
                            revision: record.revision,
                        },
                    }
                });
                let state = if journal.is_some() {
                    ExperimentWorkspaceViewState::SavedJournal
                } else {
                    ExperimentWorkspaceViewState::ReservedWithoutJournal
                };
                let view = ExperimentWorkspaceReservationView {
                    command_id: reserved.record.identity.command_id,
                    identity: identity(&reserved),
                    source: reserved.source,
                };
                (state, Some(view), journal)
            }
        };
        current(&self.store, session)?;
        Ok(ExperimentWorkspaceView {
            state,
            read_core_instance: session.instance(),
            read_core_generation: session.generation(),
            reservation_revision: u64::from(reserved.is_some()),
            reserved,
            journal,
            execution_available: false,
        })
    }
}

#[cfg(test)]
#[path = "experiment_workspace_desktop_tests.rs"]
mod tests;
