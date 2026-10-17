//! Original-owner fixed sidecar execution only. No provider, model, stdin input,
//! qualification, reconciliation, cleanup or owner construction from history.
use super::*;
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

const MAX_REVISION: u64 = 2;
const MAX_RECORD_BYTES: usize = 32 * 1024;
const BUDGET: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(20);
const DRAIN: Duration = Duration::from_secs(2);
const STDOUT_CAP: usize = 8192;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentPositiveControlRequest {
    pub command_id: Uuid,
    pub expected_intent_revision: u64,
    pub expected_intent_digest: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentPositiveControlBinding {
    pub identity: ExperimentEffectIdentity,
    pub request: ExperimentPositiveControlRequest,
    pub intent_source: ExperimentExecutionReceiptSource,
    pub positive_launch_sha256: String,
    pub authority_digest: String,
    pub measurement_observed_at_ms: u64,
    pub observer_source_sha256: String,
    pub binding_digest: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExperimentPositiveControlPhase {
    LaunchClaimed,
    Observed,
    StoppedBeforeLaunch,
    ReconciliationRequired,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExperimentPositiveControlFailure {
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
pub struct ExperimentPositiveControlObservation {
    pub runner_binding: RunnerBinding,
    pub directory_identity: Option<codeswitch_runner::RunnerDirectoryIdentity>,
    pub process_id: Option<u32>,
    pub last_output_sequence: u64,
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
    /// Exact accepted, fixed-schema line including LF. Rejected raw bytes and
    /// stderr never enter history; hashes describe only bytes actually received.
    pub accepted_stdout_line: Option<String>,
    pub positive_matrix_observed: bool,
    pub postrun_seals_observed: bool,
    pub collector_provenance_unverified: bool,
    pub descendant_quiescence_verified: bool,
    pub workspace_reconciled: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentPositiveControlRecord {
    pub revision: u64,
    pub phase: ExperimentPositiveControlPhase,
    pub binding: ExperimentPositiveControlBinding,
    /// True from the durable claim onward, including an unknown crash window.
    pub native_effects_may_have_started: bool,
    pub spawn_attempted: Option<bool>,
    pub stop_requested: bool,
    pub failure: Option<ExperimentPositiveControlFailure>,
    pub observation: Option<ExperimentPositiveControlObservation>,
    pub execution_available: bool,
    pub qualification_advanced: bool,
    pub resources_released: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentPositiveControlHistory {
    pub record: ExperimentPositiveControlRecord,
    pub command_id: String,
    pub event_id: String,
    pub event_sequence: u64,
}
impl ExperimentWorkspaceService<'_> {
    pub fn positive_control_snapshot(
        &self,
        session: &CoreSession,
        experiment_id: Uuid,
    ) -> Result<Option<ExperimentPositiveControlHistory>> {
        let _gate = self.store.dispatch_guard().map_err(storage)?;
        current(self.store, session)?;
        let reserved = read_reservation(self.store)?.ok_or_else(invalid)?;
        if reserved.record.identity.experiment_id != experiment_id {
            return Err(invalid());
        }
        read_history(self.store, &reserved)
    }
}

pub(super) struct PositiveControlState {
    request: ExperimentPositiveControlRequest,
    source: Option<ExperimentExecutionIntentHistory>,
    pending: Option<ExperimentPositiveControlRecord>,
    committed: Option<ExperimentPositiveControlHistory>,
    budget: Budget,
    // Declared here, retained with the original native owner. No transport is
    // reconstructed from a record, and no uncertain launch is attempted twice.
    client: Option<RunnerClient>,
    spawn_attempted: bool,
    failure: Option<ExperimentPositiveControlFailure>,
    drain_deadline: Option<Instant>,
    cancel_attempted: bool,
    stdout: Vec<u8>,
    stdout_hash: Sha256,
    stderr_hash: Sha256,
    stdout_count: u64,
    stderr_count: u64,
    last_sequence: u64,
    process_id: Option<u32>,
    terminal: Option<TerminalObservation>,
    finished: bool,
}
impl PositiveControlState {
    #[cfg(test)]
    pub(super) fn reset_diagnostics_for_tests() {
        tests::reset_diagnostics();
    }
    #[cfg(test)]
    pub(super) fn diagnostics_for_tests(&self) -> String {
        tests::diagnostics(self)
    }
    pub(super) fn new(
        request: &ExperimentPositiveControlRequest,
        stop: &VolumeCancellation,
    ) -> Result<Self> {
        if request.command_id.is_nil()
            || request.expected_intent_revision != 1
            || !hash_valid(&request.expected_intent_digest)
        {
            return Err(invalid());
        }
        Ok(Self {
            request: request.clone(),
            source: None,
            pending: None,
            committed: None,
            budget: Budget::for_duration(stop, control_budget()).map_err(|_| invalid())?,
            client: None,
            spawn_attempted: false,
            failure: None,
            drain_deadline: None,
            cancel_attempted: false,
            stdout: Vec::with_capacity(STDOUT_CAP),
            stdout_hash: Sha256::new(),
            stderr_hash: Sha256::new(),
            stdout_count: 0,
            stderr_count: 0,
            last_sequence: 0,
            process_id: None,
            terminal: None,
            finished: false,
        })
    }
    /// Same retained state only. Receipt reads alone never construct this proof.
    /// Caller holds the Store dispatch gate; physical seals are checked separately.
    pub(super) fn restricted_source<P: Platform>(
        &self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        intent: &execution_intent::ExecutionIntentState,
    ) -> Result<ExperimentPositiveControlHistory> {
        let (reserved, _) = owner
            .permit
            .validate_workspace_owner(owner.store, &owner.session)?;
        let saved = read_history(owner.store, &reserved)?.ok_or_else(invalid)?;
        if !self.finished
            || !self.spawn_attempted
            || self.pending.is_some()
            || self.failure.is_some()
            || self.client.is_none()
            || self.terminal.is_none()
            || self.committed.as_ref() != Some(&saved)
            || saved.record.phase != ExperimentPositiveControlPhase::Observed
            || self.source.as_ref() != Some(&intent.control_source(owner)?)
        {
            return Err(invalid());
        }
        let mut retained = self.observation()?;
        // This flag records the already authenticated earlier observation; its
        // full strict seal is freshly checked by the restricted prelaunch path.
        retained.postrun_seals_observed = true;
        if saved.record.observation.as_ref() != Some(&retained) {
            return Err(invalid());
        }
        Ok(saved)
    }
    /// Retained-owner checks over values authenticated in this live boundary.
    pub(super) fn check_live_source(
        &self,
        saved: &ExperimentPositiveControlHistory,
        intent: &ExperimentExecutionIntentHistory,
    ) -> Result<()> {
        if !self.finished
            || !self.spawn_attempted
            || self.pending.is_some()
            || self.failure.is_some()
            || self.client.is_none()
            || self.terminal.is_none()
            || self.committed.as_ref() != Some(saved)
            || saved.record.phase != ExperimentPositiveControlPhase::Observed
            || self.source.as_ref() != Some(intent)
        {
            return Err(invalid());
        }
        let mut retained = self.observation()?;
        retained.postrun_seals_observed = true;
        if saved.record.observation.as_ref() != Some(&retained) {
            return Err(invalid());
        }
        Ok(())
    }
    pub(super) fn record(&self) -> Option<&ExperimentPositiveControlHistory> {
        self.committed.as_ref()
    }
    pub(super) fn persistence_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn request<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
        intent: &execution_intent::ExecutionIntentState,
        request: &ExperimentPositiveControlRequest,
    ) -> Result<&ExperimentPositiveControlHistory> {
        if request != &self.request {
            return Err(invalid());
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.request_inner(owner, config, intent)
        }))
        .unwrap_or_else(|_| Err(invalid()));
        if result
            .as_ref()
            .is_err_and(|e| !matches!(e, Error::Persistence(_)))
        {
            self.fence(owner, ExperimentPositiveControlFailure::PhysicalChanged);
        }
        result?;
        self.committed.as_ref().ok_or_else(invalid)
    }
    fn request_inner<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
        intent: &execution_intent::ExecutionIntentState,
    ) -> Result<()> {
        if self.pending.is_some() {
            return self.flush(owner, config, intent);
        }
        if let Some(saved) = &self.committed {
            let _gate = owner.store.dispatch_guard().map_err(storage)?;
            let (reserved, _) = owner
                .permit
                .validate_workspace_owner(owner.store, &owner.session)?;
            return if read_history(owner.store, &reserved)?.as_ref() == Some(saved) {
                Ok(())
            } else {
                Err(invalid())
            };
        }
        if self.source.is_some() {
            return Err(invalid());
        }
        let source = {
            let _gate = owner.store.dispatch_guard().map_err(storage)?;
            let (reserved, _) = owner
                .permit
                .validate_workspace_owner(owner.store, &owner.session)?;
            if read_history(owner.store, &reserved)?.is_some() {
                return Err(invalid());
            }
            let source = intent.control_source(owner)?;
            if source.record.revision != self.request.expected_intent_revision
                || hash(&source.record)? != self.request.expected_intent_digest
                || [
                    source.record.binding.context.request.command_id,
                    reserved.record.identity.command_id,
                ]
                .contains(&self.request.command_id)
            {
                return Err(invalid());
            }
            config.execution_source(owner)?;
            source
        };
        self.source = Some(source.clone());
        let measured_at = self.verify_physical(owner, config, intent, true)?;
        let mut binding = ExperimentPositiveControlBinding {
            identity: source.record.binding.context.identity.clone(),
            request: self.request.clone(),
            intent_source: receipt(&source)?,
            positive_launch_sha256: source.record.binding.positive_launch_sha256.clone(),
            authority_digest: source.record.binding.authority_digest.clone(),
            measurement_observed_at_ms: measured_at,
            observer_source_sha256: bytes_hash(include_bytes!("experiment_positive_control.rs")),
            binding_digest: String::new(),
        };
        binding.binding_digest = binding_hash(&binding)?;
        self.pending = Some(ExperimentPositiveControlRecord {
            revision: 1,
            phase: ExperimentPositiveControlPhase::LaunchClaimed,
            binding,
            native_effects_may_have_started: true,
            spawn_attempted: None,
            stop_requested: false,
            failure: None,
            observation: None,
            execution_available: false,
            qualification_advanced: false,
            resources_released: false,
        });
        self.flush(owner, config, intent)
    }
    pub(super) fn advance<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
        intent: &execution_intent::ExecutionIntentState,
    ) -> Result<Option<&ExperimentPositiveControlHistory>> {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.advance_inner(owner, config, intent)
        }));
        let result = match result {
            Ok(value) => value,
            Err(_) => {
                self.fence(owner, ExperimentPositiveControlFailure::Interrupted);
                Err(invalid())
            }
        };
        if result.is_err() && self.spawn_attempted && !self.finished {
            self.fence(owner, ExperimentPositiveControlFailure::AuthorityLost);
            self.poll_stopping(owner);
        }
        result?;
        Ok(self.committed.as_ref())
    }
    fn advance_inner<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
        intent: &execution_intent::ExecutionIntentState,
    ) -> Result<()> {
        if self.pending.is_some() {
            return self.flush(owner, config, intent);
        }
        if self.finished {
            return Ok(());
        }
        if self.committed.is_none() {
            return Err(invalid());
        }
        if !self.spawn_attempted {
            if owner.stop.is_cancelled() || self.budget.remaining(&owner.stop).is_err() {
                self.fence(owner, ExperimentPositiveControlFailure::Stopped);
                return self.finish(owner, config, intent);
            }
            if let Err(error) = self.verify_physical(owner, config, intent, true) {
                self.fence(owner, ExperimentPositiveControlFailure::PhysicalChanged);
                self.finish(owner, config, intent)?;
                return Err(error);
            }
            #[cfg(test)]
            tests::before_anchor();
            let anchor = intent.control_anchor()?;
            let fd = match anchor.repository_fd(&owner.stop) {
                Ok(fd) => fd,
                Err(_) => {
                    self.fence(owner, ExperimentPositiveControlFailure::PhysicalChanged);
                    return self.finish(owner, config, intent);
                }
            };
            #[cfg(test)]
            tests::before_spawn();
            #[cfg(test)]
            let gate_diagnostic = tests::diagnostic_span("dispatchGate", false);
            let gate = owner.store.dispatch_guard().map_err(storage)?;
            #[cfg(test)]
            drop(gate_diagnostic);
            if let Err(error) = self.current_live(owner, config, intent) {
                drop(gate);
                self.fence(owner, ExperimentPositiveControlFailure::AuthorityLost);
                return Err(error);
            }
            let source = self.source.as_ref().ok_or_else(invalid)?;
            let launch: RunnerLaunch =
                serde_json::from_str(&source.record.binding.positive_launch_bytes)
                    .map_err(|_| invalid())?;
            let files_current = [
                &source.record.binding.measurement.runtime,
                &source.record.binding.measurement.helper,
            ]
            .into_iter()
            .all(|measured| {
                codeswitch_providers::qualification::verify_file_identity(measured).is_ok()
            });
            if !files_current {
                drop(gate);
                self.fence(owner, ExperimentPositiveControlFailure::PhysicalChanged);
                return self.finish(owner, config, intent);
            }
            self.spawn_attempted = true;
            let result = {
                #[cfg(test)]
                let _diagnostic = tests::diagnostic_span("launch", true);
                RunnerClient::launch_anchored(
                    &source.record.binding.measurement.helper.path,
                    launch,
                    fd,
                )
            };
            #[cfg(test)]
            tests::diagnostic_client_result("launch", &result);
            match result {
                Ok(client) => self.client = Some(client),
                Err(_) => self.fence(owner, ExperimentPositiveControlFailure::LaunchFailed),
            }
            drop(gate);
            if self.client.is_none() {
                return self.finish(owner, config, intent);
            }
            return Ok(());
        }
        if self.failure.is_none() {
            if owner.stop.is_cancelled() {
                self.fence(owner, ExperimentPositiveControlFailure::Stopped);
            } else if self.budget.remaining(&owner.stop).is_err() {
                self.fence(owner, ExperimentPositiveControlFailure::Deadline);
            }
        }
        if self.failure.is_none() {
            #[cfg(test)]
            let gate_diagnostic = tests::diagnostic_span("dispatchGate", false);
            let gate = owner.store.dispatch_guard().map_err(storage)?;
            #[cfg(test)]
            drop(gate_diagnostic);
            if self.current_live(owner, config, intent).is_err() {
                drop(gate);
                self.fence(owner, ExperimentPositiveControlFailure::AuthorityLost);
            } else {
                let event = {
                    #[cfg(test)]
                    let _diagnostic = tests::diagnostic_span("activePoll", true);
                    self.client.as_mut().ok_or_else(invalid)?.poll(POLL)
                };
                #[cfg(test)]
                tests::diagnostic_client_result("activePoll", &event);
                drop(gate);
                self.observe(owner, event);
            }
        }
        if self.failure.is_some() && self.terminal.is_none() {
            self.poll_stopping(owner);
        }
        if self.terminal.is_some()
            || self.client.is_none()
            || self.drain_deadline.is_some_and(|at| Instant::now() >= at)
        {
            self.finish(owner, config, intent)?;
        }
        Ok(())
    }
    fn fence<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        reason: ExperimentPositiveControlFailure,
    ) {
        self.failure.get_or_insert(reason);
        owner.stop.cancel();
        self.drain_deadline
            .get_or_insert_with(|| Instant::now() + DRAIN);
    }
    fn poll_stopping<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
    ) {
        let Some(client) = &mut self.client else {
            return;
        };
        if !self.cancel_attempted {
            self.cancel_attempted = true;
            let cancelled = {
                #[cfg(test)]
                let _diagnostic = tests::diagnostic_span("cancel", true);
                client.cancel()
            };
            #[cfg(test)]
            tests::diagnostic_client_result("cancel", &cancelled);
            if cancelled.is_err() {
                self.failure
                    .get_or_insert(ExperimentPositiveControlFailure::TransportFailed);
                self.drain_deadline = Some(Instant::now());
                return;
            }
        }
        if self.drain_deadline.is_some_and(|at| Instant::now() >= at) {
            return;
        }
        let event = {
            #[cfg(test)]
            let _diagnostic = tests::diagnostic_span("stoppingPoll", true);
            client.poll(POLL)
        };
        #[cfg(test)]
        tests::diagnostic_client_result("stoppingPoll", &event);
        self.observe(owner, event);
    }
    fn observe<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        event: std::result::Result<ClientPoll, codeswitch_runner::ClientError>,
    ) {
        match event {
            Ok(ClientPoll::Pending) => {}
            Ok(ClientPoll::Started { process_id }) => {
                if self.process_id.replace(process_id).is_some() {
                    self.fence(owner, ExperimentPositiveControlFailure::InvalidTerminal);
                }
            }
            Ok(ClientPoll::Output {
                sequence,
                stream,
                bytes,
            }) => {
                if sequence != self.last_sequence.saturating_add(1) {
                    self.fence(owner, ExperimentPositiveControlFailure::InvalidTerminal);
                }
                self.last_sequence = sequence;
                match stream {
                    OutputStream::Stdout => {
                        self.stdout_hash.update(&bytes);
                        self.stdout_count = self.stdout_count.saturating_add(bytes.len() as u64);
                        let keep = bytes
                            .len()
                            .min(STDOUT_CAP.saturating_sub(self.stdout.len()));
                        self.stdout.extend_from_slice(&bytes[..keep]);
                        if self.stdout_count > STDOUT_CAP as u64 {
                            self.fence(owner, ExperimentPositiveControlFailure::OutputLimit);
                        }
                    }
                    OutputStream::Stderr => {
                        self.stderr_hash.update(&bytes);
                        self.stderr_count = self.stderr_count.saturating_add(bytes.len() as u64);
                        self.fence(owner, ExperimentPositiveControlFailure::OutputRejected);
                    }
                }
            }
            Ok(ClientPoll::InputWritten { .. } | ClientPoll::InputClosed { .. }) => {
                self.fence(owner, ExperimentPositiveControlFailure::UnexpectedInput)
            }
            Ok(ClientPoll::Terminal(terminal)) => self.terminal = Some(*terminal),
            Err(_) => {
                self.fence(owner, ExperimentPositiveControlFailure::TransportFailed);
                self.drain_deadline = Some(Instant::now());
            }
        }
    }
    fn verify_physical<P: Platform>(
        &self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
        intent: &execution_intent::ExecutionIntentState,
        measure: bool,
    ) -> Result<u64> {
        #[cfg(test)]
        let _diagnostic = tests::diagnostic_span(
            if measure {
                "prePhysical"
            } else {
                "postPhysical"
            },
            false,
        );
        self.budget.remaining(&owner.stop).map_err(|_| invalid())?;
        config
            .verify_for_execution(owner, &self.budget)
            .map_err(|_| invalid())?;
        intent
            .control_anchor()?
            .verify_pristine(&owner.stop)
            .map_err(|_| invalid())?;
        let b = &self.source.as_ref().ok_or_else(invalid)?.record.binding;
        let at = if measure {
            let measured = measure_launch_files_with_checkpoint(&b.measurement.runtime.path, &b.measurement.helper.path, || {
                self.budget.remaining(&owner.stop).map(|_| ()).map_err(|_| codeswitch_providers::connection::inspection::InspectionError::MeasurementTimedOut)
            }).map_err(|_| invalid())?;
            if measured.runtime() != &b.measurement.runtime
                || measured.helper() != &b.measurement.helper
            {
                return Err(invalid());
            }
            measured.observed_at_ms()
        } else {
            for file in [&b.measurement.runtime, &b.measurement.helper] {
                self.budget.remaining(&owner.stop).map_err(|_| invalid())?;
                codeswitch_providers::qualification::verify_file_identity(file)
                    .map_err(|_| invalid())?;
            }
            b.measurement.observed_at_ms
        };
        #[cfg(test)]
        tests::after_measurements();
        // Hashing can be slow. Reobserve both exact seals after those reads;
        // the repository descriptor check alone would not cover config drift.
        config
            .verify_for_execution(owner, &self.budget)
            .map_err(|_| invalid())?;
        intent
            .control_anchor()?
            .verify_pristine(&owner.stop)
            .map_err(|_| invalid())?;
        self.budget.remaining(&owner.stop).map_err(|_| invalid())?;
        Ok(at)
    }
    // Caller holds the dispatch gate. Physical/mount/hash reads are separate.
    fn current_live<P: Platform>(
        &self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
        intent: &execution_intent::ExecutionIntentState,
    ) -> Result<()> {
        #[cfg(test)]
        let _diagnostic = tests::diagnostic_span("currentLive", false);
        let (reserved, _) = {
            #[cfg(test)]
            let _diagnostic = tests::diagnostic_span("sourcePermit", false);
            let result = owner
                .permit
                .validate_workspace_owner(owner.store, &owner.session);
            #[cfg(test)]
            tests::diagnostic_local_result("sourcePermit", &result);
            result
        }?;
        if Some(&{
            #[cfg(test)]
            let _diagnostic = tests::diagnostic_span("sourceIntent", false);
            let result = intent.control_source(owner);
            #[cfg(test)]
            tests::diagnostic_local_result("sourceIntent", &result);
            result
        }?) != self.source.as_ref()
            || {
                #[cfg(test)]
                let _diagnostic = tests::diagnostic_span("sourcePositive", false);
                let result = read_history(owner.store, &reserved);
                #[cfg(test)]
                tests::diagnostic_local_result("sourcePositive", &result);
                result
            }? != self.committed
        {
            return Err(invalid());
        }
        let config = {
            #[cfg(test)]
            let _diagnostic = tests::diagnostic_span("sourceConfig", false);
            let result = config.execution_source(owner);
            #[cfg(test)]
            tests::diagnostic_local_result("sourceConfig", &result);
            result
        }?;
        if config.record.binding
            != self
                .source
                .as_ref()
                .ok_or_else(invalid)?
                .record
                .binding
                .configuration
        {
            return Err(invalid());
        }
        self.budget.remaining(&owner.stop).map_err(|_| invalid())?;
        Ok(())
    }
    fn finish<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
        intent: &execution_intent::ExecutionIntentState,
    ) -> Result<()> {
        #[cfg(test)]
        let _diagnostic = tests::diagnostic_span("finish", false);
        if self.pending.is_some() {
            return self.flush(owner, config, intent);
        }
        #[cfg(test)]
        tests::before_finish();
        let mut observation = self.observation()?;
        if self.spawn_attempted && self.failure.is_none() {
            if !observation.positive_matrix_observed {
                self.fence(owner, ExperimentPositiveControlFailure::InvalidTerminal);
            } else if self.verify_physical(owner, config, intent, false).is_err() {
                self.fence(owner, ExperimentPositiveControlFailure::PhysicalChanged);
            } else {
                observation.postrun_seals_observed = true;
            }
        }
        let mut record = self.committed.as_ref().ok_or_else(invalid)?.record.clone();
        record.revision = 2;
        record.spawn_attempted = Some(self.spawn_attempted);
        record.stop_requested = owner.stop.is_cancelled();
        record.failure = self.failure;
        record.observation = self.spawn_attempted.then_some(observation);
        record.phase = if !self.spawn_attempted {
            ExperimentPositiveControlPhase::StoppedBeforeLaunch
        } else if self.failure.is_none() {
            ExperimentPositiveControlPhase::Observed
        } else {
            ExperimentPositiveControlPhase::ReconciliationRequired
        };
        self.pending = Some(record);
        self.budget.finish();
        self.finished = true;
        self.flush(owner, config, intent)
    }
    fn observation(&self) -> Result<ExperimentPositiveControlObservation> {
        let source = self.source.as_ref().ok_or_else(invalid)?;
        let b = &source.record.binding;
        let mut o = ExperimentPositiveControlObservation {
            runner_binding: b.positive_launch.binding.clone(),
            directory_identity: self
                .client
                .as_ref()
                .and_then(RunnerClient::directory_identity)
                .cloned(),
            process_id: self.process_id,
            last_output_sequence: self.last_sequence,
            stdout_received_bytes: self.stdout_count,
            stderr_received_bytes: self.stderr_count,
            stdout_received_sha256: format!("{:x}", self.stdout_hash.clone().finalize()),
            stderr_received_sha256: format!("{:x}", self.stderr_hash.clone().finalize()),
            complete_received_stream: false,
            terminal_received: self.terminal.is_some(),
            helper_eof_and_exit_validated: self.terminal.is_some(),
            terminal_reason: None,
            exit_code: None,
            signal: None,
            stream: None,
            terminal_mirror_matches: false,
            terminal_discarded_bytes: None,
            terminal_capture_complete: None,
            accepted_stdout_line: None,
            positive_matrix_observed: false,
            postrun_seals_observed: false,
            collector_provenance_unverified: true,
            descendant_quiescence_verified: false,
            workspace_reconciled: false,
        };
        let Some(t) = &self.terminal else {
            return Ok(o);
        };
        o.terminal_reason = Some(t.reason);
        o.exit_code = t.exit_code;
        o.signal = t.signal;
        o.stream = t.stream.clone();
        o.terminal_discarded_bytes = Some(t.output.discarded_bytes);
        o.terminal_capture_complete = Some(t.output.capture_complete);
        let Some(stream) = &t.stream else {
            return Ok(o);
        };
        o.complete_received_stream = stream.complete
            && stream.last_sequence == self.last_sequence
            && stream.stdout_bytes == self.stdout_count
            && stream.stderr_bytes == self.stderr_count;
        let stdout = STANDARD
            .decode(&t.output.stdout_base64)
            .map_err(|_| invalid())?;
        let stderr = STANDARD
            .decode(&t.output.stderr_base64)
            .map_err(|_| invalid())?;
        o.terminal_mirror_matches = self.stdout_count == self.stdout.len() as u64
            && self.stderr_count == 0
            && stdout == self.stdout
            && stderr.is_empty();
        if self.failure.is_some()
            || t.binding.as_ref() != Some(&b.positive_launch.binding)
            || t.process_id != self.process_id
            || self.process_id.is_none()
            || t.reason != StopReason::ProcessExited
            || t.exit_code != Some(0)
            || t.signal.is_some()
            || !o.complete_received_stream
            || !o.terminal_mirror_matches
            || !t.output.capture_complete
            || t.output.discarded_bytes != 0
            || stream.input_bytes != 0
            || stream.input_closed
            || t.descendant_quiescence_verified
            || t.workspace_reconciled
            || self
                .client
                .as_ref()
                .and_then(RunnerClient::directory_identity)
                .is_none_or(|d| {
                    d.device != b.positive_request.device
                        || d.inode != b.positive_request.repository_inode
                })
        {
            return Ok(o);
        }
        let pair =
            CanaryPairExpectations::new(b.positive_request.clone(), b.restricted_request.clone())
                .map_err(|_| invalid())?;
        let mut collector = pair.collector(CanaryRunStage::PositiveControl);
        if collector.push_stdout(&self.stdout).is_err() {
            return Ok(o);
        }
        let collected = collector.finish(CanaryTerminalClaims {
            exit_code: t.exit_code,
            signal: t.signal,
            stdout_eof: stream.complete,
            stderr_eof: stream.complete,
            timed_out: false,
            stopped: false,
            output_truncated: !t.output.capture_complete || t.output.discarded_bytes != 0,
        });
        if let Ok(collected) = collected {
            if pair.validate_positive_control(&collected).is_ok() {
                o.positive_matrix_observed = true;
                o.accepted_stdout_line = Some(
                    String::from_utf8(collected.transcript_bytes().to_vec())
                        .map_err(|_| invalid())?,
                );
            }
        }
        Ok(o)
    }
    fn accept_saved(
        &mut self,
        store: &Store,
        reserved: &ExperimentReservationHistory,
        record: &ExperimentPositiveControlRecord,
    ) -> Result<bool> {
        if let Some(saved) = read_history(store, reserved)? {
            if saved.record == *record {
                self.committed = Some(saved);
                self.pending = None;
                return Ok(true);
            }
            if self.committed.as_ref() != Some(&saved) {
                return Err(invalid());
            }
        } else if self.committed.is_some() {
            return Err(invalid());
        }
        Ok(false)
    }
    fn flush<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
        intent: &execution_intent::ExecutionIntentState,
    ) -> Result<()> {
        #[cfg(test)]
        let _diagnostic = tests::diagnostic_span("flush", false);
        let record = self.pending.as_ref().ok_or_else(invalid)?.clone();
        {
            let _gate = owner.store.dispatch_guard().map_err(storage)?;
            let (reserved, _) = owner
                .permit
                .validate_workspace_owner(owner.store, &owner.session)?;
            if self.accept_saved(owner.store, &reserved, &record)? {
                return Ok(());
            }
        }
        if record.revision == 1 {
            self.verify_physical(owner, config, intent, false)?;
        }
        let gate = owner.store.dispatch_guard().map_err(storage)?;
        let (reserved, execution) = owner
            .permit
            .validate_workspace_owner(owner.store, &owner.session)?;
        if self.accept_saved(owner.store, &reserved, &record)? {
            return Ok(());
        }
        let original = authenticate_source(owner.store, &reserved, &record)?;
        if self.source.as_ref() != Some(&original) {
            return Err(invalid());
        }
        if record.revision == 1 || record.phase == ExperimentPositiveControlPhase::Observed {
            // The completed budget is not rearmed for a final retry: success is
            // an immutable observation, but current source heads/Stop still gate
            // any first publication. Exact committed ACKs were handled above.
            if intent.control_source(owner)? != original {
                return Err(invalid());
            }
            config.execution_source(owner)?;
            if owner.stop.is_cancelled() {
                return Err(invalid());
            }
            if record.revision == 1 {
                self.budget.remaining(&owner.stop).map_err(|_| invalid())?;
            }
        }
        validate_record(&record, &original)?;
        let id = record.binding.identity.experiment_id;
        let mut guards = vec![
            execution,
            ProjectionGuard {
                key: execution_intent::key(id),
                expected_revision: original.record.revision,
            },
        ];
        let updates = if record.revision == 1 {
            vec![ProjectionUpdate {
                key: index_key(id),
                expected_revision: 0,
                value: value(&record.binding)?,
            }]
        } else {
            guards.push(ProjectionGuard {
                key: index_key(id),
                expected_revision: 1,
            });
            vec![]
        };
        if record.revision == 1 || record.phase == ExperimentPositiveControlPhase::Observed {
            guards.push(ProjectionGuard {
                key: super::super::key(id),
                expected_revision: owner
                    .committed
                    .as_ref()
                    .ok_or_else(invalid)?
                    .record
                    .revision,
            });
            guards.push(ProjectionGuard {
                key: configuration::configuration_key(id),
                expected_revision: config.record().ok_or_else(invalid)?.record.revision,
            });
        }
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
        let saved = read_history(owner.store, &reserved)?.ok_or_else(invalid)?;
        if saved.record != record {
            return Err(invalid());
        }
        self.committed = Some(saved);
        self.pending = None;
        Ok(())
    }
}

/// Any evidence in this namespace fences the earlier before-launch mutation,
/// including partial/corrupt evidence. This is not an authority constructor.
pub(super) fn fence_exists(store: &Store, id: Uuid) -> Result<bool> {
    let public = store.load_projection(&key(id)).map_err(storage)?.is_some()
        || store
            .load_projection(&index_key(id))
            .map_err(storage)?
            .is_some()
        || !store
            .command_ids_with_prefix(&format!("experiment-positive-control:{id}:"), 1)
            .map_err(storage)?
            .is_empty()
        || !store.replay(&domain(id), 0, 1).map_err(storage)?.is_empty();
    if public {
        return Ok(true);
    }
    for revision in 1..=MAX_REVISION {
        if store
            .read_native_experiment_positive_control_original(id, revision)
            .map_err(storage)?
            .is_some()
        {
            return Ok(true);
        }
    }
    Ok(false)
}
fn authenticate_source(
    store: &Store,
    reserved: &ExperimentReservationHistory,
    record: &ExperimentPositiveControlRecord,
) -> Result<ExperimentExecutionIntentHistory> {
    authenticate_source_in(store, reserved, record, None)
}
fn authenticate_source_in(
    store: &Store,
    reserved: &ExperimentReservationHistory,
    record: &ExperimentPositiveControlRecord,
    intent: Option<&ExperimentExecutionIntentHistory>,
) -> Result<ExperimentExecutionIntentHistory> {
    let source = match intent {
        Some(source) => source.clone(),
        None => execution_intent::read_history(store, reserved)?.ok_or_else(invalid)?,
    };
    if source.record.revision != 1
        || source.record.phase != ExperimentExecutionIntentPhase::Intent
        || source.record.stop_requested
        || receipt(&source)? != record.binding.intent_source
        || source.record.binding.context.identity != record.binding.identity
        || source.record.binding.positive_launch_sha256 != record.binding.positive_launch_sha256
        || source.record.binding.authority_digest != record.binding.authority_digest
        || record.binding.request.expected_intent_digest != hash(&source.record)?
    {
        return Err(invalid());
    }
    Ok(source)
}
pub(super) fn read_history(
    store: &Store,
    reserved: &ExperimentReservationHistory,
) -> Result<Option<ExperimentPositiveControlHistory>> {
    read_history_in(store, reserved, None)
}
pub(super) fn read_live_history(
    store: &Store,
    reserved: &ExperimentReservationHistory,
    intent: &ExperimentExecutionIntentHistory,
) -> Result<Option<ExperimentPositiveControlHistory>> {
    read_history_in(store, reserved, Some(intent))
}
fn read_history_in(
    store: &Store,
    reserved: &ExperimentReservationHistory,
    intent: Option<&ExperimentExecutionIntentHistory>,
) -> Result<Option<ExperimentPositiveControlHistory>> {
    let id = reserved.record.identity.experiment_id;
    let commands = store
        .command_ids_with_prefix(&format!("experiment-positive-control:{id}:"), 3)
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
                .read_native_experiment_positive_control_original(id, revision)
                .map_err(storage)?
                .is_some()
            {
                return Err(invalid());
            }
        }
        return Ok(None);
    };
    let record: ExperimentPositiveControlRecord =
        serde_json::from_value(projection.value).map_err(|_| invalid())?;
    if record.revision == 0 || record.revision > MAX_REVISION {
        return Err(invalid());
    }
    let source = authenticate_source_in(store, reserved, &record, intent)?;
    validate_record(&record, &source)?;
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
    let mut previous: Option<ExperimentPositiveControlRecord> = None;
    let mut history = None;
    let mut sequence = source.event_sequence;
    for revision in 1..=record.revision {
        let evidence = store
            .read_native_experiment_positive_control_original(id, revision)
            .map_err(storage)?
            .ok_or_else(invalid)?;
        let item: ExperimentPositiveControlRecord =
            serde_json::from_value(evidence.projection).map_err(|_| invalid())?;
        validate_record(&item, &source)?;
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
        history = Some(ExperimentPositiveControlHistory {
            record: item,
            command_id: command(id, revision),
            event_id: evidence.events[0].id.clone(),
            event_sequence: sequence,
        });
    }
    for revision in record.revision + 1..=MAX_REVISION {
        if store
            .read_native_experiment_positive_control_original(id, revision)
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
// The full first index binding contains the same identity/intent source.
// These are logical journal links, not physical reachability or release proof.
fn record_inventory(record: &ExperimentPositiveControlRecord) -> CommitInventory {
    let identity = &record.binding.identity;
    let id = identity.experiment_id;
    let mut inventory = super::super::identity_inventory(identity);
    for attribution in [&mut inventory.primary, &mut inventory.command]
        .into_iter()
        .chain(inventory.events.iter_mut())
    {
        attribution.resources.push(InventoryResource {
            kind: InventoryResourceKind::ManagedResource,
            identity: execution_intent::key(id),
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
fn validate_record(
    record: &ExperimentPositiveControlRecord,
    source: &ExperimentExecutionIntentHistory,
) -> Result<()> {
    use ExperimentPositiveControlPhase::*;
    let b = &record.binding;
    if record.revision == 0
        || record.revision > MAX_REVISION
        || !record.native_effects_may_have_started
        || record.execution_available
        || record.qualification_advanced
        || record.resources_released
        || b.identity != source.record.binding.context.identity
        || b.request.command_id.is_nil()
        || b.request.expected_intent_revision != 1
        || b.measurement_observed_at_ms == 0
        || !hash_valid(&b.observer_source_sha256)
        || b.binding_digest != binding_hash(b)?
        || match record.phase {
            LaunchClaimed => {
                record.revision != 1
                    || record.spawn_attempted.is_some()
                    || record.stop_requested
                    || record.failure.is_some()
                    || record.observation.is_some()
            }
            Observed => {
                record.revision != 2
                    || record.spawn_attempted != Some(true)
                    || record.stop_requested
                    || record.failure.is_some()
                    || record
                        .observation
                        .as_ref()
                        .is_none_or(|o| !o.positive_matrix_observed || !o.postrun_seals_observed)
            }
            StoppedBeforeLaunch => {
                record.revision != 2
                    || record.spawn_attempted != Some(false)
                    || !record.stop_requested
                    || record.failure.is_none()
                    || record.observation.is_some()
            }
            ReconciliationRequired => {
                record.revision != 2
                    || record.spawn_attempted != Some(true)
                    || !record.stop_requested
                    || record.failure.is_none()
                    || record.observation.is_none()
            }
        }
    {
        return Err(invalid());
    }
    if let Some(o) = &record.observation {
        if o.runner_binding != source.record.binding.positive_launch.binding
            || !hash_valid(&o.stdout_received_sha256)
            || !hash_valid(&o.stderr_received_sha256)
            || !o.collector_provenance_unverified
            || o.descendant_quiescence_verified
            || o.workspace_reconciled
            || o.helper_eof_and_exit_validated != o.terminal_received
            || o.accepted_stdout_line
                .as_ref()
                .is_some_and(|s| s.len() > STDOUT_CAP)
        {
            return Err(invalid());
        }
        if o.positive_matrix_observed {
            let raw = o.accepted_stdout_line.as_ref().ok_or_else(invalid)?;
            let stream = o.stream.as_ref().ok_or_else(invalid)?;
            if !o.complete_received_stream
                || !o.terminal_received
                || !o.terminal_mirror_matches
                || o.terminal_reason != Some(StopReason::ProcessExited)
                || o.exit_code != Some(0)
                || o.signal.is_some()
                || o.terminal_discarded_bytes != Some(0)
                || o.terminal_capture_complete != Some(true)
                || o.process_id.is_none()
                || o.directory_identity.as_ref().is_none_or(|d| {
                    d.device != source.record.binding.positive_request.device
                        || d.inode != source.record.binding.positive_request.repository_inode
                })
                || !stream.complete
                || stream.input_bytes != 0
                || stream.input_closed
                || stream.last_sequence != o.last_output_sequence
                || stream.stdout_bytes != raw.len() as u64
                || stream.stderr_bytes != 0
                || o.stderr_received_bytes != 0
                || o.stdout_received_bytes != raw.len() as u64
                || o.stdout_received_sha256 != bytes_hash(raw.as_bytes())
                || o.stderr_received_sha256 != bytes_hash(&[])
            {
                return Err(invalid());
            }
            let b = &source.record.binding;
            let pair = CanaryPairExpectations::new(
                b.positive_request.clone(),
                b.restricted_request.clone(),
            )
            .map_err(|_| invalid())?;
            let mut c = pair.collector(CanaryRunStage::PositiveControl);
            c.push_stdout(raw.as_bytes()).map_err(|_| invalid())?;
            let collected = c
                .finish(CanaryTerminalClaims {
                    exit_code: Some(0),
                    signal: None,
                    stdout_eof: true,
                    stderr_eof: true,
                    timed_out: false,
                    stopped: false,
                    output_truncated: false,
                })
                .map_err(|_| invalid())?;
            pair.validate_positive_control(&collected)
                .map_err(|_| invalid())?;
        } else if o.accepted_stdout_line.is_some() || o.postrun_seals_observed {
            return Err(invalid());
        }
    }
    if serde_json::to_vec(record).map_err(persistence)?.len() > MAX_RECORD_BYTES {
        return Err(invalid());
    }
    Ok(())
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
fn binding_hash(binding: &ExperimentPositiveControlBinding) -> Result<String> {
    let mut copy = binding.clone();
    copy.binding_digest.clear();
    hash(&("experimentPositiveControlBindingV1", copy))
}
fn hash(value: &impl Serialize) -> Result<String> {
    Ok(bytes_hash(&serde_json::to_vec(value).map_err(persistence)?))
}
fn bytes_hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub(super) fn key(id: Uuid) -> String {
    format!("qualification.experiment.positive-control.v1.{id}")
}
fn index_key(id: Uuid) -> String {
    format!("qualification.experiment.positive-control-index.v1.{id}")
}
fn command(id: Uuid, revision: u64) -> String {
    format!("experiment-positive-control:{id}:{revision}")
}
fn domain(id: Uuid) -> String {
    format!("application:qualification-experiment-positive-control:{id}")
}
fn event(record: &ExperimentPositiveControlRecord) -> Result<NewEvent> {
    Ok(NewEvent::new(
        domain(record.binding.identity.experiment_id),
        "experimentPositiveControlObserved",
        value(record)?,
    ))
}
fn invalid() -> Error {
    Error::Permission("Original experiment positive control is unavailable".into())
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
            "Injected positive-control receipt failure".into(),
        ))
    } else {
        Ok(())
    }
}
#[cfg(test)]
#[path = "experiment_positive_control_tests.rs"]
mod tests;
