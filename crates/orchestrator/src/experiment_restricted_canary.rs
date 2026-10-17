//! Original-owner fixed AppServer canary sequence only. No model turns,
//! qualification, reconciliation, cleanup or owner construction from history.
use super::*;
use crate::qualification_app_server_transcript::{
    AppServerTerminalClaims, AppServerTranscriptCollector,
};
use crate::qualification_canary_collector::{
    CanaryPairExpectations, CanaryRunStage, CanaryTerminalClaims,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use codeswitch_providers::qualification::measure_launch_files_with_checkpoint;
use codeswitch_runner::{
    ClientPoll, OutputStream, RunnerBinding, RunnerClient, RunnerLaunch, StopReason,
    StreamObservation, TerminalObservation,
};
use codeswitch_storage::ProjectionUpdate;
use codeswitch_workspace::ExperimentConfigurationRuntimeObservation;
#[path = "experiment_restricted_stream.rs"]
mod stream;
use stream::{Effect, FixedStream};
pub use stream::{
    ExperimentRestrictedEofReceipt, ExperimentRestrictedInputChunk,
    ExperimentRestrictedInputReceipt,
};

const MAX_REVISION: u64 = 2;
const MAX_RECORD_BYTES: usize = 1024 * 1024;
const BUDGET: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(20);
const DRAIN: Duration = Duration::from_secs(2);
const MIRROR_CAP: usize = 65536;
const AGGREGATE_CAP: u64 = 262144;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentRestrictedCanaryRequest {
    pub command_id: Uuid,
    pub expected_intent_revision: u64,
    pub expected_intent_digest: String,
    pub expected_positive_revision: u64,
    pub expected_positive_digest: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentRestrictedCanaryBinding {
    pub identity: ExperimentEffectIdentity,
    pub request: ExperimentRestrictedCanaryRequest,
    pub intent_source: ExperimentExecutionReceiptSource,
    pub positive_source: ExperimentExecutionReceiptSource,
    pub input_chunks: Vec<ExperimentRestrictedInputChunk>,
    pub frame_lengths: Vec<usize>,
    pub frame_sha256: Vec<String>,
    pub ordered_eof_claimed: bool,
    pub stream_source_sha256: String,
    pub restricted_launch_sha256: String,
    pub authority_digest: String,
    pub measurement_observed_at_ms: u64,
    pub observer_source_sha256: String,
    pub binding_digest: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExperimentRestrictedCanaryPhase {
    SequenceClaimed,
    Observed,
    StoppedBeforeLaunch,
    ReconciliationRequired,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExperimentRestrictedCanaryFailure {
    Stopped,
    AuthorityLost,
    Deadline,
    PhysicalChanged,
    LaunchFailed,
    TransportFailed,
    UnexpectedInput,
    OutputRejected,
    OutputLimit,
    InvalidTerminal,
    Interrupted,
}
/// Native channel observations, never process quiescence or sandbox proof.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentRestrictedCanaryObservation {
    pub runner_binding: RunnerBinding,
    pub directory_identity: Option<codeswitch_runner::RunnerDirectoryIdentity>,
    pub process_id: Option<u32>,
    pub last_stream_sequence: u64,
    pub stdout_received_bytes: u64,
    pub stderr_received_bytes: u64,
    pub stdout_received_sha256: String,
    pub stderr_received_sha256: String,
    pub complete_received_stream: bool,
    pub terminal_received: bool,
    pub helper_eof_and_exit_validated: bool,
    pub terminal_reason: Option<StopReason>,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub stream: Option<StreamObservation>,
    pub terminal_mirror_matches: bool,
    pub terminal_discarded_bytes: Option<u64>,
    pub terminal_capture_complete: Option<bool>,
    /// Exact accepted outer transcript. Rejected raw output remains private.
    pub accepted_stdout_transcript: Option<String>,
    pub initialize_response_bytes: Option<usize>,
    /// Irreversible private call latches. Stop may suppress a call after its
    /// latch; only input_receipts prove bytes reached the actual child pipe.
    pub input_attempted_chunks: usize,
    pub input_written_events: usize,
    pub input_written_bytes: u64,
    pub input_closed_events: usize,
    pub input_receipts: Vec<ExperimentRestrictedInputReceipt>,
    pub eof_attempted: bool,
    pub eof_receipt: Option<ExperimentRestrictedEofReceipt>,
    pub restricted_matrix_reported: bool,
    pub reported_canary_stdout_bytes: Option<usize>,
    pub reported_canary_stdout_sha256: Option<String>,
    pub reported_command_exit_code: Option<i32>,
    /// command/exec reports nested output/exit. There is no independent nested
    /// pipe, EOF, signal or truncation observation in this protocol.
    pub nested_completion_reported_only: bool,
    pub parser_supplied_stream_truncated: bool,
    pub runtime_configuration: Option<ExperimentConfigurationRuntimeObservation>,
    pub postrun_seals_observed: bool,
    pub collector_provenance_unverified: bool,
    pub descendant_quiescence_verified: bool,
    pub workspace_reconciled: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentRestrictedCanaryRecord {
    pub revision: u64,
    pub phase: ExperimentRestrictedCanaryPhase,
    pub binding: ExperimentRestrictedCanaryBinding,
    /// True from the durable claim onward, including an unknown crash window.
    pub native_effects_may_have_started: bool,
    pub spawn_attempted: Option<bool>,
    pub stop_requested: bool,
    pub failure: Option<ExperimentRestrictedCanaryFailure>,
    pub observation: Option<ExperimentRestrictedCanaryObservation>,
    pub execution_available: bool,
    pub qualification_advanced: bool,
    pub resources_released: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentRestrictedCanaryHistory {
    pub record: ExperimentRestrictedCanaryRecord,
    pub command_id: String,
    pub event_id: String,
    pub event_sequence: u64,
}
impl ExperimentWorkspaceService<'_> {
    pub fn restricted_canary_snapshot(
        &self,
        session: &CoreSession,
        experiment_id: Uuid,
    ) -> Result<Option<ExperimentRestrictedCanaryHistory>> {
        let _gate = self.store.dispatch_guard().map_err(storage)?;
        current(self.store, session)?;
        let reserved = read_reservation(self.store)?.ok_or_else(invalid)?;
        if reserved.record.identity.experiment_id != experiment_id {
            return Err(invalid());
        }
        read_history(self.store, &reserved)
    }
}

include!("experiment_restricted_owner.rs");

fn authenticate_source(
    store: &Store,
    reserved: &ExperimentReservationHistory,
    record: &ExperimentRestrictedCanaryRecord,
    sources: Option<(
        &ExperimentExecutionIntentHistory,
        &ExperimentPositiveControlHistory,
    )>,
) -> Result<(
    ExperimentExecutionIntentHistory,
    ExperimentPositiveControlHistory,
)> {
    let source = match sources {
        Some((source, _)) => source.clone(),
        None => execution_intent::read_history(store, reserved)?.ok_or_else(invalid)?,
    };
    if source.record.revision != 1
        || source.record.phase != ExperimentExecutionIntentPhase::Intent
        || source.record.stop_requested
        || receipt(&source)? != record.binding.intent_source
        || source.record.binding.context.identity != record.binding.identity
        || source.record.binding.restricted_launch_sha256 != record.binding.restricted_launch_sha256
        || source.record.binding.authority_digest != record.binding.authority_digest
        || record.binding.request.expected_intent_digest != hash(&source.record)?
    {
        return Err(invalid());
    }
    let positive = match sources {
        Some((_, positive)) => positive.clone(),
        None => positive_control::read_history(store, reserved)?.ok_or_else(invalid)?,
    };
    if positive.record.phase != ExperimentPositiveControlPhase::Observed
        || positive.record.revision != 2
        || positive_receipt(&positive)? != record.binding.positive_source
        || record.binding.request.expected_positive_digest != hash(&positive.record)?
        || record.binding.request.expected_positive_revision != 2
    {
        return Err(invalid());
    }
    if let Some(observed) = record
        .observation
        .as_ref()
        .and_then(|o| o.runtime_configuration.as_ref())
    {
        let c = &source.record.binding.context.configuration_source;
        let saved = store
            .read_native_experiment_configuration_original(
                record.binding.identity.experiment_id,
                c.revision,
            )
            .map_err(storage)?
            .ok_or_else(invalid)?;
        let configuration: ExperimentConfigurationRecord =
            serde_json::from_value(saved.projection).map_err(|_| invalid())?;
        let baseline = configuration.observation.ok_or_else(invalid)?;
        if observed.baseline_observation_digest != baseline.observation_digest
            || observed.parent_identity != baseline.parent_identity
            || observed.fixed_nodes != baseline.nodes
            || observed.configuration_sha256 != baseline.configuration_sha256
            || observed.configuration_bytes != baseline.configuration_bytes
        {
            return Err(invalid());
        }
    }
    Ok((source, positive))
}
pub(super) fn read_history(
    store: &Store,
    reserved: &ExperimentReservationHistory,
) -> Result<Option<ExperimentRestrictedCanaryHistory>> {
    read_history_in(store, reserved, None)
}
fn read_history_in(
    store: &Store,
    reserved: &ExperimentReservationHistory,
    sources: Option<(
        &ExperimentExecutionIntentHistory,
        &ExperimentPositiveControlHistory,
    )>,
) -> Result<Option<ExperimentRestrictedCanaryHistory>> {
    let id = reserved.record.identity.experiment_id;
    let commands = store
        .command_ids_with_prefix(&format!("experiment-restricted-canary:{id}:"), 3)
        .map_err(storage)?;
    let events = store.replay(&domain(id), 0, 3).map_err(storage)?;
    let index = store.load_projection(&index_key(id)).map_err(storage)?;
    let projection = store.load_projection(&key(id)).map_err(storage)?;
    #[cfg(test)]
    let projection = tests::projection_read(store, id, projection)?;
    let Some(projection) = projection else {
        if index.is_some() || !commands.is_empty() || !events.is_empty() {
            return Err(invalid());
        }
        for revision in 1..=MAX_REVISION {
            if store
                .read_native_experiment_restricted_canary_original(id, revision)
                .map_err(storage)?
                .is_some()
            {
                return Err(invalid());
            }
        }
        return Ok(None);
    };
    let record: ExperimentRestrictedCanaryRecord =
        serde_json::from_value(projection.value).map_err(|_| invalid())?;
    if record.revision == 0 || record.revision > MAX_REVISION {
        return Err(invalid());
    }
    let (source, positive) = authenticate_source(store, reserved, &record, sources)?;
    validate_record(&record, &source, &positive)?;
    let index = index.ok_or_else(invalid)?;
    if projection.revision != record.revision
        || index.revision != 1
        || index.value != value(&record.binding)?
        || commands
            != (1..=record.revision)
                .map(|r| command(id, r))
                .collect::<Vec<_>>()
        || events.len() != record.revision as usize
    {
        return Err(invalid());
    }
    let mut previous: Option<ExperimentRestrictedCanaryRecord> = None;
    let mut history = None;
    let mut sequence = record.binding.positive_source.event_sequence;
    for revision in 1..=record.revision {
        let evidence = store
            .read_native_experiment_restricted_canary_original(id, revision)
            .map_err(storage)?
            .ok_or_else(invalid)?;
        let item: ExperimentRestrictedCanaryRecord =
            serde_json::from_value(evidence.projection).map_err(|_| invalid())?;
        validate_record(&item, &source, &positive)?;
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
            || previous
                .as_ref()
                .is_some_and(|old| old.binding != item.binding)
        {
            return Err(invalid());
        }
        sequence = evidence.events[0].sequence;
        previous = Some(item.clone());
        history = Some(ExperimentRestrictedCanaryHistory {
            record: item,
            command_id: command(id, revision),
            event_id: evidence.events[0].id.clone(),
            event_sequence: sequence,
        });
    }
    for revision in record.revision + 1..=MAX_REVISION {
        if store
            .read_native_experiment_restricted_canary_original(id, revision)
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
// Full journal and first index binding retain these exact logical source
// identities. No physical reachability or execution/cleanup permission follows.
fn record_inventory(record: &ExperimentRestrictedCanaryRecord) -> CommitInventory {
    let identity = &record.binding.identity;
    let id = identity.experiment_id;
    let mut inventory = super::super::identity_inventory(identity);
    for attribution in [&mut inventory.primary, &mut inventory.command]
        .into_iter()
        .chain(inventory.events.iter_mut())
    {
        attribution
            .resources
            .extend(
                [execution_intent::key(id), positive_control::key(id)].map(|identity| {
                    InventoryResource {
                        kind: InventoryResourceKind::ManagedResource,
                        identity,
                        bytes: None,
                    }
                }),
            );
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
fn receipt(source: &ExperimentExecutionIntentHistory) -> Result<ExperimentExecutionReceiptSource> {
    Ok(ExperimentExecutionReceiptSource {
        revision: source.record.revision,
        command_id: source.command_id.clone(),
        event_id: source.event_id.clone(),
        event_sequence: source.event_sequence,
        record_digest: hash(&source.record)?,
    })
}
fn positive_receipt(
    source: &ExperimentPositiveControlHistory,
) -> Result<ExperimentExecutionReceiptSource> {
    Ok(ExperimentExecutionReceiptSource {
        revision: source.record.revision,
        command_id: source.command_id.clone(),
        event_id: source.event_id.clone(),
        event_sequence: source.event_sequence,
        record_digest: hash(&source.record)?,
    })
}
fn pair(b: &ExperimentExecutionBinding) -> Result<CanaryPairExpectations> {
    CanaryPairExpectations::new(b.positive_request.clone(), b.restricted_request.clone())
        .map_err(|_| invalid())
}
fn complete_claims() -> CanaryTerminalClaims {
    CanaryTerminalClaims {
        exit_code: Some(0),
        signal: None,
        stdout_eof: true,
        stderr_eof: true,
        timed_out: false,
        stopped: false,
        output_truncated: false,
    }
}
fn collected_positive(
    p: &ExperimentPositiveControlHistory,
    pair: &CanaryPairExpectations,
) -> Result<crate::qualification_canary_collector::CollectedCanaryReply> {
    let line = p
        .record
        .observation
        .as_ref()
        .and_then(|o| o.accepted_stdout_line.as_ref())
        .ok_or_else(invalid)?;
    let mut c = pair.collector(CanaryRunStage::PositiveControl);
    c.push_stdout(line.as_bytes()).map_err(|_| invalid())?;
    let collected = c.finish(complete_claims()).map_err(|_| invalid())?;
    pair.validate_positive_control(&collected)
        .map_err(|_| invalid())?;
    Ok(collected)
}
fn validate_record(
    r: &ExperimentRestrictedCanaryRecord,
    source: &ExperimentExecutionIntentHistory,
    positive: &ExperimentPositiveControlHistory,
) -> Result<()> {
    use ExperimentRestrictedCanaryPhase::*;
    let b = &r.binding;
    let s = &source.record.binding;
    if r.revision == 0
        || r.revision > MAX_REVISION
        || !r.native_effects_may_have_started
        || r.execution_available
        || r.qualification_advanced
        || r.resources_released
        || b.identity != s.context.identity
        || b.request.command_id.is_nil()
        || b.request.expected_intent_revision != 1
        || b.request.expected_positive_revision != 2
        || b.measurement_observed_at_ms == 0
        || !hash_valid(&b.observer_source_sha256)
        || !hash_valid(&b.stream_source_sha256)
        || !b.ordered_eof_claimed
        || b.input_chunks != stream::chunks(&s.frames)?
        || b.frame_lengths != s.frames.iter().map(|f| f.bytes.len()).collect::<Vec<_>>()
        || b.frame_sha256
            != s.frames
                .iter()
                .map(|f| f.sha256.clone())
                .collect::<Vec<_>>()
        || b.binding_digest != binding_hash(b)?
        || b.positive_source != positive_receipt(positive)?
        || [
            s.context.request.command_id,
            positive.record.binding.request.command_id,
        ]
        .contains(&b.request.command_id)
        || match r.phase {
            SequenceClaimed => {
                r.revision != 1
                    || r.spawn_attempted.is_some()
                    || r.stop_requested
                    || r.failure.is_some()
                    || r.observation.is_some()
            }
            Observed => {
                r.revision != 2
                    || r.spawn_attempted != Some(true)
                    || r.stop_requested
                    || r.failure.is_some()
                    || r.observation
                        .as_ref()
                        .is_none_or(|o| !o.restricted_matrix_reported || !o.postrun_seals_observed)
            }
            StoppedBeforeLaunch => {
                r.revision != 2
                    || r.spawn_attempted != Some(false)
                    || !r.stop_requested
                    || r.failure.is_none()
                    || r.observation.is_some()
            }
            ReconciliationRequired => {
                r.revision != 2
                    || r.spawn_attempted != Some(true)
                    || !r.stop_requested
                    || r.failure.is_none()
                    || r.observation.is_none()
            }
        }
    {
        return Err(invalid());
    }
    if let Some(o) = &r.observation {
        validate_observation(o, s, positive, &b.input_chunks)?;
    }
    if serde_json::to_vec(r).map_err(persistence)?.len() > MAX_RECORD_BYTES {
        return Err(invalid());
    }
    Ok(())
}
fn validate_observation(
    o: &ExperimentRestrictedCanaryObservation,
    b: &ExperimentExecutionBinding,
    positive: &ExperimentPositiveControlHistory,
    chunks: &[ExperimentRestrictedInputChunk],
) -> Result<()> {
    if o.runner_binding != b.restricted_launch.binding
        || !hash_valid(&o.stdout_received_sha256)
        || !hash_valid(&o.stderr_received_sha256)
        || !o.collector_provenance_unverified
        || !o.nested_completion_reported_only
        || o.descendant_quiescence_verified
        || o.workspace_reconciled
        || o.helper_eof_and_exit_validated != o.terminal_received
        || o.input_attempted_chunks > chunks.len()
        || o.input_receipts.len() > o.input_attempted_chunks
        || o.eof_receipt.is_some() && !o.eof_attempted
    {
        return Err(invalid());
    }
    let mut control = 0;
    let mut event = 0;
    for (i, r) in o.input_receipts.iter().enumerate() {
        if r.chunk != i
            || r.control_sequence <= control
            || r.event_sequence <= event
            || r.event_sequence > o.last_stream_sequence
            || r.byte_count != chunks[i].length as u64
        {
            return Err(invalid());
        }
        control = r.control_sequence;
        event = r.event_sequence;
    }
    if let Some(eof) = &o.eof_receipt {
        if eof.control_sequence <= control
            || eof.event_sequence <= event
            || eof.event_sequence > o.last_stream_sequence
            || o.input_receipts.len() != chunks.len()
        {
            return Err(invalid());
        }
    }
    if o.restricted_matrix_reported {
        let raw = o.accepted_stdout_transcript.as_ref().ok_or_else(invalid)?;
        let boundary = o.initialize_response_bytes.ok_or_else(invalid)?;
        let stream = o.stream.as_ref().ok_or_else(invalid)?;
        let expected_input: u64 = chunks.iter().map(|c| c.length as u64).sum();
        let discarded = (raw.len() as u64).saturating_sub(MIRROR_CAP as u64);
        if raw.len() > crate::qualification_app_server_transcript::MAX_APP_SERVER_TRANSCRIPT_BYTES
            || boundary == 0
            || boundary >= raw.len()
            || !raw.is_char_boundary(boundary)
            || !o.complete_received_stream
            || !o.terminal_received
            || !o.terminal_mirror_matches
            || o.terminal_reason != Some(StopReason::ProcessExited)
            || o.exit_code != Some(0)
            || o.signal.is_some()
            || o.process_id.is_none()
            || o.parser_supplied_stream_truncated
            || o.directory_identity.as_ref().is_none_or(|d| {
                d.device != b.restricted_request.device
                    || d.inode != b.restricted_request.repository_inode
            })
            || o.terminal_discarded_bytes != Some(discarded)
            || o.terminal_capture_complete != Some(discarded == 0)
            || !stream.complete
            || stream.last_sequence != o.last_stream_sequence
            || stream.stdout_bytes != raw.len() as u64
            || stream.stderr_bytes != 0
            || stream.input_bytes != expected_input
            || !stream.input_closed
            || o.stdout_received_bytes != raw.len() as u64
            || o.stderr_received_bytes != 0
            || o.stdout_received_sha256 != bytes_hash(raw.as_bytes())
            || o.stderr_received_sha256 != bytes_hash(&[])
            || o.input_attempted_chunks != chunks.len()
            || o.input_receipts.len() != chunks.len()
            || o.input_written_events != chunks.len()
            || o.input_written_bytes != expected_input
            || o.input_closed_events != 1
            || o.eof_receipt.is_none()
        {
            return Err(invalid());
        }
        let pair = pair(b)?;
        let mut parser = AppServerTranscriptCollector::new(
            b.configuration
                .paths
                .configuration_root
                .join("provider-home")
                .to_str()
                .ok_or_else(invalid)?,
            &pair,
        )
        .map_err(|_| invalid())?;
        parser
            .push_stdout(&raw.as_bytes()[..boundary])
            .map_err(|_| invalid())?;
        parser.expect_command_response().map_err(|_| invalid())?;
        parser
            .push_stdout(&raw.as_bytes()[boundary..])
            .map_err(|_| invalid())?;
        let collected = parser
            .finish(AppServerTerminalClaims {
                process: complete_claims(),
                input_closed: true,
            })
            .map_err(|_| invalid())?;
        pair.evaluate(
            &collected_positive(positive, &pair)?,
            collected.restricted_reply(),
        )
        .map_err(|_| invalid())?;
        if o.reported_canary_stdout_bytes
            != Some(collected.restricted_reply().transcript_bytes().len())
            || o.reported_canary_stdout_sha256
                != Some(bytes_hash(collected.restricted_reply().transcript_bytes()))
            || o.reported_command_exit_code != Some(0)
        {
            return Err(invalid());
        }
    } else if o.accepted_stdout_transcript.is_some()
        || o.reported_canary_stdout_bytes.is_some()
        || o.reported_canary_stdout_sha256.is_some()
        || o.reported_command_exit_code.is_some()
        || o.runtime_configuration.is_some()
        || o.postrun_seals_observed
    {
        return Err(invalid());
    }
    if o.postrun_seals_observed != o.runtime_configuration.is_some() {
        return Err(invalid());
    }
    if let Some(c) = &o.runtime_configuration {
        let mut preimage = c.clone();
        preimage.observation_digest.clear();
        if c.version != 1
            || !c.metadata_coverage_complete
            || c.generated_contents_observed
            || c.execution_available
            || c.quiescence_verified
            || c.generated_nodes.len() > 256
            || c.generated_path_bytes > 65536
            || c.generated_declared_file_bytes > 64 * 1024 * 1024
            || c.generated_directory_count + c.generated_file_count != c.generated_nodes.len()
            || c.fixed_nodes.len() != 5
            || c.parent_identity != b.configuration.parent_identity
            || c.configuration_sha256 != b.configuration.configuration_sha256
            || c.configuration_bytes != b.configuration.configuration_bytes
            || !hash_valid(&c.baseline_observation_digest)
            || c.observation_digest
                != hash(&("experimentConfigurationRuntimeObservationV1", preimage))?
        {
            return Err(invalid());
        }
    }
    Ok(())
}
fn binding_hash(binding: &ExperimentRestrictedCanaryBinding) -> Result<String> {
    let mut copy = binding.clone();
    copy.binding_digest.clear();
    hash(&("experimentRestrictedCanaryBindingV1", copy))
}
fn hash(value: &impl Serialize) -> Result<String> {
    Ok(bytes_hash(&serde_json::to_vec(value).map_err(persistence)?))
}
fn bytes_hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn key(id: Uuid) -> String {
    format!("qualification.experiment.restricted-canary.v1.{id}")
}
fn index_key(id: Uuid) -> String {
    format!("qualification.experiment.restricted-canary-index.v1.{id}")
}
fn command(id: Uuid, revision: u64) -> String {
    format!("experiment-restricted-canary:{id}:{revision}")
}
fn domain(id: Uuid) -> String {
    format!("application:qualification-experiment-restricted-canary:{id}")
}
fn event(record: &ExperimentRestrictedCanaryRecord) -> Result<NewEvent> {
    Ok(NewEvent::new(
        domain(record.binding.identity.experiment_id),
        "experimentRestrictedCanaryObserved",
        value(record)?,
    ))
}
fn invalid() -> Error {
    Error::Permission("Original experiment restricted canary is unavailable".into())
}
#[cfg(not(test))]
fn control_budget() -> Duration {
    BUDGET
}
#[cfg(test)]
fn control_budget() -> Duration {
    tests::budget_override().unwrap_or(BUDGET)
}
#[cfg(not(test))]
fn fault(_: u8) -> Result<()> {
    Ok(())
}
#[cfg(test)]
thread_local! { static FAULT: std::cell::Cell<u8> = const { std::cell::Cell::new(0) }; }
#[cfg(test)]
fn fault(at: u8) -> Result<()> {
    if FAULT.get() == at {
        FAULT.set(0);
        Err(Error::Persistence(
            "Injected restricted-canary receipt failure".into(),
        ))
    } else {
        Ok(())
    }
}
#[cfg(test)]
#[path = "experiment_restricted_canary_tests.rs"]
mod tests;
