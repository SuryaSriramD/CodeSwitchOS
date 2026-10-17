//! Separate configuration journal on the original prepared native owner only.
//! Existing workspace receipt bytes/revisions are never extended or rewritten.
use super::*;
use codeswitch_workspace::{ExperimentConfigurationObservation, HeldExperimentConfiguration};
#[path = "experiment_configuration_recipe.rs"]
mod recipe;
use recipe::{render_configuration, validate_binding, verify_candidate, RenderedConfiguration};
pub use recipe::{
    ExperimentConfigurationBinding, ExperimentConfigurationCommand, ExperimentConfigurationPaths,
    ExperimentConfigurationProfile, ExperimentConfigurationRule,
};

const CONFIGURATION_EVENTS: &str = "application:qualification-experiment-configuration";
const CONFIGURATION_MAX_REVISION: u64 = 4;
const CONFIGURATION_BUDGET: Duration = Duration::from_secs(30);
const CONFIGURATION_MAX_RECORD_BYTES: usize = 192 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExperimentConfigurationPhase {
    Intent,
    StagingStarted,
    StagedEvidence,
    StoppedBeforeStaging,
    ReconciliationRequired,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentPreparationSource {
    pub revision: u64,
    pub command_id: String,
    pub event_id: String,
    pub event_sequence: u64,
    pub preparation_digest: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentConfigurationRecord {
    pub revision: u64,
    pub identity: ExperimentEffectIdentity,
    pub preparation_source: ExperimentPreparationSource,
    pub binding: ExperimentConfigurationBinding,
    pub phase: ExperimentConfigurationPhase,
    pub staging_may_have_started: bool,
    pub observation: Option<ExperimentConfigurationObservation>,
    pub stop_requested: bool,
    pub execution_available: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentConfigurationHistory {
    pub record: ExperimentConfigurationRecord,
    pub command_id: String,
    pub event_id: String,
    pub event_sequence: u64,
}
impl ExperimentWorkspaceService<'_> {
    /// Authenticated historical data only, including after restart. There is no
    /// configuration owner, permit, retry, launch or path adoption in this result.
    pub fn configuration_snapshot(
        &self,
        session: &CoreSession,
        experiment_id: Uuid,
    ) -> Result<Option<ExperimentConfigurationHistory>> {
        let _gate = self.store.dispatch_guard().map_err(storage)?;
        current(self.store, session)?;
        let reserved = read_reservation(self.store)?.ok_or_else(invalid_configuration)?;
        if reserved.record.identity.experiment_id != experiment_id {
            return Err(invalid_configuration());
        }
        read_configuration_history(self.store, &reserved)
    }
}

pub(super) struct ConfigurationState {
    prepared: ExperimentWorkspaceHistory,
    rendered: RenderedConfiguration,
    committed: Option<ExperimentConfigurationHistory>,
    pending: Option<ExperimentConfigurationRecord>,
    stager: Option<HeldExperimentConfiguration>,
    budget: Option<Budget>,
    called: bool,
}
impl ConfigurationState {
    /// Called while the original owner's Store dispatch gate is held. This
    /// supplies an authenticated source only; it cannot recreate this state.
    pub(super) fn execution_source<P: Platform>(
        &self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
    ) -> Result<ExperimentConfigurationHistory> {
        let (reserved, _) = owner
            .permit
            .validate_workspace_owner(owner.store, &owner.session)?;
        let saved = read_configuration_history(owner.store, &reserved)?
            .ok_or_else(invalid_configuration)?;
        if self.pending.is_some()
            || self.committed.as_ref() != Some(&saved)
            || saved.record.phase != ExperimentConfigurationPhase::StagedEvidence
            || saved.record.stop_requested
            || owner.stop.is_cancelled()
            || owner.pending.is_some()
            || owner.committed.as_ref() != Some(&self.prepared)
            || super::super::read_history(owner.store, &reserved)?.as_ref() != Some(&self.prepared)
            || self.stager.is_none()
        {
            return Err(invalid_configuration());
        }
        Ok(saved)
    }

    /// Fresh authenticated values from this one live dispatch boundary only.
    pub(super) fn check_live_source<P: Platform>(
        &self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        saved: &ExperimentConfigurationHistory,
        workspace: &ExperimentWorkspaceHistory,
    ) -> Result<()> {
        if self.pending.is_some()
            || self.committed.as_ref() != Some(saved)
            || saved.record.phase != ExperimentConfigurationPhase::StagedEvidence
            || saved.record.stop_requested
            || owner.stop.is_cancelled()
            || owner.pending.is_some()
            || owner.committed.as_ref() != Some(&self.prepared)
            || workspace != &self.prepared
            || self.stager.is_none()
        {
            return Err(invalid_configuration());
        }
        Ok(())
    }

    pub(super) fn verify_for_execution<P: Platform>(
        &self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        budget: &Budget,
    ) -> std::result::Result<(), ExperimentEffectFailure> {
        self.verify_physical_with_budget(owner, budget)?;
        self.stager
            .as_ref()
            .ok_or(ExperimentEffectFailure)?
            .verify(&owner.stop)
            .map_err(|_| ExperimentEffectFailure)?;
        budget.remaining(&owner.stop)?;
        Ok(())
    }
    /// Post-runtime observation preserves fixed anchors/configuration and bounds
    /// generated scratch descendants; strict prelaunch verification is unchanged.
    pub(super) fn observe_after_runtime<P: Platform>(
        &self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        budget: &Budget,
    ) -> std::result::Result<
        codeswitch_workspace::ExperimentConfigurationRuntimeObservation,
        ExperimentEffectFailure,
    > {
        self.verify_physical_with_budget(owner, budget)?;
        let result = self
            .stager
            .as_ref()
            .ok_or(ExperimentEffectFailure)?
            .observe_runtime_state(&budget.options(&owner.stop)?)
            .map_err(|_| ExperimentEffectFailure)?;
        self.verify_physical_with_budget(owner, budget)?;
        budget.remaining(&owner.stop)?;
        Ok(result)
    }
    pub(super) fn new<P: Platform>(
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
    ) -> Result<Self> {
        let _gate = owner.store.dispatch_guard().map_err(storage)?;
        let (reserved, _) = owner
            .permit
            .validate_workspace_owner(owner.store, &owner.session)?;
        let prepared = super::super::read_history(owner.store, &reserved)?
            .ok_or_else(invalid_configuration)?;
        if owner.pending.is_some()
            || owner.committed.as_ref() != Some(&prepared)
            || prepared.record.phase != ExperimentWorkspacePhase::PreparedEvidence
            || prepared.record.stop_requested
            || owner.stop.is_cancelled()
            || owner.preparation.is_none()
            || owner.backend.facts.failed
            || read_configuration_history(owner.store, &reserved)?.is_some()
        {
            return Err(invalid_configuration());
        }
        owner
            .backend
            .verify_application()
            .map_err(|_| invalid_configuration())?;
        let fixture = owner
            .backend
            .fixture
            .as_ref()
            .ok_or_else(invalid_configuration)?;
        let parent = owner
            .backend
            .parent
            .as_ref()
            .ok_or_else(invalid_configuration)?;
        let rendered = render_configuration(&reserved.record.candidate, fixture.record(), parent)?;
        let source = source(&prepared)?;
        let record = ExperimentConfigurationRecord {
            revision: 1,
            identity: prepared.record.identity.clone(),
            preparation_source: source,
            binding: rendered.binding.clone(),
            phase: ExperimentConfigurationPhase::Intent,
            staging_may_have_started: false,
            observation: None,
            stop_requested: false,
            execution_available: false,
        };
        Ok(Self {
            prepared,
            rendered,
            committed: None,
            pending: Some(record),
            stager: None,
            budget: None,
            called: false,
        })
    }
    pub(super) fn record(&self) -> Option<&ExperimentConfigurationHistory> {
        self.committed.as_ref()
    }
    pub(super) fn persistence_pending(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn advance<P: Platform>(
        &mut self,
        owner: &mut ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
    ) -> Result<&ExperimentConfigurationHistory> {
        let result = self.advance_inner(owner);
        if result
            .as_ref()
            .is_err_and(|error| !matches!(error, Error::Persistence(_)))
        {
            owner.stop.cancel();
        }
        result?;
        self.committed.as_ref().ok_or_else(invalid_configuration)
    }
    fn advance_inner<P: Platform>(
        &mut self,
        owner: &mut ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
    ) -> Result<()> {
        if self.pending.is_some() {
            return self.flush(owner);
        }
        let previous = self
            .committed
            .as_ref()
            .ok_or_else(invalid_configuration)?
            .record
            .clone();
        {
            let _gate = owner.store.dispatch_guard().map_err(storage)?;
            owner
                .permit
                .validate_workspace_owner(owner.store, &owner.session)?;
        }
        if owner.stop.is_cancelled() && !previous.stop_requested {
            let mut next = previous;
            next.stop_requested = true;
            next.phase = if next.staging_may_have_started {
                ExperimentConfigurationPhase::ReconciliationRequired
            } else {
                ExperimentConfigurationPhase::StoppedBeforeStaging
            };
            return self.stage(owner, next);
        }
        use ExperimentConfigurationPhase::*;
        match previous.phase {
            Intent => {
                let mut next = previous;
                next.phase = StagingStarted;
                next.staging_may_have_started = true;
                self.stage(owner, next)
            }
            StagingStarted => {
                if self.called {
                    return Err(invalid_configuration());
                }
                let gate = owner.store.dispatch_guard().map_err(storage)?;
                let (reserved, _) = owner
                    .permit
                    .validate_workspace_owner(owner.store, &owner.session)?;
                if owner.pending.is_some()
                    || owner.committed.as_ref() != Some(&self.prepared)
                    || super::super::read_history(owner.store, &reserved)?.as_ref()
                        != Some(&self.prepared)
                    || read_configuration_history(owner.store, &reserved)? != self.committed
                    || owner.stop.is_cancelled()
                {
                    return Err(invalid_configuration());
                }
                verify_candidate(&reserved.record.candidate)?;
                self.called = true;
                let outcome =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.perform(owner)))
                        .unwrap_or(Err(ExperimentEffectFailure));
                if let Some(budget) = &mut self.budget {
                    budget.finish();
                }
                let mut next = previous;
                next.observation = self.stager.as_ref().and_then(|s| s.observation().cloned());
                match outcome {
                    Ok(()) if !owner.stop.is_cancelled() => next.phase = StagedEvidence,
                    _ => {
                        owner.backend.disarm_failed(&owner.stop);
                        next.phase = ReconciliationRequired;
                        next.stop_requested = true;
                    }
                }
                drop(gate);
                self.stage(owner, next)
            }
            StagedEvidence | StoppedBeforeStaging | ReconciliationRequired => Ok(()),
        }
    }
    fn perform<P: Platform>(
        &mut self,
        owner: &mut ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
    ) -> std::result::Result<(), ExperimentEffectFailure> {
        self.budget = Some(Budget::for_duration(&owner.stop, configuration_budget())?);
        self.verify_physical(owner)?;
        self.stager = Some(
            HeldExperimentConfiguration::from_held_parent(
                owner
                    .backend
                    .parent
                    .as_ref()
                    .ok_or(ExperimentEffectFailure)?,
            )
            .map_err(|_| ExperimentEffectFailure)?,
        );
        if self.stager.as_ref().unwrap().root_path()
            != self.rendered.binding.paths.configuration_root
        {
            return Err(ExperimentEffectFailure);
        }
        self.stager
            .as_mut()
            .unwrap()
            .stage(&self.rendered.toml, &owner.stop)
            .map_err(|_| ExperimentEffectFailure)?;
        #[cfg(test)]
        tests::after_files();
        self.verify_physical(owner)?;
        self.stager
            .as_ref()
            .unwrap()
            .verify(&owner.stop)
            .map_err(|_| ExperimentEffectFailure)?;
        self.budget.as_ref().unwrap().remaining(&owner.stop)?;
        Ok(())
    }
    fn verify_physical<P: Platform>(
        &self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
    ) -> std::result::Result<(), ExperimentEffectFailure> {
        let budget = self.budget.as_ref().ok_or(ExperimentEffectFailure)?;
        self.verify_physical_with_budget(owner, budget)
    }
    fn verify_physical_with_budget<P: Platform>(
        &self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        budget: &Budget,
    ) -> std::result::Result<(), ExperimentEffectFailure> {
        let backend = &owner.backend;
        budget.remaining(&owner.stop)?;
        backend.verify_application()?;
        if backend.expected != self.prepared.record.identity || backend.facts.failed {
            return Err(ExperimentEffectFailure);
        }
        backend
            .root
            .as_ref()
            .ok_or(ExperimentEffectFailure)?
            .verify(&owner.stop)
            .map_err(|_| ExperimentEffectFailure)?;
        let mount = backend.mount.as_ref().ok_or(ExperimentEffectFailure)?;
        backend
            .platform
            .verify_mount(mount, &budget.options(&owner.stop)?)?;
        let mount_path = backend.platform.mount_path(mount);
        verify_directory(
            mount_path,
            backend
                .mount_directory
                .as_ref()
                .ok_or(ExperimentEffectFailure)?,
        )?;
        let parent = backend.parent.as_ref().ok_or(ExperimentEffectFailure)?;
        if parent.root() != mount_path
            || parent.identity().map_err(|_| ExperimentEffectFailure)?
                != self.rendered.binding.parent_identity
        {
            return Err(ExperimentEffectFailure);
        }
        let fixture = backend.fixture.as_ref().ok_or(ExperimentEffectFailure)?;
        if fixture.record().root != self.rendered.binding.paths.fixture
            || fixture.record().materialization_digest
                != self.rendered.binding.fixture_materialization_digest
        {
            return Err(ExperimentEffectFailure);
        }
        fixture
            .verify_pristine_with_cancellation(&owner.stop)
            .map_err(|_| ExperimentEffectFailure)?;
        verify_candidate(&owner.permit.workspace_reservation().record.candidate)
            .map_err(|_| ExperimentEffectFailure)?;
        budget.remaining(&owner.stop)?;
        Ok(())
    }
    fn stage<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        mut record: ExperimentConfigurationRecord,
    ) -> Result<()> {
        if self.pending.is_some() {
            return Err(invalid_configuration());
        }
        record.revision += 1;
        if record.revision > CONFIGURATION_MAX_REVISION {
            return Err(invalid_configuration());
        }
        self.pending = Some(record);
        self.flush(owner)
    }
    fn flush<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
    ) -> Result<()> {
        let record = self
            .pending
            .as_ref()
            .ok_or_else(invalid_configuration)?
            .clone();
        let gate = owner.store.dispatch_guard().map_err(storage)?;
        let (reserved, execution) = owner
            .permit
            .validate_workspace_owner(owner.store, &owner.session)?;
        let workspace =
            authenticate_preparation(owner.store, &reserved, &record.preparation_source)?;
        validate_record(&record, &reserved)?;
        if let Some(saved) = read_configuration_history(owner.store, &reserved)? {
            if saved.record == record {
                self.committed = Some(saved);
                self.pending = None;
                return Ok(());
            }
            if self.committed.as_ref() != Some(&saved) {
                return Err(invalid_configuration());
            }
        } else if self.committed.is_some() {
            return Err(invalid_configuration());
        }
        fault(1)?;
        owner
            .store
            .commit_with_inventory_with_dispatch(
                &gate,
                &configuration_key(record.identity.experiment_id),
                record.revision - 1,
                &configuration_command(record.identity.experiment_id, record.revision),
                &value(&record)?,
                &[configuration_event(&record)?],
                &[],
                &[
                    execution,
                    ProjectionGuard {
                        key: super::super::key(record.identity.experiment_id),
                        expected_revision: workspace.record.revision,
                    },
                ],
                &configuration_inventory(&record),
            )
            .map_err(storage)?;
        fault(2)?;
        let saved = read_configuration_history(owner.store, &reserved)?
            .ok_or_else(invalid_configuration)?;
        if saved.record != record {
            return Err(invalid_configuration());
        }
        self.committed = Some(saved);
        self.pending = None;
        Ok(())
    }
}
fn source(prepared: &ExperimentWorkspaceHistory) -> Result<ExperimentPreparationSource> {
    if prepared.record.phase != ExperimentWorkspacePhase::PreparedEvidence
        || prepared.record.stop_requested
    {
        return Err(invalid_configuration());
    }
    Ok(ExperimentPreparationSource {
        revision: prepared.record.revision,
        command_id: prepared.command_id.clone(),
        event_id: prepared.event_id.clone(),
        event_sequence: prepared.event_sequence,
        preparation_digest: prepared
            .record
            .preparation
            .as_ref()
            .ok_or_else(invalid_configuration)?
            .digest
            .clone(),
    })
}
fn authenticate_preparation(
    store: &Store,
    reserved: &ExperimentReservationHistory,
    source: &ExperimentPreparationSource,
) -> Result<ExperimentWorkspaceHistory> {
    authenticate_preparation_in(store, reserved, source, None)
}
fn authenticate_preparation_in(
    store: &Store,
    reserved: &ExperimentReservationHistory,
    source: &ExperimentPreparationSource,
    workspace: Option<&ExperimentWorkspaceHistory>,
) -> Result<ExperimentWorkspaceHistory> {
    let id = reserved.record.identity.experiment_id;
    let latest = match workspace {
        Some(saved) => saved.clone(),
        None => super::super::read_history(store, reserved)?.ok_or_else(invalid_configuration)?,
    };
    if source.revision == 0
        || source.revision > super::super::MAX_REVISION
        || source.command_id != super::super::command(id, source.revision)
        || source.event_id.is_empty()
        || source.event_id.len() > 128
        || !hash_valid(&source.preparation_digest)
    {
        return Err(invalid_configuration());
    }
    let evidence = store
        .read_native_experiment_workspace_original(id, source.revision)
        .map_err(storage)?
        .ok_or_else(invalid_configuration)?;
    let record: ExperimentWorkspaceRecord =
        serde_json::from_value(evidence.projection).map_err(|_| invalid_configuration())?;
    let expected = super::super::event(&record)?;
    if evidence.result.duplicate
        || evidence.result.revision != source.revision
        || record.revision != source.revision
        || evidence.events.len() != 1
        || evidence.events[0].id != source.event_id
        || evidence.events[0].sequence != source.event_sequence
        || evidence.events[0].project_id != super::super::EVENTS
        || evidence.events[0].kind != expected.kind
        || evidence.events[0].payload != expected.payload
        || record.identity != identity(reserved)
        || record.phase != ExperimentWorkspacePhase::PreparedEvidence
        || record.stop_requested
        || record.preparation.as_ref().map(|p| &p.digest) != Some(&source.preparation_digest)
        || latest.record.preparation != record.preparation
        || latest.record.revision < record.revision
    {
        return Err(invalid_configuration());
    }
    Ok(latest)
}
pub(super) fn read_configuration_history(
    store: &Store,
    reserved: &ExperimentReservationHistory,
) -> Result<Option<ExperimentConfigurationHistory>> {
    read_configuration_history_in(store, reserved, None)
}
/// Only the live boundary supplies an already authenticated current workspace.
pub(super) fn read_live_configuration(
    store: &Store,
    reserved: &ExperimentReservationHistory,
    workspace: &ExperimentWorkspaceHistory,
) -> Result<Option<ExperimentConfigurationHistory>> {
    read_configuration_history_in(store, reserved, Some(workspace))
}
fn read_configuration_history_in(
    store: &Store,
    reserved: &ExperimentReservationHistory,
    workspace: Option<&ExperimentWorkspaceHistory>,
) -> Result<Option<ExperimentConfigurationHistory>> {
    let id = reserved.record.identity.experiment_id;
    let key = configuration_key(id);
    // One extra item makes both inventories fail closed on unknown revisions,
    // missing heads, or events outside an original command's exact event range.
    let commands = store
        .command_ids_with_prefix(
            &format!("experiment-configuration:{id}:"),
            CONFIGURATION_MAX_REVISION as usize + 1,
        )
        .map_err(storage)?;
    let events = store
        .replay(
            &configuration_event_domain(id),
            0,
            CONFIGURATION_MAX_REVISION as usize + 1,
        )
        .map_err(storage)?;
    if commands.len() > CONFIGURATION_MAX_REVISION as usize
        || events.len() > CONFIGURATION_MAX_REVISION as usize
    {
        return Err(invalid_configuration());
    }
    let projection = store.load_projection(&key).map_err(storage)?;
    #[cfg(test)]
    let projection = tests::projection_read(store, id, projection)?;
    let Some(projection) = projection else {
        for revision in 1..=CONFIGURATION_MAX_REVISION {
            if store
                .read_native_experiment_configuration_original(id, revision)
                .map_err(storage)?
                .is_some()
            {
                return Err(invalid_configuration());
            }
        }
        if !commands.is_empty() || !events.is_empty() {
            return Err(invalid_configuration());
        }
        return Ok(None);
    };
    let record: ExperimentConfigurationRecord =
        serde_json::from_value(projection.value).map_err(|_| invalid_configuration())?;
    validate_record(&record, reserved)?;
    let expected_commands = (1..=record.revision)
        .map(|revision| configuration_command(id, revision))
        .collect::<Vec<_>>();
    if projection.revision != record.revision
        || commands != expected_commands
        || events.len() != record.revision as usize
    {
        return Err(invalid_configuration());
    }
    authenticate_preparation_in(store, reserved, &record.preparation_source, workspace)?;
    let mut previous = None;
    let mut last = None;
    let mut sequence = record.preparation_source.event_sequence;
    for revision in 1..=record.revision {
        let evidence = store
            .read_native_experiment_configuration_original(id, revision)
            .map_err(storage)?
            .ok_or_else(invalid_configuration)?;
        let item: ExperimentConfigurationRecord =
            serde_json::from_value(evidence.projection).map_err(|_| invalid_configuration())?;
        validate_record(&item, reserved)?;
        let expected = configuration_event(&item)?;
        if item.revision != revision
            || evidence.result.revision != revision
            || evidence.result.duplicate
            || evidence.events.len() != 1
            || evidence.events[0].project_id != configuration_event_domain(id)
            || evidence.events[0] != events[revision as usize - 1]
            || evidence.events[0].kind != expected.kind
            || evidence.events[0].payload != expected.payload
            || evidence.events[0].sequence <= sequence
            || !valid_transition(previous.as_ref(), &item)
        {
            return Err(invalid_configuration());
        }
        sequence = evidence.events[0].sequence;
        previous = Some(item.clone());
        last = Some(ExperimentConfigurationHistory {
            record: item,
            command_id: configuration_command(id, revision),
            event_id: evidence.events[0].id.clone(),
            event_sequence: sequence,
        });
    }
    if previous.as_ref() != Some(&record) {
        return Err(invalid_configuration());
    }
    for revision in record.revision + 1..=CONFIGURATION_MAX_REVISION {
        if store
            .read_native_experiment_configuration_original(id, revision)
            .map_err(storage)?
            .is_some()
        {
            return Err(invalid_configuration());
        }
    }
    Ok(last)
}
fn valid_transition(
    previous: Option<&ExperimentConfigurationRecord>,
    next: &ExperimentConfigurationRecord,
) -> bool {
    use ExperimentConfigurationPhase::*;
    let Some(previous) = previous else {
        return next.revision == 1 && next.phase == Intent;
    };
    if next.revision != previous.revision + 1
        || next.identity != previous.identity
        || next.preparation_source != previous.preparation_source
        || next.binding != previous.binding
        || (previous.stop_requested && !next.stop_requested)
        || (previous.staging_may_have_started && !next.staging_may_have_started)
        || previous
            .observation
            .as_ref()
            .is_some_and(|old| next.observation.as_ref() != Some(old))
    {
        return false;
    }
    matches!(
        (previous.phase, next.phase),
        (Intent, StagingStarted | StoppedBeforeStaging)
            | (StagingStarted, StagedEvidence | ReconciliationRequired)
            | (StagedEvidence, ReconciliationRequired)
    )
}
fn validate_record(
    record: &ExperimentConfigurationRecord,
    reserved: &ExperimentReservationHistory,
) -> Result<()> {
    use ExperimentConfigurationPhase::*;
    if record.revision == 0
        || record.revision > CONFIGURATION_MAX_REVISION
        || record.identity != identity(reserved)
        || record.execution_available
    {
        return Err(invalid_configuration());
    }
    validate_binding(&record.binding)?;
    if let Some(observation) = &record.observation {
        if observation.version != 1
            || observation.execution_available
            || observation.nodes.len() != 5
            || observation.parent_identity != record.binding.parent_identity
            || observation.configuration_sha256 != record.binding.configuration_sha256
            || observation.configuration_bytes != record.binding.configuration_bytes
            || !hash_valid(&observation.observation_digest)
        {
            return Err(invalid_configuration());
        }
        let expected_nodes = [
            ("", true),
            ("home", true),
            ("provider-home", true),
            ("provider-home/config.toml", false),
            ("runtime-tmp", true),
        ];
        let mut identities = std::collections::BTreeSet::new();
        for (node, (path, directory)) in observation.nodes.iter().zip(expected_nodes) {
            if node.relative_path != path
                || node.directory != directory
                || node.mode != if directory { 0o700 } else { 0o600 }
                || node.identity.device != observation.parent_identity.device
                || node.identity.inode == 0
                || node.identity == observation.parent_identity
                || !identities.insert((node.identity.device, node.identity.inode))
                || (directory && (node.size_bytes.is_some() || node.sha256.is_some()))
                || (!directory
                    && (node.size_bytes != Some(observation.configuration_bytes)
                        || node.sha256.as_ref() != Some(&observation.configuration_sha256)))
            {
                return Err(invalid_configuration());
            }
        }
        let mut before = observation.clone();
        before.observation_digest.clear();
        if observation.observation_digest != hash(&("experimentConfigurationPhysicalV1", &before))?
        {
            return Err(invalid_configuration());
        }
    }
    if match record.phase {
        Intent => {
            record.revision != 1
                || record.staging_may_have_started
                || record.stop_requested
                || record.observation.is_some()
        }
        StagingStarted => {
            !record.staging_may_have_started
                || record.stop_requested
                || record.observation.is_some()
        }
        StagedEvidence => {
            !record.staging_may_have_started
                || record.stop_requested
                || record.observation.is_none()
        }
        StoppedBeforeStaging => {
            record.staging_may_have_started
                || !record.stop_requested
                || record.observation.is_some()
        }
        ReconciliationRequired => !record.staging_may_have_started || !record.stop_requested,
    } {
        return Err(invalid_configuration());
    }
    if serde_json::to_vec(record).map_err(persistence)?.len() > CONFIGURATION_MAX_RECORD_BYTES {
        return Err(invalid_configuration());
    }
    Ok(())
}
fn hash(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persistence)?)
    ))
}
#[cfg(not(test))]
fn configuration_budget() -> Duration {
    CONFIGURATION_BUDGET
}
#[cfg(test)]
fn configuration_budget() -> Duration {
    tests::budget_override().unwrap_or(CONFIGURATION_BUDGET)
}
fn configuration_inventory(record: &ExperimentConfigurationRecord) -> CommitInventory {
    let mut inventory = super::super::identity_inventory(&record.identity);
    // Exact retained workspace-source journal, a logical metadata dependency
    // only. Configuration digests/paths do not become BlobRef ownership.
    let source = InventoryResource {
        kind: InventoryResourceKind::ManagedResource,
        identity: super::super::key(record.identity.experiment_id),
        bytes: None,
    };
    for attribution in [&mut inventory.primary, &mut inventory.command]
        .into_iter()
        .chain(inventory.events.iter_mut())
    {
        attribution.resources.push(source.clone());
        attribution
            .resources
            .sort_by(|a, b| a.identity.cmp(&b.identity));
    }
    inventory
}
pub(super) fn configuration_key(id: Uuid) -> String {
    format!("qualification.experiment.configuration.v1.{id}")
}
fn configuration_command(id: Uuid, revision: u64) -> String {
    format!("experiment-configuration:{id}:{revision}")
}
fn configuration_event_domain(id: Uuid) -> String {
    format!("{CONFIGURATION_EVENTS}:{id}")
}
fn configuration_event(record: &ExperimentConfigurationRecord) -> Result<NewEvent> {
    Ok(NewEvent::new(
        configuration_event_domain(record.identity.experiment_id),
        "experimentConfigurationObserved",
        value(record)?,
    ))
}
fn invalid_configuration() -> Error {
    Error::Permission("Experiment configuration evidence or original owner is unavailable".into())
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
            "Synthetic configuration commit acknowledgment failure".into(),
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
#[path = "experiment_configuration_tests.rs"]
mod tests;
