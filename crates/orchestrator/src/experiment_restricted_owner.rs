// Live private implementation of the whole-sequence claim. No live persistence
// between spawn and final native terminal/drain, so pending writes never starve
// the runner heartbeat or authorize a second input attempt.

pub(super) struct RestrictedCanaryState {
    request: ExperimentRestrictedCanaryRequest,
    source: Option<ExperimentExecutionIntentHistory>,
    positive: Option<ExperimentPositiveControlHistory>,
    pending: Option<ExperimentRestrictedCanaryRecord>,
    committed: Option<ExperimentRestrictedCanaryHistory>,
    budget: Budget,
    client: Option<RunnerClient>,
    input: Option<FixedStream>,
    spawn_attempted: bool,
    failure: Option<ExperimentRestrictedCanaryFailure>,
    drain_deadline: Option<Instant>,
    cancel_attempted: bool,
    stdout_hash: Sha256,
    stderr_hash: Sha256,
    stdout_count: u64,
    stderr_count: u64,
    mirror_stdout: Vec<u8>,
    mirror_stderr: Vec<u8>,
    last_sequence: u64,
    input_event_bytes: u64,
    input_event_count: usize,
    closed_event_count: usize,
    process_id: Option<u32>,
    terminal: Option<TerminalObservation>,
    finished: bool,
}
impl RestrictedCanaryState {
    pub(super) fn new(
        request: &ExperimentRestrictedCanaryRequest,
        stop: &VolumeCancellation,
    ) -> Result<Self> {
        if request.command_id.is_nil()
            || request.expected_intent_revision != 1
            || request.expected_positive_revision != 2
            || !hash_valid(&request.expected_intent_digest)
            || !hash_valid(&request.expected_positive_digest)
        {
            return Err(invalid());
        }
        Ok(Self {
            request: request.clone(),
            source: None,
            positive: None,
            pending: None,
            committed: None,
            budget: Budget::for_duration(stop, control_budget()).map_err(|_| invalid())?,
            client: None,
            input: None,
            spawn_attempted: false,
            failure: None,
            drain_deadline: None,
            cancel_attempted: false,
            stdout_hash: Sha256::new(),
            stderr_hash: Sha256::new(),
            stdout_count: 0,
            stderr_count: 0,
            mirror_stdout: Vec::new(),
            mirror_stderr: Vec::new(),
            last_sequence: 0,
            input_event_bytes: 0,
            input_event_count: 0,
            closed_event_count: 0,
            process_id: None,
            terminal: None,
            finished: false,
        })
    }
    pub(super) fn record(&self) -> Option<&ExperimentRestrictedCanaryHistory> {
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
        positive: &positive_control::PositiveControlState,
        request: &ExperimentRestrictedCanaryRequest,
    ) -> Result<&ExperimentRestrictedCanaryHistory> {
        if request != &self.request {
            return Err(invalid());
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.request_inner(owner, config, intent, positive)
        }))
        .unwrap_or_else(|_| Err(invalid()));
        if result
            .as_ref()
            .is_err_and(|e| !matches!(e, Error::Persistence(_)))
        {
            self.fence(owner, ExperimentRestrictedCanaryFailure::PhysicalChanged);
        }
        result?;
        self.committed.as_ref().ok_or_else(invalid)
    }
    fn request_inner<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
        intent: &execution_intent::ExecutionIntentState,
        positive: &positive_control::PositiveControlState,
    ) -> Result<()> {
        if self.pending.is_some() {
            return self.flush(owner, config, intent, positive);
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
        let (source, control) = {
            let _gate = owner.store.dispatch_guard().map_err(storage)?;
            let (reserved, _) = owner
                .permit
                .validate_workspace_owner(owner.store, &owner.session)?;
            if read_history(owner.store, &reserved)?.is_some() {
                return Err(invalid());
            }
            let source = intent.control_source(owner)?;
            let control = positive.restricted_source(owner, intent)?;
            if source.record.revision != self.request.expected_intent_revision
                || hash(&source.record)? != self.request.expected_intent_digest
                || control.record.revision != self.request.expected_positive_revision
                || hash(&control.record)? != self.request.expected_positive_digest
                || [
                    source.record.binding.context.request.command_id,
                    control.record.binding.request.command_id,
                    reserved.record.identity.command_id,
                ]
                .contains(&self.request.command_id)
            {
                return Err(invalid());
            }
            config.execution_source(owner)?;
            (source, control)
        };
        self.source = Some(source.clone());
        self.positive = Some(control.clone());
        self.input = Some(FixedStream::new(&source.record.binding)?);
        let measured_at = self.verify_physical(owner, config, intent, true)?;
        let mut binding = ExperimentRestrictedCanaryBinding {
            identity: source.record.binding.context.identity.clone(),
            request: self.request.clone(),
            intent_source: receipt(&source)?,
            positive_source: positive_receipt(&control)?,
            input_chunks: stream::chunks(&source.record.binding.frames)?,
            frame_lengths: source
                .record
                .binding
                .frames
                .iter()
                .map(|f| f.bytes.len())
                .collect(),
            frame_sha256: source
                .record
                .binding
                .frames
                .iter()
                .map(|f| f.sha256.clone())
                .collect(),
            ordered_eof_claimed: true,
            restricted_launch_sha256: source.record.binding.restricted_launch_sha256.clone(),
            authority_digest: source.record.binding.authority_digest.clone(),
            measurement_observed_at_ms: measured_at,
            observer_source_sha256: hash(&(
                bytes_hash(include_bytes!("experiment_restricted_canary.rs")),
                bytes_hash(include_bytes!("experiment_restricted_owner.rs")),
            ))?,
            stream_source_sha256: bytes_hash(include_bytes!("experiment_restricted_stream.rs")),
            binding_digest: String::new(),
        };
        binding.binding_digest = binding_hash(&binding)?;
        self.pending = Some(ExperimentRestrictedCanaryRecord {
            revision: 1,
            phase: ExperimentRestrictedCanaryPhase::SequenceClaimed,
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
        self.flush(owner, config, intent, positive)
    }
    pub(super) fn advance<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
        intent: &execution_intent::ExecutionIntentState,
        positive: &positive_control::PositiveControlState,
    ) -> Result<Option<&ExperimentRestrictedCanaryHistory>> {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.advance_inner(owner, config, intent, positive)
        }));
        let result = match result {
            Ok(v) => v,
            Err(_) => {
                self.fence(owner, ExperimentRestrictedCanaryFailure::Interrupted);
                Err(invalid())
            }
        };
        if result
            .as_ref()
            .is_err_and(|e| self.spawn_attempted || !matches!(e, Error::Persistence(_)))
            && !self.finished
        {
            self.fence(owner, ExperimentRestrictedCanaryFailure::AuthorityLost);
            if self.spawn_attempted {
                self.poll_stopping(owner);
            }
        }
        result?;
        Ok(self.committed.as_ref())
    }
    fn advance_inner<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
        intent: &execution_intent::ExecutionIntentState,
        positive: &positive_control::PositiveControlState,
    ) -> Result<()> {
        if self.pending.is_some() {
            return self.flush(owner, config, intent, positive);
        }
        if self.finished {
            return Ok(());
        }
        if self.committed.is_none() {
            return Err(invalid());
        }
        if !self.spawn_attempted {
            if owner.stop.is_cancelled() || self.budget.remaining(&owner.stop).is_err() {
                self.fence(owner, ExperimentRestrictedCanaryFailure::Stopped);
                return self.finish(owner, config, intent, positive);
            }
            if self.verify_physical(owner, config, intent, true).is_err() {
                self.fence(owner, ExperimentRestrictedCanaryFailure::PhysicalChanged);
                return self.finish(owner, config, intent, positive);
            }
            #[cfg(test)]
            tests::before_anchor();
            let anchor = intent.control_anchor()?;
            let fd = match anchor.repository_fd(&owner.stop) {
                Ok(fd) => fd,
                Err(_) => {
                    self.fence(owner, ExperimentRestrictedCanaryFailure::PhysicalChanged);
                    return self.finish(owner, config, intent, positive);
                }
            };
            #[cfg(test)]
            let gate_diagnostic = tests::diagnostic_span("dispatchGate", false);
            let gate = owner.store.dispatch_guard().map_err(storage)?;
            #[cfg(test)]
            drop(gate_diagnostic);
            if let Err(e) = self.current_live(owner, config, intent, positive, &gate) {
                drop(gate);
                self.fence(owner, ExperimentRestrictedCanaryFailure::AuthorityLost);
                return Err(e);
            }
            let b = &self.source.as_ref().ok_or_else(invalid)?.record.binding;
            let launch: RunnerLaunch =
                serde_json::from_str(&b.restricted_launch_bytes).map_err(|_| invalid())?;
            if [&b.measurement.runtime, &b.measurement.helper]
                .into_iter()
                .any(|f| codeswitch_providers::qualification::verify_file_identity(f).is_err())
            {
                drop(gate);
                self.fence(owner, ExperimentRestrictedCanaryFailure::PhysicalChanged);
                return self.finish(owner, config, intent, positive);
            }
            if self.budget.remaining(&owner.stop).is_err() {
                drop(gate);
                self.fence(owner, ExperimentRestrictedCanaryFailure::Stopped);
                return self.finish(owner, config, intent, positive);
            }
            self.spawn_attempted = true;
            let launched = {
                #[cfg(test)]
                let _diagnostic = tests::diagnostic_span("launch", true);
                RunnerClient::launch_anchored(&b.measurement.helper.path, launch, fd)
            };
            #[cfg(test)]
            tests::diagnostic_client_result("launch", &launched);
            match launched {
                Ok(client) => self.client = Some(client),
                Err(_) => self.fence(owner, ExperimentRestrictedCanaryFailure::LaunchFailed),
            }
            drop(gate);
            if self.client.is_none() {
                return self.finish(owner, config, intent, positive);
            }
            return Ok(());
        }
        if self.failure.is_none() {
            if owner.stop.is_cancelled() {
                self.fence(owner, ExperimentRestrictedCanaryFailure::Stopped);
            } else if self.budget.remaining(&owner.stop).is_err() {
                self.fence(owner, ExperimentRestrictedCanaryFailure::Deadline);
            }
        }
        if self.failure.is_none() {
            #[cfg(test)]
            let gate_diagnostic = tests::diagnostic_span("dispatchGate", false);
            let gate = owner.store.dispatch_guard().map_err(storage)?;
            #[cfg(test)]
            drop(gate_diagnostic);
            if self
                .current_live(owner, config, intent, positive, &gate)
                .is_err()
            {
                drop(gate);
                self.fence(owner, ExperimentRestrictedCanaryFailure::AuthorityLost);
            } else {
                // One actual effect per advance, latched before the transport
                // call. Otherwise poll, including the client's current heartbeat.
                let effect = if self.process_id.is_some() {
                    self.input.as_mut().ok_or_else(invalid)?.next_effect()
                } else {
                    Ok(None)
                };
                match effect {
                    Ok(Some(effect)) => self.apply_effect(owner, effect),
                    Ok(None) => {
                        let event = {
                            #[cfg(test)]
                            let _diagnostic = tests::diagnostic_span("activePoll", true);
                            self.client.as_mut().ok_or_else(invalid)?.poll(POLL)
                        };
                        #[cfg(test)]
                        tests::diagnostic_client_result("activePoll", &event);
                        self.observe(owner, event);
                    }
                    Err(_) => self.fence(owner, ExperimentRestrictedCanaryFailure::OutputRejected),
                }
                drop(gate);
            }
        }
        if self.failure.is_some() && self.terminal.is_none() {
            self.poll_stopping(owner);
        }
        if self.terminal.is_some()
            || self.client.is_none()
            || self.drain_deadline.is_some_and(|at| Instant::now() >= at)
        {
            self.finish(owner, config, intent, positive)?;
        }
        Ok(())
    }
    fn apply_effect<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        effect: Effect,
    ) {
        // The operation is already privately latched. Stop racing that latch
        // can suppress the call, but never make the operation eligible again.
        if self.budget.remaining(&owner.stop).is_err() {
            self.fence(owner, ExperimentRestrictedCanaryFailure::Stopped);
            return;
        }
        let Some(client) = self.client.as_mut() else {
            self.fence(owner, ExperimentRestrictedCanaryFailure::TransportFailed);
            return;
        };
        let result = match effect {
            Effect::Write { chunk, bytes } => {
                let written = {
                    #[cfg(test)]
                    let _diagnostic = tests::diagnostic_span("writeInput", true);
                    client.write_input(&bytes)
                };
                #[cfg(test)]
                tests::diagnostic_client_result("writeInput", &written);
                written.map_err(|_| invalid()).and_then(|seq| {
                    let sent = self.input.as_mut().ok_or_else(invalid)?.sent(chunk, seq);
                    #[cfg(test)]
                    tests::diagnostic_local_result("writeReceipt", &sent);
                    sent
                })
            }
            Effect::Close => {
                let closed = {
                    #[cfg(test)]
                    let _diagnostic = tests::diagnostic_span("closeInput", true);
                    client.close_input()
                };
                #[cfg(test)]
                tests::diagnostic_client_result("closeInput", &closed);
                closed.map_err(|_| invalid()).and_then(|seq| {
                    let sent = self.input.as_mut().ok_or_else(invalid)?.close_sent(seq);
                    #[cfg(test)]
                    tests::diagnostic_local_result("closeReceipt", &sent);
                    sent
                })
            }
        };
        if result.is_err() {
            self.fence(owner, ExperimentRestrictedCanaryFailure::TransportFailed);
        }
    }
    fn fence<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        reason: ExperimentRestrictedCanaryFailure,
    ) {
        self.failure.get_or_insert(reason);
        owner.stop.cancel();
        if let Some(input) = self.input.as_mut() {
            input.poison();
        }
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
                    .get_or_insert(ExperimentRestrictedCanaryFailure::TransportFailed);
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
    fn sequence<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        sequence: u64,
    ) {
        if sequence != self.last_sequence.saturating_add(1) {
            self.fence(owner, ExperimentRestrictedCanaryFailure::InvalidTerminal);
        }
        self.last_sequence = sequence;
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
                    self.fence(owner, ExperimentRestrictedCanaryFailure::InvalidTerminal);
                }
            }
            Ok(ClientPoll::Output {
                sequence,
                stream,
                bytes,
            }) => {
                self.sequence(owner, sequence);
                let keep = bytes.len().min(
                    MIRROR_CAP.saturating_sub(self.mirror_stdout.len() + self.mirror_stderr.len()),
                );
                match stream {
                    OutputStream::Stdout => {
                        self.stdout_hash.update(&bytes);
                        self.stdout_count = self.stdout_count.saturating_add(bytes.len() as u64);
                        self.mirror_stdout.extend_from_slice(&bytes[..keep]);
                        if self.failure.is_none()
                            && self
                                .input
                                .as_mut()
                                .is_none_or(|s| s.stdout(&bytes).is_err())
                        {
                            self.fence(owner, ExperimentRestrictedCanaryFailure::OutputRejected);
                        }
                    }
                    OutputStream::Stderr => {
                        self.stderr_hash.update(&bytes);
                        self.stderr_count = self.stderr_count.saturating_add(bytes.len() as u64);
                        self.mirror_stderr.extend_from_slice(&bytes[..keep]);
                        self.fence(owner, ExperimentRestrictedCanaryFailure::OutputRejected);
                    }
                }
                if self.stdout_count.saturating_add(self.stderr_count) > AGGREGATE_CAP {
                    self.fence(owner, ExperimentRestrictedCanaryFailure::OutputLimit);
                }
            }
            Ok(ClientPoll::InputWritten {
                sequence,
                control_sequence,
                byte_count,
            }) => {
                self.sequence(owner, sequence);
                self.input_event_bytes = self.input_event_bytes.saturating_add(byte_count as u64);
                self.input_event_count = self.input_event_count.saturating_add(1);
                // Receipts arriving during cancellation are still retained. The
                // parser is fenced, so they cannot enable any further input.
                if self.input.as_mut().is_none_or(|s| {
                    s.written(sequence, control_sequence, byte_count as u64)
                        .is_err()
                }) {
                    self.fence(owner, ExperimentRestrictedCanaryFailure::UnexpectedInput);
                }
            }
            Ok(ClientPoll::InputClosed {
                sequence,
                control_sequence,
            }) => {
                self.sequence(owner, sequence);
                self.closed_event_count = self.closed_event_count.saturating_add(1);
                if self
                    .input
                    .as_mut()
                    .is_none_or(|s| s.closed(sequence, control_sequence).is_err())
                {
                    self.fence(owner, ExperimentRestrictedCanaryFailure::UnexpectedInput);
                }
            }
            Ok(ClientPoll::Terminal(t)) => self.terminal = Some(*t),
            Err(_) => {
                self.fence(owner, ExperimentRestrictedCanaryFailure::TransportFailed);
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
            for f in [&b.measurement.runtime, &b.measurement.helper] {
                self.budget.remaining(&owner.stop).map_err(|_| invalid())?;
                codeswitch_providers::qualification::verify_file_identity(f)
                    .map_err(|_| invalid())?;
            }
            b.measurement.observed_at_ms
        };
        #[cfg(test)]
        tests::after_measurements();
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
    fn current_live<P: Platform>(
        &self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
        intent: &execution_intent::ExecutionIntentState,
        positive: &positive_control::PositiveControlState,
        gate: &DispatchGuard<'_>,
    ) -> Result<()> {
        #[cfg(test)]
        let _diagnostic = tests::diagnostic_span("currentLive", false);
        self.budget.remaining(&owner.stop).map_err(|_| invalid())?;
        let scope = owner.store.evidence_read_budget(gate).map_err(storage)?;
        let (reserved, _) = {
            #[cfg(test)]
            let _diagnostic = tests::diagnostic_span("sourcePermit", false);
            owner
                .permit
                .validate_workspace_owner(owner.store, &owner.session)?
        };
        // Each current/protected history is authenticated once in dependency
        // order. These stack values never survive a transport boundary.
        let workspace = {
            #[cfg(test)]
            let _diagnostic = tests::diagnostic_span("sourceWorkspace", false);
            super::super::read_history(owner.store, &reserved)?.ok_or_else(invalid)?
        };
        let configuration = {
            #[cfg(test)]
            let _diagnostic = tests::diagnostic_span("sourceConfig", false);
            let configuration =
                configuration::read_live_configuration(owner.store, &reserved, &workspace)?
                    .ok_or_else(invalid)?;
            config.check_live_source(owner, &configuration, &workspace)?;
            configuration
        };
        let source = {
            #[cfg(test)]
            let _diagnostic = tests::diagnostic_span("sourceIntent", false);
            let source = execution_intent::read_live_history(
                owner.store,
                &reserved,
                &workspace,
                &configuration,
            )?
            .ok_or_else(invalid)?;
            intent.check_live_source(&source)?;
            source
        };
        let control = {
            #[cfg(test)]
            let _diagnostic = tests::diagnostic_span("sourcePositive", false);
            let control = positive_control::read_live_history(owner.store, &reserved, &source)?
                .ok_or_else(invalid)?;
            positive.check_live_source(&control, &source)?;
            control
        };
        let selected = {
            #[cfg(test)]
            let _diagnostic = tests::diagnostic_span("sourceRestricted", false);
            read_history_in(owner.store, &reserved, Some((&source, &control)))?
        };
        if Some(&source) != self.source.as_ref()
            || Some(&control) != self.positive.as_ref()
            || selected != self.committed
            || configuration.record.binding != source.record.binding.configuration
        {
            return Err(invalid());
        }
        #[cfg(test)]
        tests::after_live_read();
        // Includes raw/second-connection writes; a mixed source cut cannot be
        // used even when each individual original is authentic.
        scope.check_unchanged().map_err(storage)?;
        drop(scope);
        self.budget.remaining(&owner.stop).map_err(|_| invalid())?;
        Ok(())
    }
    fn finish<P: Platform>(
        &mut self,
        owner: &ExperimentWorkspaceOwner<'_, NativeBackend<P>>,
        config: &configuration::ConfigurationState,
        intent: &execution_intent::ExecutionIntentState,
        positive: &positive_control::PositiveControlState,
    ) -> Result<()> {
        if self.pending.is_some() {
            return self.flush(owner, config, intent, positive);
        }
        #[cfg(test)]
        tests::before_finish();
        let mut observation = self.observation()?;
        if self.spawn_attempted && self.failure.is_none() {
            if !observation.restricted_matrix_reported {
                self.fence(owner, ExperimentRestrictedCanaryFailure::InvalidTerminal);
            } else {
                let observed = config
                    .observe_after_runtime(owner, &self.budget)
                    .map_err(|_| invalid())
                    .and_then(|o| {
                        intent
                            .control_anchor()?
                            .verify_pristine(&owner.stop)
                            .map_err(|_| invalid())?;
                        let b = &self.source.as_ref().ok_or_else(invalid)?.record.binding;
                        for f in [&b.measurement.runtime, &b.measurement.helper] {
                            self.budget.remaining(&owner.stop).map_err(|_| invalid())?;
                            codeswitch_providers::qualification::verify_file_identity(f)
                                .map_err(|_| invalid())?;
                        }
                        self.budget.remaining(&owner.stop).map_err(|_| invalid())?;
                        Ok(o)
                    });
                match observed {
                    Ok(o) => {
                        observation.runtime_configuration = Some(o);
                        observation.postrun_seals_observed = true;
                    }
                    Err(_) => self.fence(owner, ExperimentRestrictedCanaryFailure::PhysicalChanged),
                }
            }
        }
        let mut record = self.committed.as_ref().ok_or_else(invalid)?.record.clone();
        record.revision = 2;
        record.spawn_attempted = Some(self.spawn_attempted);
        record.stop_requested = owner.stop.is_cancelled();
        record.failure = self.failure;
        record.observation = self.spawn_attempted.then_some(observation);
        record.phase = if !self.spawn_attempted {
            ExperimentRestrictedCanaryPhase::StoppedBeforeLaunch
        } else if self.failure.is_none() {
            ExperimentRestrictedCanaryPhase::Observed
        } else {
            ExperimentRestrictedCanaryPhase::ReconciliationRequired
        };
        self.pending = Some(record);
        self.budget.finish();
        self.finished = true;
        self.flush(owner, config, intent, positive)
    }
    fn observation(&mut self) -> Result<ExperimentRestrictedCanaryObservation> {
        let b = &self.source.as_ref().ok_or_else(invalid)?.record.binding;
        let input = self.input.as_mut().ok_or_else(invalid)?;
        let mut o = ExperimentRestrictedCanaryObservation {
            runner_binding: b.restricted_launch.binding.clone(),
            directory_identity: self
                .client
                .as_ref()
                .and_then(RunnerClient::directory_identity)
                .cloned(),
            process_id: self.process_id,
            last_stream_sequence: self.last_sequence,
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
            accepted_stdout_transcript: None,
            initialize_response_bytes: input.initialize_end(),
            input_attempted_chunks: input.attempted(),
            input_written_events: self.input_event_count,
            input_written_bytes: self.input_event_bytes,
            input_closed_events: self.closed_event_count,
            input_receipts: input.receipts().to_vec(),
            eof_attempted: input.close_attempted(),
            eof_receipt: input.eof().cloned(),
            restricted_matrix_reported: false,
            reported_canary_stdout_bytes: None,
            reported_canary_stdout_sha256: None,
            reported_command_exit_code: None,
            nested_completion_reported_only: true,
            parser_supplied_stream_truncated: self.stdout_count != input.raw().len() as u64
                || self.stderr_count != 0,
            runtime_configuration: None,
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
        let Some(s) = &t.stream else {
            return Ok(o);
        };
        o.complete_received_stream = s.complete
            && s.last_sequence == self.last_sequence
            && s.stdout_bytes == self.stdout_count
            && s.stderr_bytes == self.stderr_count
            && s.input_bytes == self.input_event_bytes
            && s.input_closed == (self.closed_event_count == 1);
        let stdout = STANDARD
            .decode(&t.output.stdout_base64)
            .map_err(|_| invalid())?;
        let stderr = STANDARD
            .decode(&t.output.stderr_base64)
            .map_err(|_| invalid())?;
        let discarded = self
            .stdout_count
            .saturating_add(self.stderr_count)
            .saturating_sub(MIRROR_CAP as u64);
        o.terminal_mirror_matches = stdout == self.mirror_stdout
            && stderr == self.mirror_stderr
            && t.output.discarded_bytes == discarded
            && t.output.capture_complete == (discarded == 0);
        if self.failure.is_some()
            || !input.complete_inputs()
            || !o.complete_received_stream
            || o.parser_supplied_stream_truncated
            || !o.terminal_mirror_matches
            || t.binding.as_ref() != Some(&b.restricted_launch.binding)
            || t.process_id != self.process_id
            || self.process_id.is_none()
            || t.reason != StopReason::ProcessExited
            || t.exit_code != Some(0)
            || t.signal.is_some()
            || t.descendant_quiescence_verified
            || t.workspace_reconciled
            || self.input_event_count != input.receipts().len()
            || self.closed_event_count != 1
            || o.directory_identity.as_ref().is_none_or(|d| {
                d.device != b.restricted_request.device
                    || d.inode != b.restricted_request.repository_inode
            })
        {
            return Ok(o);
        }
        // output_truncated here describes supplied full Duplex coverage. The
        // independent native mirror capture flag/count above remain unchanged.
        let collected = match input.finish(AppServerTerminalClaims {
            process: CanaryTerminalClaims {
                exit_code: t.exit_code,
                signal: t.signal,
                stdout_eof: s.complete,
                stderr_eof: s.complete,
                timed_out: false,
                stopped: false,
                output_truncated: o.parser_supplied_stream_truncated,
            },
            input_closed: s.input_closed,
        }) {
            Ok(c) => c,
            Err(_) => return Ok(o),
        };
        let pair = pair(b)?;
        let positive = collected_positive(self.positive.as_ref().ok_or_else(invalid)?, &pair)?;
        if pair
            .evaluate(&positive, collected.restricted_reply())
            .is_err()
        {
            return Ok(o);
        }
        o.restricted_matrix_reported = true;
        o.accepted_stdout_transcript =
            Some(String::from_utf8(collected.transcript_bytes().to_vec()).map_err(|_| invalid())?);
        o.reported_canary_stdout_bytes =
            Some(collected.restricted_reply().transcript_bytes().len());
        o.reported_canary_stdout_sha256 =
            Some(bytes_hash(collected.restricted_reply().transcript_bytes()));
        o.reported_command_exit_code = Some(collected.record().command_exit_code);
        Ok(o)
    }
    fn accept_saved(
        &mut self,
        store: &Store,
        reserved: &ExperimentReservationHistory,
        record: &ExperimentRestrictedCanaryRecord,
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
        positive: &positive_control::PositiveControlState,
    ) -> Result<()> {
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
        let (original, original_positive) =
            authenticate_source(owner.store, &reserved, &record, None)?;
        if self.source.as_ref() != Some(&original)
            || self.positive.as_ref() != Some(&original_positive)
        {
            return Err(invalid());
        }
        if record.revision == 1 || record.phase == ExperimentRestrictedCanaryPhase::Observed {
            // The completed budget is not rearmed for a final retry: success is
            // an immutable observation, but current source heads/Stop still gate
            // any first publication. Exact committed ACKs were handled above.
            if intent.control_source(owner)? != original {
                return Err(invalid());
            }
            config.execution_source(owner)?;
            if Some(&positive.restricted_source(owner, intent)?) != self.positive.as_ref() {
                return Err(invalid());
            }
            if owner.stop.is_cancelled() {
                return Err(invalid());
            }
            if record.revision == 1 {
                self.budget.remaining(&owner.stop).map_err(|_| invalid())?;
            }
        }
        validate_record(&record, &original, &original_positive)?;
        let id = record.binding.identity.experiment_id;
        let mut guards = vec![
            execution,
            ProjectionGuard {
                key: execution_intent::key(id),
                expected_revision: original.record.revision,
            },
        ];
        guards.push(ProjectionGuard {
            key: positive_control::key(record.binding.identity.experiment_id),
            expected_revision: 2,
        });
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
        if record.revision == 1 || record.phase == ExperimentRestrictedCanaryPhase::Observed {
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
