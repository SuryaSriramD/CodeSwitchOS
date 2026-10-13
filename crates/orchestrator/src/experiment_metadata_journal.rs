//! Historical metadata experiment receipts. No receipt can recreate live state.
use super::*;
use codeswitch_storage::ProjectionUpdate;

const MAX_RECORD_BYTES: usize = 256 * 1024;
const MAX_REVISION: u64 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentMetadataRequest {
    pub command_id: Uuid,
    pub attempt_id: Uuid,
    pub expected_configuration_revision: u64,
    pub expected_binding_digest: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExperimentMetadataPhase {
    StagingClaimed,
    LaunchesClaimed,
    Observed,
    ReconciliationRequired,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExperimentMetadataStage {
    Positive,
    Restricted,
    Metadata,
}
impl ExperimentMetadataStage {
    pub(super) const ALL: [Self; 3] = [Self::Positive, Self::Restricted, Self::Metadata];
    pub(super) fn runner(self) -> codeswitch_runner::QualificationExperimentStage {
        use codeswitch_runner::QualificationExperimentStage as S;
        match self {
            Self::Positive => S::StartupPositive,
            Self::Restricted => S::StartupRestricted,
            Self::Metadata => S::StartupMetadata,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExperimentMetadataFailure {
    Stopped,
    AuthorityLost,
    PhysicalChanged,
    StagingFailed,
    LaunchFailed,
    TransportFailed,
    ProtocolRejected,
    OutputLimit,
    InvalidTerminal,
    LoopbackRejected,
    Interrupted,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentMetadataBinding {
    pub identity: ExperimentEffectIdentity,
    pub request: ExperimentMetadataRequest,
    pub configuration_source: ExperimentExecutionReceiptSource,
    pub configuration_root: PathBuf,
    pub configuration_sha256: String,
    pub recipe_sha256: String,
    pub observer_source_sha256: String,
    pub binding_digest: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentMetadataLaunchClaim {
    pub stage: ExperimentMetadataStage,
    pub launch_bytes: String,
    pub launch_sha256: String,
    pub runtime: MeasuredExecutable,
    pub helper: MeasuredExecutable,
    pub wrapper: MeasuredExecutable,
    pub measurement_observed_at_ms: u64,
    pub working_directory_identity: codeswitch_workspace::QualificationPhysicalIdentity,
    pub canary: Option<StartupCanaryRequest>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentMetadataObservation {
    pub stage: ExperimentMetadataStage,
    pub spawn_attempted: bool,
    pub runner_binding: RunnerBinding,
    pub directory_identity: Option<codeswitch_runner::RunnerDirectoryIdentity>,
    pub process_id: Option<u32>,
    pub terminal_received: bool,
    pub terminal_reason: Option<StopReason>,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub stream: Option<codeswitch_runner::StreamObservation>,
    pub last_sequence: u64,
    pub stdout_bytes: u64,
    pub stderr_bytes: u64,
    pub stdout_sha256: String,
    pub stderr_sha256: String,
    pub input_bytes: u64,
    pub input_frames_written: usize,
    pub input_closed: bool,
    pub complete_received_stream: bool,
    pub accepted_control_transcript: Option<String>,
    pub configuration_subset_digest: Option<String>,
    pub observed_loopback_challenges: usize,
    pub fixed_stage_observed: bool,
    pub original_seals_observed: bool,
    pub descendant_quiescence_verified: bool,
    pub workspace_reconciled: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentMetadataRecord {
    pub revision: u64,
    pub phase: ExperimentMetadataPhase,
    pub binding: ExperimentMetadataBinding,
    /// True from the durable intent; a crash can hide a staging effect.
    pub staging_may_have_started: bool,
    pub staging_attempted: Option<bool>,
    pub staged_configuration: Option<codeswitch_workspace::ExperimentConfigurationObservation>,
    pub launches: Vec<ExperimentMetadataLaunchClaim>,
    pub observations: Vec<ExperimentMetadataObservation>,
    pub failure: Option<ExperimentMetadataFailure>,
    pub stop_requested: bool,
    pub execution_available: bool,
    pub qualification_advanced: bool,
    pub resources_released: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentMetadataHistory {
    pub record: ExperimentMetadataRecord,
    pub command_id: String,
    pub event_id: String,
    pub event_sequence: u64,
}
impl ExperimentWorkspaceService<'_> {
    /// Authenticated historical data only. No process, descriptor, loopback
    /// listener, input claim, or later execution permission is reconstructed.
    pub fn metadata_snapshot(
        &self,
        session: &CoreSession,
        experiment_id: Uuid,
    ) -> Result<Option<ExperimentMetadataHistory>> {
        let _gate = self.store.dispatch_guard().map_err(storage)?;
        current(self.store, session)?;
        let reserved = read_reservation(self.store)?.ok_or_else(invalid)?;
        if reserved.record.identity.experiment_id != experiment_id {
            return Err(invalid());
        }
        read_history(self.store, &reserved)
    }
}

pub(super) fn receipt(
    source: &ExperimentConfigurationHistory,
) -> Result<ExperimentExecutionReceiptSource> {
    Ok(ExperimentExecutionReceiptSource {
        revision: source.record.revision,
        command_id: source.command_id.clone(),
        event_id: source.event_id.clone(),
        event_sequence: source.event_sequence,
        record_digest: hash(&source.record)?,
    })
}
pub(super) fn binding_hash(binding: &ExperimentMetadataBinding) -> Result<String> {
    let mut copy = binding.clone();
    copy.binding_digest.clear();
    hash(&("metadataExperimentBindingV1", copy))
}
pub(super) fn read_history(
    store: &Store,
    reserved: &ExperimentReservationHistory,
) -> Result<Option<ExperimentMetadataHistory>> {
    let id = reserved.record.identity.experiment_id;
    let commands = store
        .command_ids_with_prefix(&format!("experiment-metadata:{id}:"), 4)
        .map_err(storage)?;
    let events = store.replay(&domain(id), 0, 4).map_err(storage)?;
    let index = store.load_projection(&index_key(id)).map_err(storage)?;
    let head = store.load_projection(&key(id)).map_err(storage)?;
    #[cfg(all(test, target_os = "macos"))]
    let head = if super::tests::MISSING_HEAD.get() {
        None
    } else {
        head
    };
    let Some(head) = head else {
        if index.is_some() || !commands.is_empty() || !events.is_empty() {
            return Err(invalid());
        }
        for revision in 1..=MAX_REVISION {
            if store
                .read_native_experiment_metadata_original(id, revision)
                .map_err(storage)?
                .is_some()
            {
                return Err(invalid());
            }
        }
        return Ok(None);
    };
    let record: ExperimentMetadataRecord =
        serde_json::from_value(head.value).map_err(|_| invalid())?;
    let source = configuration::read_configuration_history(store, reserved)?.ok_or_else(invalid)?;
    let index = index.ok_or_else(invalid)?;
    if head.revision != record.revision
        || index.revision != 1
        || index.value != value(&record.binding)?
        || record.revision == 0
        || record.revision > MAX_REVISION
        || commands
            != (1..=record.revision)
                .map(|r| command(id, r))
                .collect::<Vec<_>>()
        || events.len() != record.revision as usize
    {
        return Err(invalid());
    }
    let mut previous = None;
    let mut history = None;
    let mut sequence = source.event_sequence;
    for revision in 1..=record.revision {
        let evidence = store
            .read_native_experiment_metadata_original(id, revision)
            .map_err(storage)?
            .ok_or_else(invalid)?;
        let item: ExperimentMetadataRecord =
            serde_json::from_value(evidence.projection).map_err(|_| invalid())?;
        validate(&item, &source, previous.as_ref())?;
        let expected = event(&item)?;
        if evidence.result.duplicate
            || evidence.result.revision != revision
            || item.revision != revision
            || evidence.events.len() != 1
            || evidence.events[0] != events[revision as usize - 1]
            || evidence.events[0].sequence <= sequence
            || evidence.events[0].project_id != expected.project_id
            || evidence.events[0].kind != expected.kind
            || evidence.events[0].payload != expected.payload
        {
            return Err(invalid());
        }
        sequence = evidence.events[0].sequence;
        previous = Some(item.clone());
        history = Some(ExperimentMetadataHistory {
            record: item,
            command_id: command(id, revision),
            event_id: evidence.events[0].id.clone(),
            event_sequence: sequence,
        });
    }
    for revision in record.revision + 1..=MAX_REVISION {
        if store
            .read_native_experiment_metadata_original(id, revision)
            .map_err(storage)?
            .is_some()
        {
            return Err(invalid());
        }
    }
    if previous.as_ref() != Some(&record) {
        return Err(invalid());
    }
    Ok(history)
}
pub(super) fn validate(
    record: &ExperimentMetadataRecord,
    source: &ExperimentConfigurationHistory,
    previous: Option<&ExperimentMetadataRecord>,
) -> Result<()> {
    use ExperimentMetadataPhase::*;
    let b = &record.binding;
    if b.identity != source.record.identity
        || b.configuration_source != receipt(source)?
        || source.record.phase != ExperimentConfigurationPhase::StagedEvidence
        || b.request.command_id.is_nil()
        || b.request.attempt_id.is_nil()
        || b.request.command_id == b.request.attempt_id
        || b.request.expected_configuration_revision != source.record.revision
        || b.request.expected_binding_digest != source.record.binding.binding_digest
        || b.binding_digest != binding_hash(b)?
        || b.configuration_sha256 != bytes_hash(recipe::configuration().as_bytes())
        || b.recipe_sha256 != recipe_hash()?
        || !valid_hash(&b.observer_source_sha256)
        || b.configuration_root
            != source
                .record
                .binding
                .paths
                .configuration_root
                .parent()
                .ok_or_else(invalid)?
                .join(codeswitch_workspace::METADATA_CONFIGURATION_CHILD)
        || !record.staging_may_have_started
        || record.execution_available
        || record.qualification_advanced
        || record.resources_released
        || record.revision == 0
        || record.revision > MAX_REVISION
        || record.launches.len() > 3
        || record.observations.len() > 3
        || serde_json::to_vec(record).map_err(persistence)?.len() > MAX_RECORD_BYTES
    {
        return Err(invalid());
    }
    match (record.revision, record.phase) {
        (1, StagingClaimed)
            if record.staging_attempted.is_none()
                && record.staged_configuration.is_none()
                && record.launches.is_empty()
                && record.observations.is_empty()
                && record.failure.is_none()
                && !record.stop_requested => {}
        (2, LaunchesClaimed)
            if record.staging_attempted == Some(true)
                && record.staged_configuration.is_some()
                && record.launches.len() == 3
                && record.observations.is_empty()
                && record.failure.is_none()
                && !record.stop_requested => {}
        (3, Observed)
            if record.staging_attempted == Some(true)
                && record.launches.len() == 3
                && record.observations.len() == 3
                && record.failure.is_none()
                && !record.stop_requested
                && record
                    .observations
                    .iter()
                    .all(|o| o.fixed_stage_observed && o.original_seals_observed) => {}
        (2 | 3, ReconciliationRequired)
            if record.staging_attempted.is_some()
                && record.failure.is_some()
                && record.stop_requested => {}
        _ => return Err(invalid()),
    }
    match previous {
        None if record.revision == 1 => {}
        Some(old)
            if record.revision == old.revision + 1
                && b == &old.binding
                && matches!(old.phase, StagingClaimed | LaunchesClaimed)
                && (old.revision == 1
                    || (record.launches == old.launches
                        && record.staged_configuration == old.staged_configuration)) => {}
        _ => return Err(invalid()),
    }
    if let Some(staged) = &record.staged_configuration {
        if staged.version != 1
            || staged.execution_available
            || staged.configuration_sha256 != b.configuration_sha256
            || staged.configuration_bytes != recipe::configuration().len() as u64
            || staged.parent_identity != source.record.binding.parent_identity
        {
            return Err(invalid());
        }
    }
    for (claim, stage) in record.launches.iter().zip(ExperimentMetadataStage::ALL) {
        validate_claim(claim, stage, b, source)?;
        if stage == ExperimentMetadataStage::Metadata {
            let staged = record.staged_configuration.as_ref().ok_or_else(invalid)?;
            let homes: Vec<_> = staged
                .nodes
                .iter()
                .filter(|n| n.relative_path == "home" && n.directory)
                .collect();
            if homes.len() != 1 || homes[0].identity != claim.working_directory_identity {
                return Err(invalid());
            }
        } else if claim.canary.as_ref().is_none_or(|c| {
            c.fixture.device != claim.working_directory_identity.device
                || c.fixture.repository_inode != claim.working_directory_identity.inode
        }) {
            return Err(invalid());
        }
    }
    for (observation, claim) in record.observations.iter().zip(&record.launches) {
        validate_observation(observation, claim)?;
    }
    if record.observations.len() > record.launches.len() {
        return Err(invalid());
    }
    Ok(())
}
fn validate_claim(
    claim: &ExperimentMetadataLaunchClaim,
    stage: ExperimentMetadataStage,
    binding: &ExperimentMetadataBinding,
    source: &ExperimentConfigurationHistory,
) -> Result<()> {
    let launch: RunnerLaunch = serde_json::from_str(&claim.launch_bytes).map_err(|_| invalid())?;
    let b = &launch.binding;
    if claim.stage != stage
        || claim.launch_sha256 != bytes_hash(claim.launch_bytes.as_bytes())
        || claim.launch_bytes.len() > 64 * 1024
        || claim.measurement_observed_at_ms == 0
        || claim.runtime.path != source.record.binding.paths.runtime
        || claim.helper.path != source.record.binding.paths.helper
        || claim.wrapper.path != Path::new(recipe::OUTER_GUARD_WRAPPER)
        || b.core_instance != binding.identity.core_instance
        || b.core_generation != binding.identity.core_generation
        || !b.run_id.is_nil()
        || !b.action_id.is_nil()
        || !b.dispatch_id.is_nil()
        || b.runner_instance.is_nil()
        || b.authority_digest != binding.binding_digest
        || b.scope
            != (codeswitch_runner::RunnerScope::QualificationExperiment {
                experiment_id: binding.identity.experiment_id,
                attempt_id: binding.request.attempt_id,
                stage: stage.runner(),
            })
        || launch.protocol_version != codeswitch_runner::QUALIFICATION_EXPERIMENT_PROTOCOL_VERSION
        || launch.policy.max_runtime_ms != recipe::MAX_RUNTIME_MS
        || launch.policy.max_output_bytes != codeswitch_runner::MAX_CAPTURE_BYTES
        || launch.policy.io_mode != codeswitch_runner::RunnerIoMode::Duplex
        || launch.policy.heartbeat_timeout_ms != 1_000
        || launch.policy.stop_grace_ms != 100
    {
        return Err(invalid());
    }
    let expected = super::launch_recipe::command(stage, binding, source, claim.canary.as_ref())?;
    if value(&launch.command)? != value(&expected)? {
        return Err(invalid());
    }
    Ok(())
}
fn validate_observation(
    o: &ExperimentMetadataObservation,
    claim: &ExperimentMetadataLaunchClaim,
) -> Result<()> {
    let launch: RunnerLaunch = serde_json::from_str(&claim.launch_bytes).map_err(|_| invalid())?;
    if o.stage != claim.stage
        || o.runner_binding != launch.binding
        || !o.spawn_attempted
        || !valid_hash(&o.stdout_sha256)
        || !valid_hash(&o.stderr_sha256)
        || o.descendant_quiescence_verified
        || o.workspace_reconciled
        || o.input_frames_written > 5
        || o.accepted_control_transcript.as_ref().is_some_and(|s| {
            s.len() > 4 * codeswitch_runner::startup_canary::MAX_STARTUP_CANARY_REPLY_BYTES
        })
        || (!o.fixed_stage_observed
            && (o.accepted_control_transcript.is_some()
                || o.configuration_subset_digest.is_some()
                || o.original_seals_observed))
    {
        return Err(invalid());
    }
    if !o.fixed_stage_observed {
        return Ok(());
    }
    if o.stdout_bytes.saturating_add(o.stderr_bytes) > recipe::MAX_STREAM_BYTES as u64 {
        return Err(invalid());
    }
    let stream = o.stream.as_ref().ok_or_else(invalid)?;
    if !o.terminal_received
        || o.process_id.is_none()
        || !o.complete_received_stream
        || !stream.complete
        || stream.last_sequence != o.last_sequence
        || stream.stdout_bytes != o.stdout_bytes
        || stream.stderr_bytes != o.stderr_bytes
        || stream.input_bytes != o.input_bytes
        || stream.input_closed != o.input_closed
        || o.terminal_reason != Some(StopReason::ProcessExited)
        || o.exit_code != Some(0)
        || o.signal.is_some()
        || o.directory_identity.as_ref().is_none_or(|d| {
            d.device != claim.working_directory_identity.device
                || d.inode != claim.working_directory_identity.inode
        })
    {
        return Err(invalid());
    }
    match o.stage {
        ExperimentMetadataStage::Positive | ExperimentMetadataStage::Restricted => {
            let request = claim.canary.as_ref().ok_or_else(invalid)?;
            let directory = o.directory_identity.as_ref().ok_or_else(invalid)?;
            let transcript = o.accepted_control_transcript.as_ref().ok_or_else(invalid)?;
            if directory.device != request.fixture.device
                || directory.inode != request.fixture.repository_inode
                || o.stderr_bytes != 0
                || o.stderr_sha256 != bytes_hash(&[])
                || o.stdout_bytes != transcript.len() as u64
                || o.stdout_sha256 != bytes_hash(transcript.as_bytes())
                || o.input_bytes != 0
                || o.input_frames_written != 0
                || o.input_closed
                || o.configuration_subset_digest.is_some()
                || o.observed_loopback_challenges
                    != if o.stage == ExperimentMetadataStage::Positive {
                        2
                    } else {
                        0
                    }
            {
                return Err(invalid());
            }
            let stage = if o.stage == ExperimentMetadataStage::Positive {
                StartupControlStage::Positive
            } else {
                StartupControlStage::Restricted
            };
            let mut collector =
                StartupControlCollector::new(request.clone(), stage).map_err(|_| invalid())?;
            collector
                .push_stdout(transcript.as_bytes())
                .map_err(|_| invalid())?;
            collector
                .finish(Some(0), None, true)
                .map_err(|_| invalid())?;
        }
        ExperimentMetadataStage::Metadata => {
            if o.input_frames_written != 5
                || !o.input_closed
                || o.input_bytes == 0
                || o.configuration_subset_digest
                    .as_ref()
                    .is_none_or(|s| !valid_hash(s))
                || o.accepted_control_transcript.is_some()
                || o.observed_loopback_challenges != 0
            {
                return Err(invalid());
            }
        }
    }
    Ok(())
}

pub(super) fn persist(
    store: &Store,
    gate: &DispatchGuard<'_>,
    record: &ExperimentMetadataRecord,
    guards: &[ProjectionGuard],
) -> Result<()> {
    let id = record.binding.identity.experiment_id;
    let updates = if record.revision == 1 {
        vec![ProjectionUpdate {
            key: index_key(id),
            expected_revision: 0,
            value: value(&record.binding)?,
        }]
    } else {
        vec![]
    };
    let mut guards = guards.to_vec();
    if record.revision > 1 {
        guards.push(ProjectionGuard {
            key: index_key(id),
            expected_revision: 1,
        });
    }
    store
        .commit_with_inventory_with_dispatch(
            gate,
            &key(id),
            record.revision - 1,
            &command(id, record.revision),
            &value(record)?,
            &[event(record)?],
            &updates,
            &guards,
            &record_inventory(record),
        )
        .map_err(storage)?;
    Ok(())
}
// Exact identity/configuration journal links only. The full binding index
// retains the same references, without physical storage or release authority.
fn record_inventory(record: &ExperimentMetadataRecord) -> CommitInventory {
    let identity = &record.binding.identity;
    let id = identity.experiment_id;
    let mut inventory = super::super::super::identity_inventory(identity);
    for attribution in [&mut inventory.primary, &mut inventory.command]
        .into_iter()
        .chain(inventory.events.iter_mut())
    {
        attribution.resources.push(InventoryResource {
            kind: InventoryResourceKind::ManagedResource,
            identity: configuration::configuration_key(id),
            bytes: None,
        });
        attribution
            .resources
            .sort_by(|a, b| a.identity.cmp(&b.identity));
    }
    if record.revision == 1 {
        inventory
            .companions
            .insert(index_key(id), inventory.primary.clone());
    }
    inventory
}
pub(super) fn key(id: Uuid) -> String {
    format!("qualification.experiment.metadata.v1.{id}")
}
fn index_key(id: Uuid) -> String {
    format!("qualification.experiment.metadata-index.v1.{id}")
}
fn command(id: Uuid, revision: u64) -> String {
    format!("experiment-metadata:{id}:{revision}")
}
fn domain(id: Uuid) -> String {
    format!("application:qualification-experiment-metadata:{id}")
}
fn event(record: &ExperimentMetadataRecord) -> Result<NewEvent> {
    Ok(NewEvent::new(
        domain(record.binding.identity.experiment_id),
        "experimentMetadataObserved",
        value(record)?,
    ))
}
