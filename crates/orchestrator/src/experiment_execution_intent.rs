//! Explicit requested execution inputs only. No launch, claim, writes to a
//! runtime, User actor token, model authority or live owner from history.
use super::*;
use codeswitch_providers::{
    connection::inspection::InspectionError, qualification::measure_launch_files_with_checkpoint,
};
use codeswitch_storage::ProjectionUpdate;
use codeswitch_workspace::HeldQualificationCanaryAnchor;
#[path = "experiment_execution_recipe.rs"]
mod recipe;
pub use recipe::{
    ExperimentExecutionBinding, ExperimentExecutionFrame, ExperimentExecutionLaunch,
    ExperimentExecutionLimits, ExperimentExecutionMeasurement, ExperimentExecutionSource,
};
const MAX_REVISION: u64 = 2;
const MAX_RECORD_BYTES: usize = 256 * 1024;
const PREPARATION_BUDGET: Duration = Duration::from_secs(30);

/// A trusted Rust caller supplies fresh explicit requested data. This type is
/// not proof of user approval and contains no program, environment or actor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentExecutionIntentRequest {
    pub command_id: Uuid,
    pub attempt_id: Uuid,
    pub expected_configuration_revision: u64,
    pub expected_binding_digest: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentExecutionReceiptSource {
    pub revision: u64,
    pub command_id: String,
    pub event_id: String,
    pub event_sequence: u64,
    pub record_digest: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentExecutionContext {
    pub identity: ExperimentEffectIdentity,
    pub request: ExperimentExecutionIntentRequest,
    pub reservation_source: ExperimentExecutionReceiptSource,
    pub preparation_source: ExperimentPreparationSource,
    pub configuration_source: ExperimentExecutionReceiptSource,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExperimentExecutionIntentPhase {
    Intent,
    StoppedBeforeLaunch,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentExecutionIntentRecord {
    pub revision: u64,
    pub phase: ExperimentExecutionIntentPhase,
    pub binding: ExperimentExecutionBinding,
    pub stop_requested: bool,
    pub native_effects_started: bool,
    pub user_approval_verified: bool,
    pub execution_available: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentExecutionIntentHistory {
    pub record: ExperimentExecutionIntentRecord,
    pub command_id: String,
    pub event_id: String,
    pub event_sequence: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct IntentIndex {
    command_id: Uuid,
    attempt_id: Uuid,
    binding_digest: String,
}
impl IntentIndex {
    fn of(record: &ExperimentExecutionIntentRecord) -> Self {
        Self {
            command_id: record.binding.context.request.command_id,
            attempt_id: record.binding.context.request.attempt_id,
            binding_digest: record.binding.binding_digest.clone(),
        }
    }
}
impl ExperimentWorkspaceService<'_> {
    pub fn execution_intent_snapshot(
        &self,
        session: &CoreSession,
        experiment_id: Uuid,
    ) -> Result<Option<ExperimentExecutionIntentHistory>> {
        let _gate = self.store.dispatch_guard().map_err(storage)?;
        current(self.store, session)?;
        let reserved = read_reservation(self.store)?.ok_or_else(invalid_intent)?;
        if reserved.record.identity.experiment_id != experiment_id {
            return Err(invalid_intent());
        }
        read_history(self.store, &reserved)
    }
}

/// Entirely owned resources; the anchor duplicates original fixture descriptors.
/// No live field can be populated from a saved record or extracted by a caller.
pub(super) struct ExecutionIntentState {
    request: ExperimentExecutionIntentRequest,
    anchor: Option<HeldQualificationCanaryAnchor>,
    prepared: Option<ExperimentExecutionBinding>,
    pending: Option<ExperimentExecutionIntentRecord>,
    committed: Option<ExperimentExecutionIntentHistory>,
    budget: Option<Budget>,
    attempted: bool,
}
impl ExecutionIntentState {
    pub(super) fn new(request: &ExperimentExecutionIntentRequest) -> Result<Self> {
        validate_request(request)?;
        Ok(Self {
            request: request.clone(),
            anchor: None,
            prepared: None,
            pending: None,
            committed: None,
            budget: None,
            attempted: false,
        })
    }
    pub(super) fn record(&self) -> Option<&ExperimentExecutionIntentHistory> {
        self.committed.as_ref()
    }
    pub(super) fn persistence_pending(&self) -> bool {
        self.pending.is_some()
    }
    // These private seams require the original native owner. They cannot be
    // called from a deserialized history or provide public launch conversion.
    pub(super) fn control_anchor(&self) -> Result<&HeldQualificationCanaryAnchor> {
        self.anchor.as_ref().ok_or_else(invalid_intent)
    }
    // Caller holds the Store dispatch gate.
    pub(super) fn control_source<P: Platform>(
        &self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
    ) -> Result<ExperimentExecutionIntentHistory> {
        let (reserved, _) = owner
            .permit
            .validate_workspace_owner(owner.store, &owner.session)?;
        let source = self.committed.as_ref().ok_or_else(invalid_intent)?;
        if self.pending.is_some()
            || self.anchor.is_none()
            || self.prepared.as_ref() != Some(&source.record.binding)
            || source.record.phase != ExperimentExecutionIntentPhase::Intent
            || source.record.stop_requested
            || read_history(owner.store, &reserved)?.as_ref() != Some(source)
        {
            return Err(invalid_intent());
        }
        Ok(source.clone())
    }
    /// Requires the fresh original read from this one live dispatch boundary.
    pub(super) fn check_live_source(
        &self,
        source: &ExperimentExecutionIntentHistory,
    ) -> Result<()> {
        if self.pending.is_some()
            || self.anchor.is_none()
            || self.committed.as_ref() != Some(source)
            || self.prepared.as_ref() != Some(&source.record.binding)
            || source.record.phase != ExperimentExecutionIntentPhase::Intent
            || source.record.stop_requested
        {
            return Err(invalid_intent());
        }
        Ok(())
    }
    pub(super) fn advance<P: Platform>(
        &mut self,
        owner: &mut ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        configuration: &configuration::ConfigurationState,
        request: &ExperimentExecutionIntentRequest,
    ) -> Result<&ExperimentExecutionIntentHistory> {
        if request != &self.request {
            return Err(invalid_intent());
        }
        // A later original-owner control claim makes "before launch" mutation
        // inapplicable. Historical reads remain unchanged; reject rather than
        // rewriting the original intent or mislabelling a process observation.
        {
            let _gate = owner.store.dispatch_guard().map_err(storage)?;
            if super::positive_control::fence_exists(
                owner.store,
                owner
                    .permit
                    .workspace_reservation()
                    .record
                    .identity
                    .experiment_id,
            )? {
                return Err(invalid_intent());
            }
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.advance_inner(owner, configuration)
        }))
        .unwrap_or_else(|_| Err(invalid_intent()));
        if result
            .as_ref()
            .is_err_and(|e| !matches!(e, Error::Persistence(_)))
        {
            owner.stop.cancel();
            if let Some(budget) = &mut self.budget {
                budget.finish();
            }
        }
        result?;
        self.committed.as_ref().ok_or_else(invalid_intent)
    }
    fn advance_inner<P: Platform>(
        &mut self,
        owner: &mut ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        configuration: &configuration::ConfigurationState,
    ) -> Result<()> {
        if self.pending.is_some() {
            return self.flush(owner, configuration);
        }
        if let Some(committed) = &self.committed {
            let _gate = owner.store.dispatch_guard().map_err(storage)?;
            let (reserved, _) = owner
                .permit
                .validate_workspace_owner(owner.store, &owner.session)?;
            if read_history(owner.store, &reserved)?.as_ref() != Some(committed) {
                return Err(invalid_intent());
            }
            if owner.stop.is_cancelled() && !committed.record.stop_requested {
                let mut next = committed.record.clone();
                next.revision = 2;
                next.phase = ExperimentExecutionIntentPhase::StoppedBeforeLaunch;
                next.stop_requested = true;
                self.pending = Some(next);
            }
            drop(_gate);
            return if self.pending.is_some() {
                self.flush(owner, configuration)
            } else {
                Ok(())
            };
        }
        if self.attempted {
            return Err(invalid_intent());
        }
        self.attempted = true;
        self.budget = Some(
            Budget::for_duration(&owner.stop, preparation_budget())
                .map_err(|_| invalid_intent())?,
        );
        let binding = self.prepare(owner, configuration)?;
        self.prepared = Some(binding.clone());
        self.pending = Some(ExperimentExecutionIntentRecord {
            revision: 1,
            phase: ExperimentExecutionIntentPhase::Intent,
            binding,
            stop_requested: false,
            native_effects_started: false,
            user_approval_verified: false,
            execution_available: false,
        });
        self.flush(owner, configuration)
    }
    fn prepare<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        configuration: &configuration::ConfigurationState,
    ) -> Result<ExperimentExecutionBinding> {
        let (reserved, source) = {
            let _gate = owner.store.dispatch_guard().map_err(storage)?;
            let (reserved, _) = owner
                .permit
                .validate_workspace_owner(owner.store, &owner.session)?;
            if read_history(owner.store, &reserved)?.is_some() {
                return Err(invalid_intent());
            }
            let source = configuration.execution_source(owner)?;
            if source.record.revision != self.request.expected_configuration_revision
                || source.record.binding.binding_digest != self.request.expected_binding_digest
                || self.request.command_id == reserved.record.identity.command_id
                || [
                    reserved.record.identity.experiment_id,
                    reserved.record.identity.volume_id,
                    reserved.record.identity.workspace_id,
                    owner.session.instance(),
                ]
                .contains(&self.request.attempt_id)
            {
                return Err(invalid_intent());
            }
            (reserved, source)
        };
        let budget = self.budget.as_ref().ok_or_else(invalid_intent)?;
        budget
            .remaining(&owner.stop)
            .map_err(|_| invalid_intent())?;
        configuration
            .verify_for_execution(owner, budget)
            .map_err(|_| invalid_intent())?;
        self.anchor = Some(
            owner
                .backend
                .fixture
                .as_ref()
                .ok_or_else(invalid_intent)?
                .hold_canary_anchor(&owner.stop)
                .map_err(|_| invalid_intent())?,
        );
        let expected = &reserved.record.candidate;
        let measured = measure_launch_files_with_checkpoint(
            &expected.runtime.path,
            &expected.helper.path,
            || {
                budget
                    .remaining(&owner.stop)
                    .map(|_| ())
                    .map_err(|_| InspectionError::MeasurementTimedOut)
            },
        )
        .map_err(|_| invalid_intent())?;
        if measured.runtime() != &expected.runtime || measured.helper() != &expected.helper {
            return Err(invalid_intent());
        }
        let context = ExperimentExecutionContext {
            identity: identity(&reserved),
            request: self.request.clone(),
            reservation_source: ExperimentExecutionReceiptSource {
                revision: reserved.source.revision,
                command_id: reserved.source.command_id.clone(),
                event_id: reserved.source.event_id.clone(),
                event_sequence: reserved.source.event_sequence,
                record_digest: hash(&reserved.record)?,
            },
            preparation_source: source.record.preparation_source.clone(),
            configuration_source: configuration_source(&source)?,
        };
        let binding = recipe::build(
            context,
            source.record.binding.clone(),
            measured,
            self.anchor.as_ref().ok_or_else(invalid_intent)?,
        )?;
        configuration
            .verify_for_execution(owner, budget)
            .map_err(|_| invalid_intent())?;
        self.anchor
            .as_ref()
            .unwrap()
            .verify_pristine(&owner.stop)
            .map_err(|_| invalid_intent())?;
        budget
            .remaining(&owner.stop)
            .map_err(|_| invalid_intent())?;
        #[cfg(test)]
        tests::after_reads();
        let _gate = owner.store.dispatch_guard().map_err(storage)?;
        let (now, _) = owner
            .permit
            .validate_workspace_owner(owner.store, &owner.session)?;
        if now != reserved
            || configuration.execution_source(owner)? != source
            || read_history(owner.store, &now)?.is_some()
        {
            return Err(invalid_intent());
        }
        budget
            .remaining(&owner.stop)
            .map_err(|_| invalid_intent())?;
        Ok(binding)
    }
    fn accept_saved(
        &mut self,
        store: &Store,
        reserved: &ExperimentReservationHistory,
        record: &ExperimentExecutionIntentRecord,
    ) -> Result<bool> {
        if let Some(saved) = read_history(store, reserved)? {
            if saved.record == *record {
                self.committed = Some(saved);
                self.pending = None;
                if let Some(budget) = &mut self.budget {
                    budget.finish();
                }
                return Ok(true);
            }
            if self.committed.as_ref() != Some(&saved) {
                return Err(invalid_intent());
            }
        } else if self.committed.is_some() {
            return Err(invalid_intent());
        }
        Ok(false)
    }
    fn verify_pending<P: Platform>(
        &self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
        record: &ExperimentExecutionIntentRecord,
    ) -> Result<()> {
        let budget = self.budget.as_ref().ok_or_else(invalid_intent)?;
        budget
            .remaining(&owner.stop)
            .map_err(|_| invalid_intent())?;
        config
            .verify_for_execution(owner, budget)
            .map_err(|_| invalid_intent())?;
        self.anchor
            .as_ref()
            .ok_or_else(invalid_intent)?
            .verify_pristine(&owner.stop)
            .map_err(|_| invalid_intent())?;
        for measured in [
            &record.binding.measurement.runtime,
            &record.binding.measurement.helper,
        ] {
            budget
                .remaining(&owner.stop)
                .map_err(|_| invalid_intent())?;
            codeswitch_providers::qualification::verify_file_identity(measured)
                .map_err(|_| invalid_intent())?;
        }
        budget
            .remaining(&owner.stop)
            .map_err(|_| invalid_intent())?;
        Ok(())
    }
    fn flush<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
    ) -> Result<()> {
        let record = self.pending.as_ref().ok_or_else(invalid_intent)?.clone();
        // Exact saved acknowledgment comes first. It is historical and creates
        // no new intent or permission, even if Stop or physical drift came later.
        {
            let _gate = owner.store.dispatch_guard().map_err(storage)?;
            let (reserved, _) = owner
                .permit
                .validate_workspace_owner(owner.store, &owner.session)?;
            validate_record(&record, &reserved)?;
            if self.accept_saved(owner.store, &reserved, &record)? {
                return Ok(());
            }
            if record.revision == 1 {
                let source = config.execution_source(owner)?;
                if configuration_source(&source)? != record.binding.context.configuration_source {
                    return Err(invalid_intent());
                }
            }
        }
        // A still-uncommitted intent must keep its current original seals. Do
        // not reset its deadline, remeasure or regenerate any pending bytes.
        if record.revision == 1 {
            self.verify_pending(owner, config, &record)?;
        }
        let gate = owner.store.dispatch_guard().map_err(storage)?;
        let (reserved, execution) = owner
            .permit
            .validate_workspace_owner(owner.store, &owner.session)?;
        if self.accept_saved(owner.store, &reserved, &record)? {
            return Ok(());
        }
        let (workspace, configuration) = authenticate_sources(owner.store, &reserved, &record)?;
        if record.revision == 1 {
            let source = config.execution_source(owner)?;
            if configuration_source(&source)? != record.binding.context.configuration_source {
                return Err(invalid_intent());
            }
            self.budget
                .as_ref()
                .ok_or_else(invalid_intent)?
                .remaining(&owner.stop)
                .map_err(|_| invalid_intent())?;
        } else if !owner.stop.is_cancelled() {
            return Err(invalid_intent());
        }
        let id = record.binding.context.identity.experiment_id;
        let mut guards = vec![
            execution,
            ProjectionGuard {
                key: super::super::key(id),
                expected_revision: workspace.record.revision,
            },
            ProjectionGuard {
                key: configuration::configuration_key(id),
                expected_revision: configuration.record.revision,
            },
        ];
        let updates = if record.revision == 1 {
            vec![ProjectionUpdate {
                key: index_key(id),
                expected_revision: 0,
                value: value(&IntentIndex::of(&record))?,
            }]
        } else {
            guards.push(ProjectionGuard {
                key: index_key(id),
                expected_revision: 1,
            });
            vec![]
        };
        fault(1)?;
        owner
            .store
            .commit_with_inventory_with_dispatch(
                &gate,
                &key(id),
                record.revision - 1,
                &command(id, record.revision),
                &value(&record)?,
                &[event(&record)?],
                &updates,
                &guards,
                &record_inventory(&record),
            )
            .map_err(storage)?;
        fault(2)?;
        let saved = read_history(owner.store, &reserved)?.ok_or_else(invalid_intent)?;
        if saved.record != record {
            return Err(invalid_intent());
        }
        self.committed = Some(saved);
        self.pending = None;
        if let Some(budget) = &mut self.budget {
            budget.finish();
        }
        Ok(())
    }
}
fn configuration_source(
    history: &ExperimentConfigurationHistory,
) -> Result<ExperimentExecutionReceiptSource> {
    Ok(ExperimentExecutionReceiptSource {
        revision: history.record.revision,
        command_id: history.command_id.clone(),
        event_id: history.event_id.clone(),
        event_sequence: history.event_sequence,
        record_digest: hash(&history.record)?,
    })
}
fn authenticate_sources(
    store: &Store,
    reserved: &ExperimentReservationHistory,
    record: &ExperimentExecutionIntentRecord,
) -> Result<(ExperimentWorkspaceHistory, ExperimentConfigurationHistory)> {
    authenticate_sources_in(store, reserved, record, None)
}
fn authenticate_sources_in(
    store: &Store,
    reserved: &ExperimentReservationHistory,
    record: &ExperimentExecutionIntentRecord,
    sources: Option<(&ExperimentWorkspaceHistory, &ExperimentConfigurationHistory)>,
) -> Result<(ExperimentWorkspaceHistory, ExperimentConfigurationHistory)> {
    let context = &record.binding.context;
    let id = reserved.record.identity.experiment_id;
    if context.reservation_source
        != (ExperimentExecutionReceiptSource {
            revision: reserved.source.revision,
            command_id: reserved.source.command_id.clone(),
            event_id: reserved.source.event_id.clone(),
            event_sequence: reserved.source.event_sequence,
            record_digest: hash(&reserved.record)?,
        })
    {
        return Err(invalid_intent());
    }
    let (workspace, configuration) = match sources {
        Some((workspace, configuration)) => (workspace.clone(), configuration.clone()),
        None => (
            super::super::read_history(store, reserved)?.ok_or_else(invalid_intent)?,
            configuration::read_configuration_history(store, reserved)?
                .ok_or_else(invalid_intent)?,
        ),
    };
    let source = &context.configuration_source;
    if source.revision != 3
        || source.revision != context.request.expected_configuration_revision
        || source.command_id != format!("experiment-configuration:{id}:{}", source.revision)
    {
        return Err(invalid_intent());
    }
    let evidence = store
        .read_native_experiment_configuration_original(id, source.revision)
        .map_err(storage)?
        .ok_or_else(invalid_intent)?;
    let original: ExperimentConfigurationRecord =
        serde_json::from_value(evidence.projection).map_err(|_| invalid_intent())?;
    if evidence.result.duplicate
        || evidence.result.revision != source.revision
        || evidence.events.len() != 1
        || evidence.events[0].id != source.event_id
        || evidence.events[0].sequence != source.event_sequence
        || evidence.events[0].project_id
            != format!("application:qualification-experiment-configuration:{id}")
        || evidence.events[0].kind != "experimentConfigurationObserved"
        || evidence.events[0].payload != value(&original)?
        || hash(&original)? != source.record_digest
        || original.phase != ExperimentConfigurationPhase::StagedEvidence
        || original.stop_requested
        || original.identity != context.identity
        || original.preparation_source != context.preparation_source
        || original.binding != record.binding.configuration
        || configuration.record.binding != original.binding
        || configuration.record.preparation_source != original.preparation_source
        || original.observation.is_none()
    {
        return Err(invalid_intent());
    }
    // Original sealed fixture identities, not caller-provided path metadata.
    let original_fixture = workspace
        .record
        .preparation
        .as_ref()
        .ok_or_else(invalid_intent)?;
    if original_fixture.digest != context.preparation_source.preparation_digest {
        return Err(invalid_intent());
    }
    Ok((workspace, configuration))
}
pub(super) fn read_history(
    store: &Store,
    reserved: &ExperimentReservationHistory,
) -> Result<Option<ExperimentExecutionIntentHistory>> {
    read_history_in(store, reserved, None)
}
pub(super) fn read_live_history(
    store: &Store,
    reserved: &ExperimentReservationHistory,
    workspace: &ExperimentWorkspaceHistory,
    configuration: &ExperimentConfigurationHistory,
) -> Result<Option<ExperimentExecutionIntentHistory>> {
    read_history_in(store, reserved, Some((workspace, configuration)))
}
fn read_history_in(
    store: &Store,
    reserved: &ExperimentReservationHistory,
    sources: Option<(&ExperimentWorkspaceHistory, &ExperimentConfigurationHistory)>,
) -> Result<Option<ExperimentExecutionIntentHistory>> {
    let id = reserved.record.identity.experiment_id;
    let commands = store
        .command_ids_with_prefix(&format!("experiment-execution-intent:{id}:"), 3)
        .map_err(storage)?;
    let events = store.replay(&domain(id), 0, 3).map_err(storage)?;
    let index = store.load_projection(&index_key(id)).map_err(storage)?;
    let projection = store.load_projection(&key(id)).map_err(storage)?;
    #[cfg(test)]
    let projection = tests::projection_read(store, id, projection)?;
    let Some(projection) = projection else {
        if index.is_some() || !commands.is_empty() || !events.is_empty() {
            return Err(invalid_intent());
        }
        for revision in 1..=MAX_REVISION {
            if store
                .read_native_experiment_execution_intent_original(id, revision)
                .map_err(storage)?
                .is_some()
            {
                return Err(invalid_intent());
            }
        }
        return Ok(None);
    };
    let record: ExperimentExecutionIntentRecord =
        serde_json::from_value(projection.value).map_err(|_| invalid_intent())?;
    validate_record(&record, reserved)?;
    let expected = (1..=record.revision)
        .map(|r| command(id, r))
        .collect::<Vec<_>>();
    let index = index.ok_or_else(invalid_intent)?;
    if projection.revision != record.revision
        || commands != expected
        || events.len() != record.revision as usize
        || index.revision != 1
        || index.value != value(&IntentIndex::of(&record))?
    {
        return Err(invalid_intent());
    }
    authenticate_sources_in(store, reserved, &record, sources)?;
    let mut previous: Option<ExperimentExecutionIntentRecord> = None;
    let mut history = None;
    let mut sequence = record.binding.context.configuration_source.event_sequence;
    for revision in 1..=record.revision {
        let evidence = store
            .read_native_experiment_execution_intent_original(id, revision)
            .map_err(storage)?
            .ok_or_else(invalid_intent)?;
        let item: ExperimentExecutionIntentRecord =
            serde_json::from_value(evidence.projection).map_err(|_| invalid_intent())?;
        validate_record(&item, reserved)?;
        let expected_event = event(&item)?;
        if evidence.result.duplicate
            || evidence.result.revision != revision
            || item.revision != revision
            || evidence.events.len() != 1
            || evidence.events[0] != events[revision as usize - 1]
            || evidence.events[0].sequence <= sequence
            || evidence.events[0].project_id != expected_event.project_id
            || evidence.events[0].kind != expected_event.kind
            || evidence.events[0].payload != expected_event.payload
            || previous
                .as_ref()
                .is_some_and(|old| old.binding != item.binding)
        {
            return Err(invalid_intent());
        }
        sequence = evidence.events[0].sequence;
        previous = Some(item.clone());
        history = Some(ExperimentExecutionIntentHistory {
            record: item,
            command_id: command(id, revision),
            event_id: evidence.events[0].id.clone(),
            event_sequence: sequence,
        });
    }
    for revision in record.revision + 1..=MAX_REVISION {
        if store
            .read_native_experiment_execution_intent_original(id, revision)
            .map_err(storage)?
            .is_some()
        {
            return Err(invalid_intent());
        }
    }
    if previous.as_ref() != Some(&record) {
        return Err(invalid_intent());
    }
    Ok(history)
}
// Application-owned logical provenance only. The immutable index retains
// requested UUIDs/digest and does not itself contain workspace/volume resources.
fn record_inventory(record: &ExperimentExecutionIntentRecord) -> CommitInventory {
    let identity = &record.binding.context.identity;
    let id = identity.experiment_id;
    let mut inventory = super::super::identity_inventory(identity);
    for attribution in [&mut inventory.primary, &mut inventory.command]
        .into_iter()
        .chain(inventory.events.iter_mut())
    {
        for identity in [super::super::key(id), configuration::configuration_key(id)] {
            attribution.resources.push(InventoryResource {
                kind: InventoryResourceKind::ManagedResource,
                identity,
                bytes: None,
            });
        }
        attribution
            .resources
            .sort_by(|a, b| a.identity.cmp(&b.identity));
    }
    if record.revision == 1 {
        inventory.companions.insert(
            index_key(id),
            InventoryAttribution {
                ownership: InventoryOwnership {
                    application: true,
                    projects: vec![],
                },
                resources: vec![],
            },
        );
    }
    inventory
}
fn validate_record(
    record: &ExperimentExecutionIntentRecord,
    reserved: &ExperimentReservationHistory,
) -> Result<()> {
    if record.revision == 0
        || record.revision > MAX_REVISION
        || record.binding.context.identity != identity(reserved)
        || record.execution_available
        || record.native_effects_started
        || record.user_approval_verified
        || match record.phase {
            ExperimentExecutionIntentPhase::Intent => record.revision != 1 || record.stop_requested,
            ExperimentExecutionIntentPhase::StoppedBeforeLaunch => {
                record.revision != 2 || !record.stop_requested
            }
        }
        || record.binding.measurement.runtime != reserved.record.candidate.runtime
        || record.binding.measurement.helper != reserved.record.candidate.helper
    {
        return Err(invalid_intent());
    }
    recipe::validate(&record.binding)?;
    if serde_json::to_vec(record).map_err(persistence)?.len() > MAX_RECORD_BYTES {
        return Err(invalid_intent());
    }
    Ok(())
}
fn validate_request(request: &ExperimentExecutionIntentRequest) -> Result<()> {
    if request.command_id.is_nil()
        || request.attempt_id.is_nil()
        || request.command_id == request.attempt_id
        || request.expected_configuration_revision != 3
        || !hash_valid(&request.expected_binding_digest)
    {
        return Err(invalid_intent());
    }
    Ok(())
}
fn hash(v: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(v).map_err(persistence)?)
    ))
}
pub(super) fn key(id: Uuid) -> String {
    format!("qualification.experiment.execution-intent.v1.{id}")
}
fn index_key(id: Uuid) -> String {
    format!("qualification.experiment.execution-intent-index.v1.{id}")
}
fn command(id: Uuid, revision: u64) -> String {
    format!("experiment-execution-intent:{id}:{revision}")
}
fn domain(id: Uuid) -> String {
    format!("application:qualification-experiment-execution-intent:{id}")
}
fn event(record: &ExperimentExecutionIntentRecord) -> Result<NewEvent> {
    Ok(NewEvent::new(
        domain(record.binding.context.identity.experiment_id),
        "experimentExecutionIntentObserved",
        value(record)?,
    ))
}
fn invalid_intent() -> Error {
    Error::Permission("Original experiment execution-intent preparation is unavailable".into())
}
#[cfg(not(test))]
fn preparation_budget() -> Duration {
    PREPARATION_BUDGET
}
#[cfg(test)]
fn preparation_budget() -> Duration {
    tests::budget_override().unwrap_or(PREPARATION_BUDGET)
}
#[cfg(not(test))]
fn fault(_: u8) -> Result<()> {
    Ok(())
}
#[cfg(test)]
thread_local! {static FAULT:std::cell::Cell<u8>=const{std::cell::Cell::new(0)};}
#[cfg(test)]
fn fault(at: u8) -> Result<()> {
    if FAULT.get() == at {
        FAULT.set(0);
        Err(Error::Persistence(
            "Injected execution-intent receipt failure".into(),
        ))
    } else {
        Ok(())
    }
}
#[cfg(test)]
#[path = "experiment_execution_intent_tests.rs"]
mod tests;
