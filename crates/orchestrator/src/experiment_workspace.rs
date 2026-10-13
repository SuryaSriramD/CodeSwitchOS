//! Experiment-only effect journal. No production allocation, model permission,
//! cleanup, quiescence, qualification or owner reconstruction API.
#[path = "experiment_workspace_desktop.rs"]
pub mod desktop;

use crate::{
    execution::{self, CoreSession, ExecutionAuthority},
    native_qualification_experiment::{
        read_reservation, ExperimentReservationHistory, ExperimentReservationPermit,
        RESERVED_DISK_MIB,
    },
    Error, Result,
};
use codeswitch_storage::{
    CommitInventory, DispatchGuard, InventoryAttribution, InventoryOwnership, InventoryResource,
    InventoryResourceKind, NewEvent, ProjectionGuard, Store,
};
use codeswitch_workspace::VolumeCancellation;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const EVENTS: &str = "application:qualification-experiment-workspace";
const MAX_REVISION: u64 = 8;

#[path = "experiment_workspace_native.rs"]
mod native;
pub use native::{
    ExperimentConfigurationBinding, ExperimentConfigurationCommand, ExperimentConfigurationHistory,
    ExperimentConfigurationPaths, ExperimentConfigurationPhase, ExperimentConfigurationProfile,
    ExperimentConfigurationRecord, ExperimentConfigurationRule, ExperimentExecutionBinding,
    ExperimentExecutionContext, ExperimentExecutionFrame, ExperimentExecutionIntentHistory,
    ExperimentExecutionIntentPhase, ExperimentExecutionIntentRecord,
    ExperimentExecutionIntentRequest, ExperimentExecutionLaunch, ExperimentExecutionLimits,
    ExperimentExecutionMeasurement, ExperimentExecutionReceiptSource, ExperimentExecutionSource,
    ExperimentMetadataBinding, ExperimentMetadataFailure, ExperimentMetadataHistory,
    ExperimentMetadataLaunchClaim, ExperimentMetadataObservation, ExperimentMetadataPhase,
    ExperimentMetadataRecord, ExperimentMetadataRequest, ExperimentMetadataStage,
    ExperimentPositiveControlBinding, ExperimentPositiveControlFailure,
    ExperimentPositiveControlHistory, ExperimentPositiveControlObservation,
    ExperimentPositiveControlPhase, ExperimentPositiveControlRecord,
    ExperimentPositiveControlRequest, ExperimentPreparationSource,
    ExperimentRestrictedCanaryBinding, ExperimentRestrictedCanaryFailure,
    ExperimentRestrictedCanaryHistory, ExperimentRestrictedCanaryObservation,
    ExperimentRestrictedCanaryPhase, ExperimentRestrictedCanaryRecord,
    ExperimentRestrictedCanaryRequest, ExperimentRestrictedEofReceipt,
    ExperimentRestrictedInputChunk, ExperimentRestrictedInputReceipt, NativeExperimentFacts,
    NativeExperimentResources, NativeExperimentWorkspaceOwner,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExperimentWorkspacePhase {
    Intent,
    AllocationStarted,
    AllocationObserved,
    PreparationStarted,
    PreparedEvidence,
    ReconciliationRequired,
    StoppedBeforeEffects,
}

/// Backend-reported bytes/identity summary, explicitly not native qualification.
/// The core persists its provenance; a digest cannot establish physical truth.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentBackendObservation {
    pub digest: String,
    pub fixture_manifest_digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentEffectIdentity {
    pub experiment_id: Uuid,
    pub volume_id: Uuid,
    pub workspace_id: Uuid,
    pub reservation_digest: String,
    pub candidate_template_digest: String,
    pub fixture_manifest_digest: String,
    pub reserved_disk_mib: u64,
    pub core_instance: Uuid,
    pub core_generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentWorkspaceRecord {
    pub revision: u64,
    pub identity: ExperimentEffectIdentity,
    pub phase: ExperimentWorkspacePhase,
    pub allocation_may_have_started: bool,
    pub preparation_may_have_started: bool,
    pub allocation: Option<ExperimentBackendObservation>,
    pub preparation: Option<ExperimentBackendObservation>,
    pub stop_requested: bool,
    /// Always false. This journal does not qualify effects or create a writer.
    pub execution_available: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentWorkspaceHistory {
    pub record: ExperimentWorkspaceRecord,
    pub command_id: String,
    pub event_id: String,
    pub event_sequence: u64,
}

/// Trusted Rust adapter seam; the production native implementation is private
/// and available only through `begin_native` with a fresh reservation permit.
/// Implementations retain uncertain partial resources internally, honor Stop
/// before and during work, and never detach, delete or release on Drop.
/// Calls hold the Store dispatch gate (no SQLite transaction). They must be
/// bounded and nonreentrant: never call Store or core services from a callback.
pub trait ExperimentWorkspaceBackend {
    type Allocation;
    type Preparation;
    fn allocate(
        &mut self,
        identity: &ExperimentEffectIdentity,
        stop: &VolumeCancellation,
    ) -> std::result::Result<
        (Self::Allocation, ExperimentBackendObservation),
        ExperimentEffectFailure,
    >;
    fn prepare(
        &mut self,
        identity: &ExperimentEffectIdentity,
        allocation: &mut Self::Allocation,
        stop: &VolumeCancellation,
    ) -> std::result::Result<
        (Self::Preparation, ExperimentBackendObservation),
        ExperimentEffectFailure,
    >;
}
#[derive(Debug, Clone, Copy)]
pub struct ExperimentEffectFailure;

pub struct ExperimentWorkspaceService<'a> {
    store: &'a Store,
}
impl crate::service::CoordinatorService {
    /// Borrows the existing experiment journal; this accessor creates no owner.
    pub fn experiment_workspaces(&self) -> ExperimentWorkspaceService<'_> {
        ExperimentWorkspaceService::new(&self.store)
    }
}
impl<'a> ExperimentWorkspaceService<'a> {
    pub fn new(store: &'a Store) -> Self {
        Self { store }
    }
    pub fn snapshot(
        &self,
        session: &CoreSession,
        experiment_id: Uuid,
    ) -> Result<Option<ExperimentWorkspaceHistory>> {
        let _gate = self.store.dispatch_guard().map_err(storage)?;
        current(self.store, session)?;
        let reserved = read_reservation(self.store)?.ok_or_else(integrity)?;
        if reserved.record.identity.experiment_id != experiment_id {
            return Err(integrity());
        }
        read_history(self.store, &reserved)
    }
    /// Consumes the unique fresh reservation acknowledgment. Construction has
    /// no IO or fallible validation. Keep this owner after every persistence
    /// error; advance validates the original Store/core/receipt before writes.
    pub fn begin<B: ExperimentWorkspaceBackend>(
        &self,
        session: &CoreSession,
        permit: ExperimentReservationPermit<'a>,
        backend: B,
    ) -> ExperimentWorkspaceOwner<'a, B> {
        let record = ExperimentWorkspaceRecord {
            revision: 1,
            identity: identity(permit.workspace_reservation()),
            phase: ExperimentWorkspacePhase::Intent,
            allocation_may_have_started: false,
            preparation_may_have_started: false,
            allocation: None,
            preparation: None,
            stop_requested: false,
            execution_available: false,
        };
        ExperimentWorkspaceOwner {
            store: self.store,
            session: session.clone(),
            permit,
            backend,
            allocation: None,
            preparation: None,
            committed: None,
            pending: Some(record),
            stop: VolumeCancellation::default(),
            allocation_called: false,
            preparation_called: false,
        }
    }
}

/// Original in-memory effect owner. No Clone, Deserialize, reopen or recovery
/// constructor. Saved history can never recreate this object or its resources.
pub struct ExperimentWorkspaceOwner<'a, B: ExperimentWorkspaceBackend> {
    store: &'a Store,
    session: CoreSession,
    permit: ExperimentReservationPermit<'a>,
    backend: B,
    allocation: Option<B::Allocation>,
    preparation: Option<B::Preparation>,
    committed: Option<ExperimentWorkspaceHistory>,
    pending: Option<ExperimentWorkspaceRecord>,
    stop: VolumeCancellation,
    allocation_called: bool,
    preparation_called: bool,
}
impl<'a, B: ExperimentWorkspaceBackend> ExperimentWorkspaceOwner<'a, B> {
    pub fn record(&self) -> Option<&ExperimentWorkspaceHistory> {
        self.committed.as_ref()
    }
    pub fn persistence_pending(&self) -> bool {
        self.pending.is_some()
    }
    pub fn stop_token(&self) -> VolumeCancellation {
        self.stop.clone()
    }
    pub fn request_stop(&self) {
        self.stop.cancel();
    }

    /// One journal transition or one effect per call. Storage retries first
    /// flush the exact retained record; they never reissue an attempted effect.
    pub fn advance(&mut self) -> Result<&ExperimentWorkspaceHistory> {
        let result = self.advance_inner();
        if result
            .as_ref()
            .is_err_and(|error| !matches!(error, Error::Persistence(_)))
        {
            self.stop.cancel();
        }
        result?;
        self.committed.as_ref().ok_or_else(integrity)
    }
    fn advance_inner(&mut self) -> Result<()> {
        if self.pending.is_some() {
            return self.flush();
        }
        let previous = self
            .committed
            .as_ref()
            .ok_or_else(integrity)?
            .record
            .clone();
        self.validate_owner()?;
        if self.stop.is_cancelled() && !previous.stop_requested {
            let mut stopped = previous;
            stopped.stop_requested = true;
            stopped.phase = if stopped.allocation_may_have_started {
                ExperimentWorkspacePhase::ReconciliationRequired
            } else {
                ExperimentWorkspacePhase::StoppedBeforeEffects
            };
            return self.stage(stopped);
        }
        use ExperimentWorkspacePhase::*;
        match previous.phase {
            Intent => {
                let mut next = previous;
                next.phase = AllocationStarted;
                next.allocation_may_have_started = true;
                self.stage(next)
            }
            AllocationStarted => {
                if self.allocation_called {
                    return Err(integrity());
                }
                let effect_guard = self.validate_before_effect()?;
                self.allocation_called = true;
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    self.backend.allocate(&previous.identity, &self.stop)
                }))
                .unwrap_or(Err(ExperimentEffectFailure));
                drop(effect_guard);
                let mut next = previous;
                match result {
                    Ok((held, observation)) => {
                        self.allocation = Some(held);
                        if valid_observation(&observation, None) {
                            next.allocation = Some(observation);
                            next.phase = AllocationObserved;
                        } else {
                            next.phase = ReconciliationRequired;
                        }
                    }
                    Err(_) => next.phase = ReconciliationRequired,
                }
                self.after_effect(next)
            }
            AllocationObserved => {
                let mut next = previous;
                next.phase = PreparationStarted;
                next.preparation_may_have_started = true;
                self.stage(next)
            }
            PreparationStarted => {
                if self.preparation_called {
                    return Err(integrity());
                }
                let effect_guard = self.validate_before_effect()?;
                self.preparation_called = true;
                let allocation = self.allocation.as_mut().ok_or_else(integrity)?;
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    self.backend
                        .prepare(&previous.identity, allocation, &self.stop)
                }));
                let result = match result {
                    Ok(result) => result,
                    Err(_) => Err(ExperimentEffectFailure),
                };
                drop(effect_guard);
                let mut next = previous;
                match result {
                    Ok((held, observation)) => {
                        self.preparation = Some(held);
                        if valid_observation(
                            &observation,
                            Some(&next.identity.fixture_manifest_digest),
                        ) {
                            next.preparation = Some(observation);
                            next.phase = PreparedEvidence;
                        } else {
                            next.phase = ReconciliationRequired;
                        }
                    }
                    Err(_) => next.phase = ReconciliationRequired,
                }
                self.after_effect(next)
            }
            PreparedEvidence | ReconciliationRequired | StoppedBeforeEffects => Ok(()),
        }
    }
    fn after_effect(&mut self, mut record: ExperimentWorkspaceRecord) -> Result<()> {
        if record.phase == ExperimentWorkspacePhase::ReconciliationRequired {
            self.stop.cancel();
        }
        if self.stop.is_cancelled() {
            record.stop_requested = true;
            record.phase = ExperimentWorkspacePhase::ReconciliationRequired;
        }
        // Stage before post-response validation: stale core/storage failures
        // retain exact observations and resources, but cannot publish them.
        self.stage(record)
    }
    fn validate_owner(&self) -> Result<()> {
        let _gate = self.store.dispatch_guard().map_err(storage)?;
        self.permit
            .validate_workspace_owner(self.store, &self.session)?;
        Ok(())
    }
    fn validate_before_effect(&self) -> Result<DispatchGuard<'a>> {
        let gate = self.store.dispatch_guard().map_err(storage)?;
        let (reserved, _) = self
            .permit
            .validate_workspace_owner(self.store, &self.session)?;
        if read_history(self.store, &reserved)? != self.committed || self.stop.is_cancelled() {
            return Err(integrity());
        }
        Ok(gate)
    }
    fn stage(&mut self, mut record: ExperimentWorkspaceRecord) -> Result<()> {
        if self.pending.is_some() {
            return Err(integrity());
        }
        record.revision += 1;
        if record.revision > MAX_REVISION {
            return Err(integrity());
        }
        self.pending = Some(record);
        self.flush()
    }
    fn flush(&mut self) -> Result<()> {
        let record = self.pending.as_ref().ok_or_else(integrity)?.clone();
        let _gate = self.store.dispatch_guard().map_err(storage)?;
        let (reserved, execution) = self
            .permit
            .validate_workspace_owner(self.store, &self.session)?;
        validate_record(&record, &reserved)?;
        let key = key(record.identity.experiment_id);
        let command = command(record.identity.experiment_id, record.revision);
        // Exact acknowledgment lookup precedes stale revision comparison.
        if let Some(saved) = read_history(self.store, &reserved)? {
            if saved.record == record {
                self.committed = Some(saved);
                self.pending = None;
                return Ok(());
            }
            if self.committed.as_ref() != Some(&saved) {
                return Err(integrity());
            }
        } else if self.committed.is_some() {
            return Err(integrity());
        }
        fault_before_commit()?;
        self.store
            .commit_with_inventory_with_dispatch(
                &_gate,
                &key,
                record.revision - 1,
                &command,
                &value(&record)?,
                &[event(&record)?],
                &[],
                &[execution],
                &record_inventory(&record),
            )
            .map_err(storage)?;
        fault_after_commit()?;
        let saved = read_history(self.store, &reserved)?.ok_or_else(integrity)?;
        if saved.record != record {
            return Err(integrity());
        }
        self.committed = Some(saved);
        self.pending = None;
        Ok(())
    }
}
impl<B: ExperimentWorkspaceBackend> Drop for ExperimentWorkspaceOwner<'_, B> {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

// These are logical links to the existing native identities only. They do not
// prove a volume/copy exists, physical reachability, or permission to clean it.
fn record_inventory(record: &ExperimentWorkspaceRecord) -> CommitInventory {
    identity_inventory(&record.identity)
}
fn identity_inventory(identity: &ExperimentEffectIdentity) -> CommitInventory {
    let attribution = InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: [
            format!("qualification.experiment.v1.{}", identity.experiment_id),
            format!("workspace.managed.repository.v1:{}", identity.workspace_id),
            format!("workspace.storage.volume.v1:{}", identity.volume_id),
        ]
        .into_iter()
        .map(|identity| InventoryResource {
            kind: InventoryResourceKind::ManagedResource,
            identity,
            bytes: None,
        })
        .collect(),
    };
    CommitInventory {
        primary: attribution.clone(),
        command: attribution.clone(),
        events: vec![attribution],
        companions: Default::default(),
    }
}

fn identity(reserved: &ExperimentReservationHistory) -> ExperimentEffectIdentity {
    let r = &reserved.record;
    ExperimentEffectIdentity {
        experiment_id: r.identity.experiment_id,
        volume_id: r.identity.volume_id,
        workspace_id: r.identity.workspace_id,
        reservation_digest: r.request_digest.clone(),
        candidate_template_digest: r.candidate.template_digest.clone(),
        fixture_manifest_digest: r.fixture.manifest_digest.clone(),
        reserved_disk_mib: RESERVED_DISK_MIB,
        core_instance: r.originating_core,
        core_generation: r.originating_generation,
    }
}
fn read_history(
    store: &Store,
    reservation: &ExperimentReservationHistory,
) -> Result<Option<ExperimentWorkspaceHistory>> {
    let id = reservation.record.identity.experiment_id;
    let projection = store.load_projection(&key(id)).map_err(storage)?;
    let Some(projection) = projection else {
        // A preserved first receipt with a missing projection never authorizes
        // a replacement owner or a repeated effect.
        for revision in 1..=MAX_REVISION {
            if store
                .read_native_experiment_workspace_original(id, revision)
                .map_err(storage)?
                .is_some()
            {
                return Err(integrity());
            }
        }
        return Ok(None);
    };
    #[cfg(test)]
    let projection = tests::projection_read(store, id, projection)?;
    let record: ExperimentWorkspaceRecord =
        serde_json::from_value(projection.value.clone()).map_err(|_| integrity())?;
    validate_record(&record, reservation)?;
    if projection.revision != record.revision {
        return Err(integrity());
    }
    let mut previous = None;
    let mut last = None;
    for revision in 1..=record.revision {
        let evidence = store
            .read_native_experiment_workspace_original(id, revision)
            .map_err(storage)?
            .ok_or_else(integrity)?;
        let item: ExperimentWorkspaceRecord =
            serde_json::from_value(evidence.projection.clone()).map_err(|_| integrity())?;
        validate_record(&item, reservation)?;
        let expected = event(&item)?;
        if item.revision != revision
            || evidence.result.revision != revision
            || evidence.result.duplicate
            || evidence.events.len() != 1
            || evidence.events[0].project_id != EVENTS
            || evidence.events[0].kind != expected.kind
            || evidence.events[0].payload != expected.payload
            || !valid_transition(previous.as_ref(), &item)
        {
            return Err(integrity());
        }
        previous = Some(item.clone());
        last = Some(ExperimentWorkspaceHistory {
            record: item,
            command_id: command(id, revision),
            event_id: evidence.events[0].id.clone(),
            event_sequence: evidence.events[0].sequence,
        });
    }
    if previous.as_ref() != Some(&record) {
        return Err(integrity());
    }
    for revision in (record.revision + 1)..=MAX_REVISION {
        if store
            .read_native_experiment_workspace_original(id, revision)
            .map_err(storage)?
            .is_some()
        {
            return Err(integrity());
        }
    }
    Ok(last)
}
fn valid_transition(
    previous: Option<&ExperimentWorkspaceRecord>,
    next: &ExperimentWorkspaceRecord,
) -> bool {
    use ExperimentWorkspacePhase::*;
    let Some(previous) = previous else {
        return next.phase == Intent && next.revision == 1;
    };
    if next.revision != previous.revision + 1
        || next.identity != previous.identity
        || (previous.stop_requested && !next.stop_requested)
        || (previous.allocation_may_have_started && !next.allocation_may_have_started)
        || (previous.preparation_may_have_started && !next.preparation_may_have_started)
        || previous
            .allocation
            .as_ref()
            .is_some_and(|old| next.allocation.as_ref() != Some(old))
        || previous
            .preparation
            .as_ref()
            .is_some_and(|old| next.preparation.as_ref() != Some(old))
    {
        return false;
    }
    matches!(
        (previous.phase, next.phase),
        (Intent, AllocationStarted | StoppedBeforeEffects)
            | (
                AllocationStarted,
                AllocationObserved | ReconciliationRequired
            )
            | (
                AllocationObserved,
                PreparationStarted | ReconciliationRequired
            )
            | (
                PreparationStarted,
                PreparedEvidence | ReconciliationRequired
            )
    ) || (matches!(previous.phase, PreparedEvidence | ReconciliationRequired)
        && next.phase == ReconciliationRequired
        && !previous.stop_requested
        && next.stop_requested)
}
fn validate_record(
    r: &ExperimentWorkspaceRecord,
    reservation: &ExperimentReservationHistory,
) -> Result<()> {
    use ExperimentWorkspacePhase::*;
    if r.revision == 0
        || r.revision > MAX_REVISION
        || r.identity != identity(reservation)
        || r.execution_available
        || (r.preparation_may_have_started && !r.allocation_may_have_started)
        || r.allocation
            .as_ref()
            .is_some_and(|o| !valid_observation(o, None))
        || r.preparation
            .as_ref()
            .is_some_and(|o| !valid_observation(o, Some(&r.identity.fixture_manifest_digest)))
        || (r.preparation.is_some() && (r.allocation.is_none() || !r.preparation_may_have_started))
        || (r.allocation.is_some() && !r.allocation_may_have_started)
        || match r.phase {
            Intent => r.revision != 1 || r.stop_requested || r.allocation_may_have_started,
            AllocationStarted => {
                !r.allocation_may_have_started
                    || r.preparation_may_have_started
                    || r.allocation.is_some()
            }
            AllocationObserved => r.allocation.is_none() || r.preparation_may_have_started,
            PreparationStarted => {
                r.allocation.is_none() || !r.preparation_may_have_started || r.preparation.is_some()
            }
            PreparedEvidence => r.preparation.is_none(),
            ReconciliationRequired => !r.allocation_may_have_started,
            StoppedBeforeEffects => !r.stop_requested || r.allocation_may_have_started,
        }
    {
        return Err(integrity());
    }
    Ok(())
}
fn valid_observation(o: &ExperimentBackendObservation, fixture: Option<&String>) -> bool {
    hash_valid(&o.digest) && o.fixture_manifest_digest.as_ref() == fixture
}
fn hash_valid(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn current(store: &Store, session: &CoreSession) -> Result<ProjectionGuard> {
    let state = ExecutionAuthority::new(store).snapshot()?;
    if state.core_instance != Some(session.instance())
        || state.core_generation != session.generation()
    {
        return Err(integrity());
    }
    Ok(ProjectionGuard {
        key: execution::KEY.into(),
        expected_revision: state.revision,
    })
}
fn key(id: Uuid) -> String {
    format!("qualification.experiment.workspace.v1.{id}")
}
fn command(id: Uuid, revision: u64) -> String {
    format!("experiment-workspace:{id}:{revision}")
}
fn value(v: &impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(v).map_err(persistence)
}
fn event(record: &ExperimentWorkspaceRecord) -> Result<NewEvent> {
    Ok(NewEvent::new(
        EVENTS,
        "experimentWorkspaceObserved",
        value(record)?,
    ))
}
fn integrity() -> Error {
    Error::Permission("Experiment workspace evidence or owner is unavailable".into())
}
fn persistence(e: impl std::fmt::Display) -> Error {
    Error::Persistence(e.to_string())
}
fn storage(error: codeswitch_storage::Error) -> Error {
    use codeswitch_storage::Error::*;
    match error {
        Json(_)
        | IntegrityFailed
        | IdempotencyConflict
        | RevisionConflict { .. }
        | GuardConflict { .. }
        | DispatchGuardMismatch
        | DispatchIdentityChanged => integrity(),
        other => persistence(other),
    }
}
#[cfg(not(test))]
fn fault_before_commit() -> Result<()> {
    Ok(())
}
#[cfg(not(test))]
fn fault_after_commit() -> Result<()> {
    Ok(())
}
#[cfg(test)]
#[path = "experiment_workspace_tests.rs"]
mod tests;
#[cfg(test)]
use tests::{fault_after_commit, fault_before_commit};
