//! Separate signed-out startup experiment on the original physical owner.
//! It never returns an inference qualification or reconstructs a process from
//! history. Success describes this finite experiment, not a reusable runtime.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use codeswitch_providers::{
    connection::inspection::MeasuredExecutable,
    ordinary_startup::{protocol::MetadataExchange, recipe},
    qualification::{measure_launch_files_with_checkpoint, verify_file_identity},
};
use codeswitch_runner::{
    startup_canary::{
        collector::{StartupControlCollector, StartupControlStage},
        StartupCanaryRequest,
    },
    ClientPoll, OutputStream, RunnerBinding, RunnerClient, RunnerLaunch, StopReason,
    TerminalObservation,
};
use codeswitch_workspace::{HeldMetadataConfiguration, HeldQualificationCanaryAnchor};
use std::os::fd::AsFd;
#[path = "experiment_metadata_journal.rs"]
mod journal;
#[path = "experiment_metadata_recipe.rs"]
mod launch_recipe;
#[path = "experiment_metadata_listener.rs"]
mod listener;
pub use journal::{
    ExperimentMetadataBinding, ExperimentMetadataFailure, ExperimentMetadataHistory,
    ExperimentMetadataLaunchClaim, ExperimentMetadataObservation, ExperimentMetadataPhase,
    ExperimentMetadataRecord, ExperimentMetadataRequest, ExperimentMetadataStage,
};
const POLL: Duration = Duration::from_millis(20);
const DRAIN: Duration = Duration::from_secs(2);

pub(super) struct MetadataState {
    // Clients drop before fixture, directory and listener resources. This state
    // itself is dropped before the parent mount, reservation and application lock.
    stages: Vec<LiveStage>,
    launches: Vec<Option<RunnerLaunch>>,
    stager: Option<HeldMetadataConfiguration>,
    anchor: Option<HeldQualificationCanaryAnchor>,
    listener: Option<listener::LoopbackOwner>,
    source: ExperimentConfigurationHistory,
    request: ExperimentMetadataRequest,
    pending: Option<ExperimentMetadataRecord>,
    committed: Option<ExperimentMetadataHistory>,
    budget: Budget,
    staging_attempted: bool,
    current_stage: usize,
    failure: Option<ExperimentMetadataFailure>,
    drain_deadline: Option<Instant>,
    finished: bool,
}
struct LiveStage {
    stage: ExperimentMetadataStage,
    binding: RunnerBinding,
    attempted: bool,
    client: Option<RunnerClient>,
    cancel_attempted: bool,
    terminal: Option<TerminalObservation>,
    process_id: Option<u32>,
    sequence: u64,
    stdout_hash: Sha256,
    stderr_hash: Sha256,
    stdout_bytes: u64,
    stderr_bytes: u64,
    control_stdout: Vec<u8>,
    exchange: Option<MetadataExchange>,
    input_claim_in_progress: bool,
    input: Option<InputClaim>,
    input_bytes: u64,
    input_frames: usize,
    close_attempted: bool,
    close_sequence: Option<u64>,
    input_closed: bool,
    observed: Option<ExperimentMetadataObservation>,
}
struct InputClaim {
    control_sequence: u64,
    sequence: u8,
    bytes: usize,
}
impl LiveStage {
    fn new(launch: &RunnerLaunch, stage: ExperimentMetadataStage, root: &Path) -> Result<Self> {
        Ok(Self {
            stage,
            binding: launch.binding.clone(),
            attempted: false,
            client: None,
            cancel_attempted: false,
            terminal: None,
            process_id: None,
            sequence: 0,
            stdout_hash: Sha256::new(),
            stderr_hash: Sha256::new(),
            stdout_bytes: 0,
            stderr_bytes: 0,
            control_stdout: vec![],
            exchange: if stage == ExperimentMetadataStage::Metadata {
                Some(
                    MetadataExchange::new(&root.join("provider-home"), &root.join("home"))
                        .map_err(|_| invalid())?,
                )
            } else {
                None
            },
            input_claim_in_progress: false,
            input: None,
            input_bytes: 0,
            input_frames: 0,
            close_attempted: false,
            close_sequence: None,
            input_closed: false,
            observed: None,
        })
    }
    fn next_sequence(&mut self, sequence: u64) -> Result<()> {
        if self.sequence.checked_add(1) != Some(sequence) {
            return Err(invalid());
        }
        self.sequence = sequence;
        Ok(())
    }
    fn observe(&mut self, event: ClientPoll) -> Result<()> {
        match event {
            ClientPoll::Pending => {}
            ClientPoll::Started { process_id } => {
                if process_id == 0 || self.process_id.replace(process_id).is_some() {
                    return Err(invalid());
                }
            }
            ClientPoll::Output {
                sequence,
                stream,
                bytes,
            } => {
                self.next_sequence(sequence)?;
                match stream {
                    OutputStream::Stdout => {
                        self.stdout_hash.update(&bytes);
                        self.stdout_bytes = self.stdout_bytes.saturating_add(bytes.len() as u64);
                    }
                    OutputStream::Stderr => {
                        self.stderr_hash.update(&bytes);
                        self.stderr_bytes = self.stderr_bytes.saturating_add(bytes.len() as u64);
                    }
                }
                if self.stdout_bytes.saturating_add(self.stderr_bytes)
                    > recipe::MAX_STREAM_BYTES as u64
                {
                    return Err(invalid());
                }
                if let Some(exchange) = &mut self.exchange {
                    if stream == OutputStream::Stdout {
                        exchange.observe_stdout(&bytes).map_err(|_| invalid())?;
                    }
                } else if stream == OutputStream::Stdout {
                    if self.control_stdout.len().saturating_add(bytes.len())
                        > 4 * codeswitch_runner::startup_canary::MAX_STARTUP_CANARY_REPLY_BYTES
                    {
                        return Err(invalid());
                    }
                    self.control_stdout.extend(bytes);
                } else {
                    return Err(invalid());
                }
            }
            ClientPoll::InputWritten {
                sequence,
                control_sequence,
                byte_count,
            } => {
                self.next_sequence(sequence)?;
                let input = self.input.take().ok_or_else(invalid)?;
                if input.control_sequence != control_sequence
                    || input.bytes != byte_count
                    || self.input_claim_in_progress
                {
                    return Err(invalid());
                }
                self.exchange
                    .as_mut()
                    .ok_or_else(invalid)?
                    .input_written(input.sequence, byte_count)
                    .map_err(|_| invalid())?;
                self.input_bytes += byte_count as u64;
                self.input_frames += 1;
            }
            ClientPoll::InputClosed {
                sequence,
                control_sequence,
            } => {
                self.next_sequence(sequence)?;
                if !self.close_attempted
                    || self.close_sequence != Some(control_sequence)
                    || self.input_closed
                    || self.input.is_some()
                {
                    return Err(invalid());
                }
                self.input_closed = true;
            }
            ClientPoll::Terminal(terminal) => {
                if self.terminal.replace(*terminal).is_some() {
                    return Err(invalid());
                }
            }
        }
        Ok(())
    }
    fn snapshot(&self) -> ExperimentMetadataObservation {
        let terminal = self.terminal.as_ref();
        let stream = terminal.and_then(|t| t.stream.clone());
        let complete = stream.as_ref().is_some_and(|s| {
            s.complete
                && s.last_sequence == self.sequence
                && s.stdout_bytes == self.stdout_bytes
                && s.stderr_bytes == self.stderr_bytes
                && s.input_bytes == self.input_bytes
                && s.input_closed == self.input_closed
        });
        ExperimentMetadataObservation {
            stage: self.stage,
            spawn_attempted: self.attempted,
            runner_binding: self.binding.clone(),
            directory_identity: self
                .client
                .as_ref()
                .and_then(RunnerClient::directory_identity)
                .cloned(),
            process_id: self.process_id,
            terminal_received: terminal.is_some(),
            terminal_reason: terminal.map(|t| t.reason),
            exit_code: terminal.and_then(|t| t.exit_code),
            signal: terminal.and_then(|t| t.signal),
            stream,
            last_sequence: self.sequence,
            stdout_bytes: self.stdout_bytes,
            stderr_bytes: self.stderr_bytes,
            stdout_sha256: format!("{:x}", self.stdout_hash.clone().finalize()),
            stderr_sha256: format!("{:x}", self.stderr_hash.clone().finalize()),
            input_bytes: self.input_bytes,
            input_frames_written: self.input_frames,
            input_closed: self.input_closed,
            complete_received_stream: complete,
            accepted_control_transcript: None,
            configuration_subset_digest: None,
            observed_loopback_challenges: 0,
            fixed_stage_observed: false,
            original_seals_observed: false,
            descendant_quiescence_verified: false,
            workspace_reconciled: false,
        }
    }
    fn completed(
        &self,
        claim: &ExperimentMetadataLaunchClaim,
        loopback: usize,
    ) -> Result<ExperimentMetadataObservation> {
        let mut observation = self.snapshot();
        let terminal = self.terminal.as_ref().ok_or_else(invalid)?;
        if terminal.binding.as_ref() != Some(&self.binding)
            || terminal.process_id != self.process_id
            || self.process_id.is_none()
            || terminal.reason != StopReason::ProcessExited
            || terminal.exit_code != Some(0)
            || terminal.signal.is_some()
            || observation.directory_identity.as_ref().is_none_or(|d| {
                d.device != claim.working_directory_identity.device
                    || d.inode != claim.working_directory_identity.inode
            })
            || !observation.complete_received_stream
            || terminal.descendant_quiescence_verified
            || terminal.workspace_reconciled
            || self.input.is_some()
            || self.input_claim_in_progress
        {
            return Err(invalid());
        }
        if let Some(exchange) = &self.exchange {
            let summary = exchange.summary().ok_or_else(invalid)?;
            if !self.input_closed
                || self.input_frames != 5
                || summary.input_frames_written != 5
                || summary.stdout_bytes as u64 != self.stdout_bytes
                || !summary.signed_out_before_and_after
                || summary.execution_available
            {
                return Err(invalid());
            }
            observation.configuration_subset_digest = Some(summary.configuration_subset_digest);
        } else {
            if !terminal.output.capture_complete
                || terminal.output.discarded_bytes != 0
                || STANDARD
                    .decode(&terminal.output.stdout_base64)
                    .map_err(|_| invalid())?
                    != self.control_stdout
                || !STANDARD
                    .decode(&terminal.output.stderr_base64)
                    .map_err(|_| invalid())?
                    .is_empty()
            {
                return Err(invalid());
            }
            let stage = if self.stage == ExperimentMetadataStage::Positive {
                StartupControlStage::Positive
            } else {
                StartupControlStage::Restricted
            };
            let mut collector =
                StartupControlCollector::new(claim.canary.clone().ok_or_else(invalid)?, stage)
                    .map_err(|_| invalid())?;
            collector
                .push_stdout(&self.control_stdout)
                .map_err(|_| invalid())?;
            observation.accepted_control_transcript = Some(
                collector
                    .finish(Some(0), None, true)
                    .map_err(|_| invalid())?
                    .accepted_stdout,
            );
            observation.observed_loopback_challenges = loopback;
        }
        observation.fixed_stage_observed = true;
        Ok(observation)
    }
}
impl MetadataState {
    pub(super) fn new<P: Platform>(
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
        request: &ExperimentMetadataRequest,
    ) -> Result<Self> {
        if !cfg!(target_os = "macos")
            || request.command_id.is_nil()
            || request.attempt_id.is_nil()
            || request.command_id == request.attempt_id
            || !valid_hash(&request.expected_binding_digest)
        {
            return Err(invalid());
        }
        let _gate = owner.store.dispatch_guard().map_err(storage)?;
        let (reserved, _) = owner
            .permit
            .validate_workspace_owner(owner.store, &owner.session)?;
        if journal::read_history(owner.store, &reserved)?.is_some()
            || execution_intent::read_history(owner.store, &reserved)?.is_some()
            || positive_control::fence_exists(owner.store, reserved.record.identity.experiment_id)?
            || restricted_canary::read_history(owner.store, &reserved)?.is_some()
            || [request.command_id, request.attempt_id]
                .contains(&reserved.record.identity.command_id)
        {
            return Err(invalid());
        }
        let source = config.execution_source(owner)?;
        if source.record.revision != request.expected_configuration_revision
            || source.record.binding.binding_digest != request.expected_binding_digest
        {
            return Err(invalid());
        }
        let mut binding = ExperimentMetadataBinding {
            identity: source.record.identity.clone(),
            request: request.clone(),
            configuration_source: journal::receipt(&source)?,
            configuration_root: owner
                .backend
                .parent
                .as_ref()
                .ok_or_else(invalid)?
                .root()
                .join(codeswitch_workspace::METADATA_CONFIGURATION_CHILD),
            configuration_sha256: bytes_hash(recipe::configuration().as_bytes()),
            recipe_sha256: recipe_hash()?,
            observer_source_sha256: bytes_hash(include_bytes!("experiment_metadata.rs")),
            binding_digest: String::new(),
        };
        binding.binding_digest = journal::binding_hash(&binding)?;
        let pending = ExperimentMetadataRecord {
            revision: 1,
            phase: ExperimentMetadataPhase::StagingClaimed,
            binding,
            staging_may_have_started: true,
            staging_attempted: None,
            staged_configuration: None,
            launches: vec![],
            observations: vec![],
            failure: None,
            stop_requested: false,
            execution_available: false,
            qualification_advanced: false,
            resources_released: false,
        };
        journal::validate(&pending, &source, None)?;
        Ok(Self {
            stages: vec![],
            launches: vec![],
            stager: None,
            anchor: None,
            listener: None,
            source,
            request: request.clone(),
            pending: Some(pending),
            committed: None,
            budget: Budget::for_duration(&owner.stop, Duration::from_secs(60))
                .map_err(|_| invalid())?,
            staging_attempted: false,
            current_stage: 0,
            failure: None,
            drain_deadline: None,
            finished: false,
        })
    }
    pub(super) fn record(&self) -> Option<&ExperimentMetadataHistory> {
        self.committed.as_ref()
    }
    pub(super) fn persistence_pending(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn request<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
        request: &ExperimentMetadataRequest,
    ) -> Result<&ExperimentMetadataHistory> {
        if &self.request != request {
            return Err(invalid());
        }
        if self.pending.is_some() {
            self.flush(owner, config)?;
        } else {
            let _gate = owner.store.dispatch_guard().map_err(storage)?;
            self.current_history(owner)?;
        }
        self.committed.as_ref().ok_or_else(invalid)
    }
    pub(super) fn advance<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
    ) -> Result<Option<&ExperimentMetadataHistory>> {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.advance_inner(owner, config)
        }));
        match result {
            Ok(Ok(())) => {}
            Ok(Err(error)) if matches!(error, Error::Persistence(_)) => return Err(error),
            Ok(Err(error)) => {
                self.fence(owner, ExperimentMetadataFailure::AuthorityLost);
                self.stop_once();
                return Err(error);
            }
            Err(_) => {
                self.fence(owner, ExperimentMetadataFailure::Interrupted);
                self.stop_once();
                return Err(invalid());
            }
        }
        Ok(self.committed.as_ref())
    }
    fn advance_inner<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
    ) -> Result<()> {
        if self.pending.is_some() {
            return self.flush(owner, config);
        }
        if self.finished {
            let _gate = owner.store.dispatch_guard().map_err(storage)?;
            return self.current_history(owner);
        }
        if owner.stop.is_cancelled() || self.budget.remaining(&owner.stop).is_err() {
            self.fence(owner, ExperimentMetadataFailure::Stopped);
        }
        if self.failure.is_some() {
            return self.drain(owner, config);
        }
        if !self.staging_attempted {
            if self.stage(owner, config).is_err() {
                self.fence(owner, ExperimentMetadataFailure::StagingFailed);
                return self.finish(owner, config);
            }
            return self.flush(owner, config);
        }
        if self.current_stage >= 3 {
            return self.finish(owner, config);
        }
        if !self.stages[self.current_stage].attempted {
            if self.start_stage(owner, config).is_err() {
                self.fence(owner, ExperimentMetadataFailure::LaunchFailed);
            }
            return Ok(());
        }
        if self.listener.as_mut().ok_or_else(invalid)?.pump().is_err() {
            self.fence(owner, ExperimentMetadataFailure::LoopbackRejected);
            return self.drain(owner, config);
        }
        let event = {
            let _gate = owner.store.dispatch_guard().map_err(storage)?;
            self.current_live(owner, config)?;
            self.stages[self.current_stage]
                .client
                .as_mut()
                .ok_or_else(invalid)?
                .poll(POLL)
        };
        match event {
            Ok(event) => {
                if self.stages[self.current_stage].observe(event).is_err() {
                    self.fence(owner, ExperimentMetadataFailure::ProtocolRejected);
                }
            }
            Err(_) => self.fence(owner, ExperimentMetadataFailure::TransportFailed),
        }
        if self.failure.is_some() {
            return self.drain(owner, config);
        }
        if self.stages[self.current_stage].terminal.is_some() {
            if self.complete_stage(owner, config).is_err() {
                self.fence(owner, ExperimentMetadataFailure::InvalidTerminal);
                return self.finish(owner, config);
            }
            if self.current_stage >= 3 {
                return self.finish(owner, config);
            }
        } else if self.stages[self.current_stage].stage == ExperimentMetadataStage::Metadata {
            self.write_metadata(owner, config)?;
        }
        Ok(())
    }
    fn stage<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
    ) -> Result<()> {
        self.verify_physical(owner, config, false)?;
        {
            let _gate = owner.store.dispatch_guard().map_err(storage)?;
            self.current_live(owner, config)?;
            self.staging_attempted = true; // Before the first physical staging attempt.
            self.stager = Some(
                HeldMetadataConfiguration::from_held_parent(
                    owner.backend.parent.as_ref().ok_or_else(invalid)?,
                )
                .map_err(|_| invalid())?,
            );
            self.anchor = Some(
                owner
                    .backend
                    .fixture
                    .as_ref()
                    .ok_or_else(invalid)?
                    .hold_canary_anchor(&owner.stop)
                    .map_err(|_| invalid())?,
            );
            let root = self.stager.as_ref().ok_or_else(invalid)?.root_path();
            if root
                != self
                    .committed
                    .as_ref()
                    .ok_or_else(invalid)?
                    .record
                    .binding
                    .configuration_root
            {
                return Err(invalid());
            }
            self.stager
                .as_mut()
                .ok_or_else(invalid)?
                .stage(recipe::configuration().as_bytes(), &owner.stop)
                .map_err(|_| invalid())?;
            self.listener = Some(listener::LoopbackOwner::bind()?);
        }
        self.verify_physical(owner, config, false)?;
        let measured = measure_launch_files_with_checkpoint(
            &self.source.record.binding.paths.runtime,
            &self.source.record.binding.paths.helper,
            || self.checkpoint(owner),
        )
        .map_err(|_| invalid())?;
        let wrapper = measure_launch_files_with_checkpoint(
            Path::new(recipe::OUTER_GUARD_WRAPPER),
            &self.source.record.binding.paths.helper,
            || self.checkpoint(owner),
        )
        .map_err(|_| invalid())?;
        let (reserved, _) = {
            let _gate = owner.store.dispatch_guard().map_err(storage)?;
            owner
                .permit
                .validate_workspace_owner(owner.store, &owner.session)?
        };
        if measured.runtime() != &reserved.record.candidate.runtime
            || measured.helper() != &reserved.record.candidate.helper
            || wrapper.helper() != measured.helper()
        {
            return Err(invalid());
        }
        let binding = self
            .committed
            .as_ref()
            .ok_or_else(invalid)?
            .record
            .binding
            .clone();
        let mut claims = Vec::new();
        for stage in ExperimentMetadataStage::ALL {
            let canary = if stage == ExperimentMetadataStage::Metadata {
                None
            } else {
                Some(launch_recipe::canary(
                    self.anchor.as_ref().ok_or_else(invalid)?,
                    self.listener.as_ref().ok_or_else(invalid)?.port()?,
                ))
            };
            let launch = launch_recipe::launch(stage, &binding, &self.source, canary.as_ref())?;
            let bytes = serde_json::to_string(&launch).map_err(persistence)?;
            claims.push(ExperimentMetadataLaunchClaim {
                stage,
                launch_sha256: bytes_hash(bytes.as_bytes()),
                launch_bytes: bytes,
                runtime: measured.runtime().clone(),
                helper: measured.helper().clone(),
                wrapper: wrapper.runtime().clone(),
                measurement_observed_at_ms: measured.observed_at_ms(),
                working_directory_identity: if stage == ExperimentMetadataStage::Metadata {
                    self.stager
                        .as_ref()
                        .ok_or_else(invalid)?
                        .observation()
                        .ok_or_else(invalid)?
                        .nodes
                        .iter()
                        .find(|n| n.relative_path == "home" && n.directory)
                        .ok_or_else(invalid)?
                        .identity
                } else {
                    let physical = self.anchor.as_ref().ok_or_else(invalid)?.identities();
                    codeswitch_workspace::QualificationPhysicalIdentity {
                        device: physical.device,
                        inode: physical.repository_inode,
                    }
                },
                canary,
            });
            self.stages
                .push(LiveStage::new(&launch, stage, &binding.configuration_root)?);
            self.launches.push(Some(launch));
        }
        self.verify_physical(owner, config, false)?;
        let mut record = self.committed.as_ref().ok_or_else(invalid)?.record.clone();
        record.revision = 2;
        record.phase = ExperimentMetadataPhase::LaunchesClaimed;
        record.staging_attempted = Some(true);
        record.staged_configuration = Some(
            self.stager
                .as_ref()
                .ok_or_else(invalid)?
                .observation()
                .ok_or_else(invalid)?
                .clone(),
        );
        record.launches = claims;
        self.pending = Some(record);
        Ok(())
    }
    fn checkpoint<P: Platform>(
        &self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
    ) -> std::result::Result<(), codeswitch_providers::connection::inspection::InspectionError>
    {
        self.budget.remaining(&owner.stop).map(|_| ()).map_err(|_| {
            codeswitch_providers::connection::inspection::InspectionError::MeasurementTimedOut
        })
    }
    fn start_stage<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
    ) -> Result<()> {
        self.verify_physical(owner, config, false)?;
        if self.current_stage > 0
            && self.stages[..self.current_stage].iter().any(|stage| {
                stage
                    .observed
                    .as_ref()
                    .is_none_or(|o| !o.fixed_stage_observed || !o.original_seals_observed)
            })
        {
            return Err(invalid());
        }
        let claim =
            &self.committed.as_ref().ok_or_else(invalid)?.record.launches[self.current_stage];
        for measured in [&claim.runtime, &claim.helper, &claim.wrapper] {
            verify_file_identity(measured).map_err(|_| invalid())?;
        }
        let metadata_fd = if self.current_stage == 2 {
            Some(
                self.stager
                    .as_ref()
                    .ok_or_else(invalid)?
                    .synthetic_home_fd(&owner.stop)
                    .map_err(|_| invalid())?,
            )
        } else {
            None
        };
        let anchor = self.anchor.as_ref().ok_or_else(invalid)?;
        let fd = if let Some(file) = &metadata_fd {
            file.as_fd()
        } else {
            anchor.repository_fd(&owner.stop).map_err(|_| invalid())?
        };
        let _gate = owner.store.dispatch_guard().map_err(storage)?;
        self.current_live(owner, config)?;
        if self.current_stage == 0 {
            self.listener
                .as_mut()
                .ok_or_else(invalid)?
                .begin_positive(claim.canary.as_ref().ok_or_else(invalid)?)?;
        }
        let launch = self
            .launches
            .get_mut(self.current_stage)
            .and_then(Option::take)
            .ok_or_else(invalid)?;
        let stage = &mut self.stages[self.current_stage];
        if stage.attempted {
            return Err(invalid());
        }
        stage.attempted = true; // Consumed before spawn, even on lost result/panic.
        match RunnerClient::launch_anchored_retained(&claim.helper.path, launch, fd) {
            Ok(client) => stage.client = Some(client),
            Err((_, retained)) => {
                stage.client = retained.map(|client| *client);
                return Err(invalid());
            }
        }
        Ok(())
    }
    fn write_metadata<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
    ) -> Result<()> {
        if self.stages[self.current_stage].process_id.is_none() {
            return Ok(());
        }
        self.verify_physical(owner, config, true)?;
        let _gate = owner.store.dispatch_guard().map_err(storage)?;
        self.current_live(owner, config)?;
        let stage = &mut self.stages[self.current_stage];
        if stage.input.is_some() || stage.input_claim_in_progress || stage.close_attempted {
            return Ok(());
        }
        let exchange = stage.exchange.as_mut().ok_or_else(invalid)?;
        if let Some(input) = exchange.next_input().map_err(|_| invalid())? {
            stage.input_claim_in_progress = true;
            let sequence = stage
                .client
                .as_mut()
                .ok_or_else(invalid)?
                .write_input(input.bytes())
                .map_err(|_| invalid())?;
            stage.input = Some(InputClaim {
                control_sequence: sequence,
                sequence: input.sequence(),
                bytes: input.bytes().len(),
            });
            stage.input_claim_in_progress = false;
        } else if exchange.summary().is_some() {
            stage.close_attempted = true;
            stage.close_sequence = Some(
                stage
                    .client
                    .as_mut()
                    .ok_or_else(invalid)?
                    .close_input()
                    .map_err(|_| invalid())?,
            );
        }
        Ok(())
    }
    fn complete_stage<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
    ) -> Result<()> {
        self.listener.as_mut().ok_or_else(invalid)?.pump()?;
        let count = if self.current_stage == 0 {
            self.listener
                .as_mut()
                .ok_or_else(invalid)?
                .close_positive()?;
            self.listener.as_ref().ok_or_else(invalid)?.completed()
        } else {
            0
        };
        let claim =
            &self.committed.as_ref().ok_or_else(invalid)?.record.launches[self.current_stage];
        let mut observed = self.stages[self.current_stage].completed(claim, count)?;
        self.verify_physical(owner, config, self.current_stage == 2)?;
        observed.original_seals_observed = true;
        self.stages[self.current_stage].observed = Some(observed);
        self.current_stage += 1;
        Ok(())
    }
    fn verify_physical<P: Platform>(
        &self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
        runtime: bool,
    ) -> Result<()> {
        self.budget.remaining(&owner.stop).map_err(|_| invalid())?;
        config
            .verify_for_execution(owner, &self.budget)
            .map_err(|_| invalid())?;
        if let Some(anchor) = &self.anchor {
            anchor.verify_pristine(&owner.stop).map_err(|_| invalid())?;
        }
        if let Some(stager) = &self.stager {
            if runtime {
                stager
                    .observe_runtime_state(
                        &self.budget.options(&owner.stop).map_err(|_| invalid())?,
                    )
                    .map_err(|_| invalid())?;
            } else {
                stager.verify(&owner.stop).map_err(|_| invalid())?;
            }
        }
        self.budget.remaining(&owner.stop).map_err(|_| invalid())?;
        Ok(())
    }
    fn current_history<P: Platform>(
        &self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
    ) -> Result<()> {
        let (reserved, _) = owner
            .permit
            .validate_workspace_owner(owner.store, &owner.session)?;
        if journal::read_history(owner.store, &reserved)? != self.committed {
            return Err(invalid());
        }
        Ok(())
    }
    fn current_live<P: Platform>(
        &self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
    ) -> Result<()> {
        self.current_history(owner)?;
        if config.execution_source(owner)? != self.source {
            return Err(invalid());
        }
        self.budget.remaining(&owner.stop).map_err(|_| invalid())?;
        Ok(())
    }
    fn fence<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        failure: ExperimentMetadataFailure,
    ) {
        self.failure.get_or_insert(failure);
        owner.stop.cancel();
        self.drain_deadline
            .get_or_insert_with(|| Instant::now() + DRAIN);
        if let Some(stage) = self.stages.get_mut(self.current_stage) {
            if let Some(exchange) = &mut stage.exchange {
                exchange.fence();
            }
        }
    }
    fn stop_once(&mut self) {
        if let Some(stage) = self.stages.get_mut(self.current_stage) {
            if !stage.cancel_attempted && stage.terminal.is_none() {
                stage.cancel_attempted = true;
                if let Some(client) = &mut stage.client {
                    if client.cancel().is_err() {
                        self.drain_deadline = Some(Instant::now());
                    }
                }
            }
        }
    }
    fn drain<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
    ) -> Result<()> {
        self.stop_once();
        if let Some(stage) = self.stages.get_mut(self.current_stage) {
            if stage.terminal.is_none() && self.drain_deadline.is_some_and(|at| Instant::now() < at)
            {
                if let Some(client) = &mut stage.client {
                    match client.poll(POLL) {
                        Ok(event) => {
                            let _ = stage.observe(event);
                        }
                        Err(_) => self.drain_deadline = Some(Instant::now()),
                    }
                    if stage.terminal.is_none()
                        && self.drain_deadline.is_some_and(|at| Instant::now() < at)
                    {
                        return Ok(());
                    }
                }
            }
        }
        self.finish(owner, config)
    }
    fn finish<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
    ) -> Result<()> {
        let mut record = self.committed.as_ref().ok_or_else(invalid)?.record.clone();
        record.revision += 1;
        record.phase = if self.failure.is_none() && self.current_stage == 3 {
            ExperimentMetadataPhase::Observed
        } else {
            ExperimentMetadataPhase::ReconciliationRequired
        };
        record.staging_attempted = Some(self.staging_attempted);
        record.failure = self.failure;
        record.stop_requested = owner.stop.is_cancelled();
        record.observations = self
            .stages
            .iter()
            .filter(|s| s.attempted)
            .map(|s| s.observed.clone().unwrap_or_else(|| s.snapshot()))
            .collect();
        self.pending = Some(record);
        self.finished = true;
        self.budget.finish();
        self.flush(owner, config)
    }
    fn flush<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
    ) -> Result<()> {
        let record = self.pending.as_ref().ok_or_else(invalid)?.clone();
        let gate = owner.store.dispatch_guard().map_err(storage)?;
        let (reserved, execution_guard) = owner
            .permit
            .validate_workspace_owner(owner.store, &owner.session)?;
        let saved = journal::read_history(owner.store, &reserved)?;
        if saved.as_ref().is_some_and(|s| s.record == record) {
            self.committed = saved;
            self.pending = None;
            return Ok(());
        }
        if saved != self.committed
            || configuration::read_configuration_history(owner.store, &reserved)?.as_ref()
                != Some(&self.source)
        {
            return Err(invalid());
        }
        if record.phase != ExperimentMetadataPhase::ReconciliationRequired {
            if config.execution_source(owner)? != self.source || owner.stop.is_cancelled() {
                return Err(invalid());
            }
            if !self.finished {
                self.budget.remaining(&owner.stop).map_err(|_| invalid())?;
            }
        }
        journal::validate(
            &record,
            &self.source,
            self.committed.as_ref().map(|s| &s.record),
        )?;
        let id = record.binding.identity.experiment_id;
        let guards = [
            execution_guard,
            ProjectionGuard {
                key: configuration::configuration_key(id),
                expected_revision: self.source.record.revision,
            },
            ProjectionGuard {
                key: super::super::key(id),
                expected_revision: owner
                    .committed
                    .as_ref()
                    .ok_or_else(invalid)?
                    .record
                    .revision,
            },
        ];
        fault(1)?;
        journal::persist(owner.store, &gate, &record, &guards)?;
        fault(2)?;
        let saved = journal::read_history(owner.store, &reserved)?.ok_or_else(invalid)?;
        if saved.record != record {
            return Err(invalid());
        }
        self.committed = Some(saved);
        self.pending = None;
        Ok(())
    }
}
fn recipe_hash() -> Result<String> {
    hash(&(
        recipe::TEMPLATE,
        recipe::SOURCE_COMMIT,
        recipe::configuration(),
        recipe::arguments(),
        recipe::OUTER_GUARD,
        recipe::MAX_RUNTIME_MS,
        recipe::MAX_STREAM_BYTES,
        recipe::MAX_LINE_BYTES,
    ))
}
fn hash(value: &impl Serialize) -> Result<String> {
    Ok(bytes_hash(&serde_json::to_vec(value).map_err(persistence)?))
}
fn bytes_hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
fn invalid() -> Error {
    Error::Permission("Original metadata startup experiment is unavailable".into())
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
            "Injected metadata experiment receipt failure".into(),
        ))
    } else {
        Ok(())
    }
}
#[cfg(all(test, target_os = "macos"))]
#[path = "experiment_metadata_tests.rs"]
mod tests;
