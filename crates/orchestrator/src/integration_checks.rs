//! Original-owner local checks of an exact integration candidate. No provider,
//! restored owner, inferred validation, quiescence or implicit writer release.
use super::*;
use crate::{
    execution::{self, CheckExecutionRun, DurableWriterLease, LeaseState},
    native_check_runtime::QualifiedCheckRuntime,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use codeswitch_runner::{
    ClientPoll, RunnerBinding, RunnerClient, RunnerCommand, RunnerIoMode, RunnerLaunch,
    RunnerPolicy, RunnerScope, StopReason, TerminalObservation, PROTOCOL_VERSION,
};
use codeswitch_storage::{BlobRef, ProjectionUpdate};
use codeswitch_workspace::VolumeCancellation;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    os::fd::{AsFd, AsRawFd, FromRawFd},
    time::Duration,
};
#[path = "integration_checks_types.rs"]
mod types;
pub use types::*;
#[path = "integration_checks_census.rs"]
pub(crate) mod census;
#[path = "integration_check_inventory.rs"]
mod inventory;
#[path = "integration_checks_ledger.rs"]
mod ledger;
use ledger::{digest, event, ids, invalid, key, value};

/// Authenticated historical data only. No Deserialize or public constructor; it
/// cannot restore a check owner or authorize another command.
pub(crate) struct AuthenticatedCheckObservation {
    record: IntegrationCheckRecord,
    proof: codeswitch_storage::CommandEvidence,
}
impl AuthenticatedCheckObservation {
    pub(crate) fn record(&self) -> &IntegrationCheckRecord {
        &self.record
    }
    pub(crate) fn proof(&self) -> &codeswitch_storage::CommandEvidence {
        &self.proof
    }
}
/// Read the first immutable Observed revision for the selected result, not a
/// later Finished copy. Missing/tampered discovered history is an error;
/// Reserved/LaunchClaimed/Finished-without-result is pending data only.
pub(crate) fn authenticated_observation(
    store: &Store,
    batch: Uuid,
    index: usize,
) -> Result<Option<AuthenticatedCheckObservation>> {
    // The current owner executes only index zero. No invented later slots.
    if index != 0 {
        return Err(invalid());
    }
    ledger::observation(store, batch, index)
}

/// Only an actual nonnegative exit status establishes an exit outcome. Missing
/// or negative status is uncertain even when the transport reports ProcessExited.
fn observed_outcome(
    reason: StopReason,
    exit_code: Option<i32>,
    signal: Option<i32>,
) -> CheckCommandOutcome {
    if reason != StopReason::ProcessExited || signal.is_some() {
        return CheckCommandOutcome::Interrupted;
    }
    match exit_code {
        Some(0) => CheckCommandOutcome::ExitZero,
        Some(code) if code > 0 => CheckCommandOutcome::ExitNonzero,
        _ => CheckCommandOutcome::Unknown,
    }
}

#[cfg(test)]
mod outcome_tests {
    use super::*;
    #[test]
    fn missing_or_negative_exit_status_never_becomes_a_confirmed_check_failure() {
        for code in [None, Some(-1), Some(i32::MIN)] {
            assert_eq!(
                observed_outcome(StopReason::ProcessExited, code, None),
                CheckCommandOutcome::Unknown
            );
        }
        assert_eq!(
            observed_outcome(StopReason::ProcessExited, Some(0), None),
            CheckCommandOutcome::ExitZero
        );
        assert_eq!(
            observed_outcome(StopReason::ProcessExited, Some(7), None),
            CheckCommandOutcome::ExitNonzero
        );
        assert_eq!(
            observed_outcome(StopReason::ProcessExited, None, Some(9)),
            CheckCommandOutcome::Interrupted
        );
        assert_eq!(
            observed_outcome(StopReason::StopRequested, Some(0), None),
            CheckCommandOutcome::Interrupted
        );
    }
}

struct Pending {
    record: IntegrationCheckRecord,
    execution: Option<ProjectionUpdate>,
    run: CheckExecutionRun,
    guards: Vec<ProjectionGuard>,
    blob: Option<Vec<u8>>,
}
/// Live mutable borrow keeps the original volume, materializer, app lock,
/// cancellation and physical descriptors alive throughout polling/ACK retries.
pub struct IntegrationCheckOwner<'owner, 'store, 'volume, M: HeldWorkspaceMount> {
    workspace: &'owner mut IntegrationWorkspaceOwner<'store, 'volume, M>,
    runtime: &'owner QualifiedCheckRuntime,
    request: BeginIntegrationChecks,
    definitions: Vec<FrozenIntegrationCheck>,
    required_selection: Option<crate::integration_candidate::IntegrationCheckSelectionBinding>,
    commands: Vec<RunnerCommand>,
    record: Option<IntegrationCheckRecord>,
    pending: Option<Pending>,
    process: Option<RunnerClient>,
    launch_attempted: bool,
    sealed_launch: Option<RunnerLaunch>,
    terminal: Option<TerminalObservation>,
    transport_failed: bool,
    finished: bool,
    failed: bool,
    execution_budget_ms: u64,
    admission: Option<Budget>,
    stop: VolumeCancellation,
}
impl<'s, 'v, M: HeldWorkspaceMount> IntegrationWorkspaceOwner<'s, 'v, M> {
    #[cfg(test)]
    pub(crate) fn shorten_preparation_for_test(&mut self, timeout: Duration) -> Result<()> {
        if self.state != OwnerState::Complete || self.check_phase.is_some() {
            return Err(invalid());
        }
        let mut options = self.budget.as_ref().ok_or_else(invalid)?.options()?;
        if timeout >= options.timeout {
            return Err(invalid());
        }
        options.timeout = timeout;
        self.budget = Some(Budget::new(options)?);
        Ok(())
    }
    pub fn begin_checks_user<'o>(
        &'o mut self,
        request: &BeginIntegrationChecks,
        runtime: &'o QualifiedCheckRuntime,
    ) -> Result<IntegrationCheckOwner<'o, 's, 'v, M>> {
        self.begin_checks_inner(request, runtime, None)
    }
    pub fn begin_selected_checks_user<'o>(
        &'o mut self,
        request: &BeginIntegrationChecks,
        selection: &crate::integration_candidate::IntegrationCheckSelectionBinding,
        runtime: &'o QualifiedCheckRuntime,
    ) -> Result<IntegrationCheckOwner<'o, 's, 'v, M>> {
        crate::integration_candidate::check_selection::validate_binding(selection)?;
        self.begin_checks_inner(request, runtime, Some(selection.clone()))
    }
    fn begin_checks_inner<'o>(
        &'o mut self,
        request: &BeginIntegrationChecks,
        runtime: &'o QualifiedCheckRuntime,
        required_selection: Option<crate::integration_candidate::IntegrationCheckSelectionBinding>,
    ) -> Result<IntegrationCheckOwner<'o, 's, 'v, M>> {
        ledger::validate_request(request)?;
        if self.state != OwnerState::Complete
            || self.pending.is_some()
            || self.check_phase.is_some()
        {
            return Err(invalid());
        }
        self.verify_retained_prepared()?;
        runtime.verify_bytes(&self.stop_control())?;
        if request.expected_resource_policy_revision != runtime.policy.revision
            || runtime.policy.max_active_batches != 1
            || runtime.policy.max_batch_runtime_ms == 0
            || runtime.policy.max_batch_runtime_ms > 3_630_000
            || !(1..=30_000).contains(&runtime.policy.admission_timeout_ms)
        {
            return Err(invalid());
        }
        let r = &self.journal.as_ref().ok_or_else(invalid)?.record;
        if r.revision != request.expected_preparation_revision
            || r.source_candidate.revision != request.expected_candidate_revision
            || r.source_candidate.merge_digest != request.expected_merge_digest
        {
            return Err(invalid());
        }
        let root = &r.observation.as_ref().ok_or_else(invalid)?.repository.root;
        let mut definitions = vec![];
        let mut commands = vec![];
        let mut budget = 0u64;
        {
            let _gate = self
                .coordinator
                .store
                .dispatch_guard()
                .map_err(persistence)?;
            self.current_binding(&_gate)?;
            if self
                .coordinator
                .store
                .load_projection(&ledger::binding_key(self.workspace_id))
                .map_err(persistence)?
                .is_some()
            {
                return Err(invalid());
            }
            for pin in &request.checks {
                let (approved, _) = crate::project_checks::integration_check_definition(
                    &self.coordinator.store,
                    r.command.selection.expected_project_id,
                    pin,
                )?;
                budget = budget
                    .checked_add(approved.definition.timeout_ms)
                    .ok_or_else(invalid)?;
                let cwd = if approved.definition.relative_cwd == "." {
                    root.clone()
                } else {
                    root.join(&approved.definition.relative_cwd)
                };
                let (command, program_digest, environment_digest) =
                    runtime.resolve(&approved.definition, &cwd, &self.stop_control())?;
                // Validate the runner's current explicit command/output/time bounds now.
                command
                    .validate_policy(&RunnerPolicy {
                        heartbeat_timeout_ms: 1000,
                        max_runtime_ms: approved.definition.timeout_ms,
                        stop_grace_ms: 100,
                        max_output_bytes: runtime.policy.max_capture_bytes,
                        io_mode: RunnerIoMode::TerminalCapture,
                    })
                    .map_err(|_| invalid())?;
                definitions.push(FrozenIntegrationCheck {
                    pin: pin.clone(),
                    approved,
                    command_digest: digest(&command)?,
                    program_digest,
                    environment_digest,
                });
                commands.push(command);
            }
            crate::integration_candidate::check_selection::current_batch(
                self.coordinator,
                &self.core,
                &_gate,
                required_selection.as_ref(),
                &r.source_candidate,
                &request.checks,
                &definitions
                    .iter()
                    .map(|d| d.approved.clone())
                    .collect::<Vec<_>>(),
            )?;
        }
        // One total execution deadline includes all checks and bounded final work;
        // no approved one-hour check borrows leftover preparation time.
        if budget == 0 || budget > 3_600_000 {
            return Err(invalid());
        }
        budget = budget
            .checked_add(runtime.policy.admission_timeout_ms)
            .ok_or_else(invalid)?;
        if budget > runtime.policy.max_batch_runtime_ms {
            return Err(invalid());
        }
        let options = self.control_options()?;
        let phase = self
            .materializer
            .as_mut()
            .ok_or_else(invalid)?
            .begin_check_phase(
                self.decoded.as_ref().ok_or_else(invalid)?.merge(),
                &options,
                Duration::from_millis(budget),
            )
            .map_err(workspace_error)?;
        let stop = phase.cancellation();
        let admission = Budget::new(VolumeOperationOptions {
            timeout: Duration::from_millis(runtime.policy.admission_timeout_ms),
            cancellation: stop.clone(),
            ..VolumeOperationOptions::default()
        })?;
        self.check_phase = Some(phase);
        // Wake/disarm only the preparation timer. The same token remains sticky.
        self.budget.take();
        self.state = OwnerState::Checking;
        self.control_check()?;
        Ok(IntegrationCheckOwner {
            workspace: self,
            runtime,
            request: request.clone(),
            definitions,
            required_selection,
            commands,
            record: None,
            pending: None,
            process: None,
            launch_attempted: false,
            sealed_launch: None,
            terminal: None,
            transport_failed: false,
            finished: false,
            failed: false,
            execution_budget_ms: budget,
            admission: Some(admission),
            stop,
        })
    }
}
impl<M: HeldWorkspaceMount> IntegrationCheckOwner<'_, '_, '_, M> {
    #[cfg(test)]
    pub(crate) fn current_for_test(
        &self,
        gate: &codeswitch_storage::DispatchGuard<'_>,
    ) -> Result<Vec<ProjectionGuard>> {
        self.current(gate)
    }
    #[cfg(test)]
    pub(crate) fn ledger_reads_for_test(
        &self,
        gate: &codeswitch_storage::DispatchGuard<'_>,
        consumer_store: &Store,
        consumer_gate: &codeswitch_storage::DispatchGuard<'_>,
    ) -> Result<(
        Option<IntegrationCheckReceipt>,
        Option<IntegrationCheckReceipt>,
    )> {
        let (_, pass) = self.workspace.current_binding_with_journal(gate)?;
        let reused = ledger::read_with_prepared(
            consumer_store,
            self.request.command_id,
            consumer_gate,
            pass.ok_or_else(invalid)?,
        )?;
        let full = ledger::read(&self.workspace.coordinator.store, self.request.command_id)?;
        Ok((reused, full))
    }
    #[cfg(test)]
    pub(crate) fn prepared_scope_for_test(
        &self,
        gate: &codeswitch_storage::DispatchGuard<'_>,
        scope: (Uuid, Uuid, Uuid),
    ) -> Result<()> {
        let (_, pass) = self.workspace.current_binding_with_journal(gate)?;
        pass.ok_or_else(invalid)?
            .into_history(scope.0, scope.1, scope.2)?;
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn shorten_admission_for_test(&mut self, timeout: Duration) -> Result<()> {
        let mut options = self.admission.as_ref().ok_or_else(invalid)?.options()?;
        if timeout >= options.timeout {
            return Err(invalid());
        }
        options.timeout = timeout;
        self.admission = Some(Budget::new(options)?);
        Ok(())
    }
    pub fn request_stop(&self) {
        self.stop.cancel();
    }
    pub fn progress(&self) -> IntegrationCheckProgress {
        IntegrationCheckProgress {
            record: self.record.clone(),
            persistence_pending: self.pending.is_some(),
            process_retained: self.process.is_some(),
            reconciliation_required: self.launch_attempted
                && (self.finished || self.failed || self.transport_failed),
            owner_live: !self.finished && !self.failed,
        }
    }
    pub fn advance(&mut self) -> Result<IntegrationCheckProgress> {
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.advance_inner()))
                .unwrap_or_else(|_| Err(invalid()));
        if let Err(error) = result {
            if !matches!(error, Error::Persistence(_)) {
                self.stop.cancel();
                if let Some(process) = &mut self.process {
                    let _ = process.cancel();
                }
                // Keep the live process and immutable pending result to drain/retry.
                if self.process.is_none() && self.pending.is_none() {
                    self.failed = true;
                }
            }
            return Err(error);
        }
        Ok(self.progress())
    }
    fn advance_inner(&mut self) -> Result<()> {
        if self.process.is_some() && self.terminal.is_none() && !self.transport_failed {
            return self.poll();
        }
        if self.pending.is_some() {
            self.flush()?;
            return Ok(());
        }
        if self.finished {
            return Ok(());
        }
        if self
            .record
            .as_ref()
            .is_some_and(|r| r.phase == IntegrationCheckPhase::Observed)
        {
            return self.finish();
        }
        if self.terminal.is_some() || self.transport_failed {
            return self.observe();
        }
        if self.failed {
            return Err(invalid());
        }
        match self.record.as_ref().map(|r| r.phase) {
            None => self.reserve(),
            Some(IntegrationCheckPhase::Reserved) => self.claim(),
            Some(IntegrationCheckPhase::LaunchClaimed) => self.launch(),
            Some(IntegrationCheckPhase::Observed) => self.finish(),
            Some(IntegrationCheckPhase::Finished) => {
                self.finished = true;
                Ok(())
            }
        }
    }
    fn physical(&self) -> Result<()> {
        self.workspace.control_check()?;
        self.runtime.verify(&self.stop)?;
        self.workspace
            .volume
            .verify(&self.workspace.control_options()?)?;
        self.workspace
            .materializer
            .as_ref()
            .ok_or_else(invalid)?
            .verify_check_phase(
                self.workspace.decoded.as_ref().ok_or_else(invalid)?.merge(),
                self.workspace.check_phase.as_ref().ok_or_else(invalid)?,
            )
            .map_err(workspace_error)?;
        self.workspace.check_destination(true)?;
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstatvfs(self.workspace.volume.root.file.as_raw_fd(), &mut stat) } != 0
            || (stat.f_bavail as u64)
                .checked_mul(stat.f_frsize as u64)
                .is_none_or(|n| n < self.runtime.policy.minimum_available_bytes)
        {
            return Err(invalid());
        }
        Ok(())
    }
    /// Helper-free current checks; caller owns the dispatch gate.
    fn current(
        &self,
        gate: &codeswitch_storage::DispatchGuard<'_>,
    ) -> Result<Vec<ProjectionGuard>> {
        #[cfg(test)]
        let _timing_current = hooks::timing::span(hooks::timing::Phase::Current);
        self.workspace.control_check()?;
        self.runtime.verify(&self.stop)?;
        #[cfg(test)]
        let timing_section = hooks::timing::span(hooks::timing::Phase::WorkspaceBinding);
        let (mut guards, prepared_pass) = self.workspace.current_binding_with_journal(gate)?;
        #[cfg(test)]
        drop(timing_section);
        let project = self.workspace.command.selection.expected_project_id;
        #[cfg(test)]
        let timing_section = hooks::timing::span(hooks::timing::Phase::CurrentDefinitions);
        if self.required_selection.is_none() {
            for expected in &self.definitions {
                #[cfg(test)]
                hooks::timing::count(hooks::timing::Call::OwnerCurrentDefinition);
                let (actual, more) = crate::project_checks::integration_check_definition(
                    &self.workspace.coordinator.store,
                    project,
                    &expected.pin,
                )?;
                if value(&actual)? != value(&expected.approved)? {
                    return Err(invalid());
                }
                guards.extend(more);
            }
        }
        #[cfg(test)]
        drop(timing_section);
        #[cfg(test)]
        let timing_section = hooks::timing::span(hooks::timing::Phase::SelectedValidation);
        guards.extend(
            crate::integration_candidate::check_selection::current_batch(
                self.workspace.coordinator,
                &self.workspace.core,
                gate,
                self.required_selection.as_ref(),
                &self
                    .workspace
                    .journal
                    .as_ref()
                    .ok_or_else(invalid)?
                    .record
                    .source_candidate,
                &self.request.checks,
                &self
                    .definitions
                    .iter()
                    .map(|d| d.approved.clone())
                    .collect::<Vec<_>>(),
            )?,
        );
        #[cfg(test)]
        drop(timing_section);
        #[cfg(test)]
        let timing_section = hooks::timing::span(hooks::timing::Phase::BatchLedger);
        let saved = match prepared_pass {
            Some(pass) => ledger::read_with_prepared(
                &self.workspace.coordinator.store,
                self.request.command_id,
                gate,
                pass,
            )?,
            None => ledger::read(&self.workspace.coordinator.store, self.request.command_id)?,
        };
        match (&self.record, saved) {
            (None, None) => {}
            (Some(a), Some(b)) if value(a)? == value(&b.record)? => {}
            _ => return Err(invalid()),
        }
        #[cfg(test)]
        drop(timing_section);
        #[cfg(test)]
        let _timing_section = hooks::timing::span(hooks::timing::Phase::ExecutionSnapshot);
        let execution = ExecutionAuthority::new(&self.workspace.coordinator.store).snapshot()?;
        if let Some(record) = &self.record {
            let run = execution
                .check_runs
                .get(&self.request.command_id)
                .ok_or_else(invalid)?;
            if run.immutable_digest != ledger::immutable(record)?
                || run.lease != record.lease
                || run.workspace_id != self.workspace.workspace_id
                || run.candidate_id != self.workspace.command.candidate_id
                || run.project_id != project
                || run.result_count as usize != record.results.len()
                || run.claim_count as usize
                    != record.results.len() + usize::from(record.active_index.is_some())
            {
                return Err(invalid());
            }
        } else if execution.check_runs.contains_key(&self.request.command_id) {
            return Err(invalid());
        }
        guards.push(ProjectionGuard {
            key: execution::KEY.into(),
            expected_revision: execution.revision,
        });
        crate::worker_repository_input::unique_guards(guards)
    }
    fn reserve(&mut self) -> Result<()> {
        self.admission.as_ref().ok_or_else(invalid)?.check()?;
        self.physical()?;
        let store = &self.workspace.coordinator.store;
        let gate = store.dispatch_guard().map_err(persistence)?;
        let mut guards = self.current(&gate)?;
        let (prepared, prepared_source) =
            super::read_journal(store, self.workspace.workspace_id)?.ok_or_else(invalid)?;
        // Reserve the original destination volume including any private runtime
        // scratch, not a path invented by the request. This is conservative.
        let scope = PhysicalScope::observe(&self.workspace.volume.root.path)?;
        guards.push(workspace_lifecycle::writer_guard(store, &scope)?);
        let mut record = IntegrationCheckRecord {
            revision: 1,
            request: self.request.clone(),
            preparation: prepared.record,
            prepared_source,
            requested_by: CheckProvenance {
                actor: CheckProvenanceActor::User,
                core_instance: self.workspace.core.instance(),
                core_generation: self.workspace.core.generation(),
            },
            definitions: self.definitions.clone(),
            policy: self.runtime.policy.clone(),
            runtime_id: self.runtime.id,
            runtime_digest: self.runtime.digest.clone(),
            synthetic_runtime: self.runtime.synthetic,
            execution_budget_ms: self.execution_budget_ms,
            scope: scope.clone(),
            lease: DurableWriterLease {
                generation: 0,
                admitted_core_generation: self.workspace.core.generation(),
                scope: scope.clone(),
                state: LeaseState::Held,
            },
            phase: IntegrationCheckPhase::Reserved,
            active_index: None,
            claim: None,
            results: vec![],
            stop_requested: false,
            execution_available: false,
            required_selection: self.required_selection.clone(),
        };
        let (run, update, _) = execution::checks::reserve(
            store,
            &self.workspace.core,
            self.request.command_id,
            record.preparation.command.selection.expected_project_id,
            record.preparation.workspace_id,
            record.preparation.command.candidate_id,
            ledger::immutable(&record)?,
            scope,
        )?;
        record.lease = run.lease.clone();
        drop(gate);
        self.pending = Some(Pending {
            record,
            execution: Some(update),
            run,
            guards,
            blob: None,
        });
        self.flush()
    }
    fn claim(&mut self) -> Result<()> {
        self.admission.as_ref().ok_or_else(invalid)?.check()?;
        self.physical()?;
        let store = &self.workspace.coordinator.store;
        let gate = store.dispatch_guard().map_err(persistence)?;
        let guards = self.current(&gate)?;
        let mut record = self.record.clone().ok_or_else(invalid)?;
        let (run, update, _) = execution::checks::advance(
            store,
            &self.workspace.core,
            self.request.command_id,
            0,
            0,
            true,
        )?;
        record.revision += 1;
        record.phase = IntegrationCheckPhase::LaunchClaimed;
        record.active_index = Some(0);
        let launch = self.build_launch(&record, 0)?;
        record.claim = Some(CheckLaunchClaim {
            index: 0,
            launch_digest: digest(&launch)?,
            authority_digest: launch.binding.authority_digest.clone(),
            max_runtime_ms: launch.policy.max_runtime_ms,
        });
        self.sealed_launch = Some(launch);
        drop(gate);
        self.pending = Some(Pending {
            record,
            execution: Some(update),
            run,
            guards,
            blob: None,
        });
        self.flush()
    }
    fn build_launch(&self, record: &IntegrationCheckRecord, index: usize) -> Result<RunnerLaunch> {
        let phase = self.workspace.check_phase.as_ref().ok_or_else(invalid)?;
        let remaining = phase
            .remaining()
            .map_err(workspace_error)?
            .as_millis()
            .min(u64::MAX as u128) as u64;
        if remaining == 0 || self.stop.is_cancelled() {
            return Err(invalid());
        }
        let (action, dispatch, runner) = ids(self.request.command_id, index);
        Ok(RunnerLaunch {
            protocol_version: PROTOCOL_VERSION,
            binding: RunnerBinding {
                core_instance: self.workspace.core.instance(),
                core_generation: self.workspace.core.generation(),
                run_id: self.request.command_id,
                action_id: action,
                dispatch_id: dispatch,
                runner_instance: runner,
                scope: RunnerScope::ProjectWriter {
                    generation: record.lease.generation,
                },
                authority_digest: ledger::immutable(record)?,
            },
            command: self.commands[index].clone(),
            policy: RunnerPolicy {
                heartbeat_timeout_ms: 1000,
                max_runtime_ms: self.definitions[index].approved.definition.timeout_ms,
                stop_grace_ms: 100,
                max_output_bytes: self.runtime.policy.max_capture_bytes,
                io_mode: RunnerIoMode::TerminalCapture,
            },
        })
    }
    fn launch(&mut self) -> Result<()> {
        if self.launch_attempted {
            return Err(invalid());
        }
        self.admission.as_ref().ok_or_else(invalid)?.check()?;
        self.physical()?;
        let store = &self.workspace.coordinator.store;
        let gate = store.dispatch_guard().map_err(persistence)?;
        self.current(&gate)?;
        self.admission.as_ref().ok_or_else(invalid)?.check()?;
        self.workspace.control_check()?;
        let record = self.record.as_ref().ok_or_else(invalid)?;
        let phase = self.workspace.check_phase.as_ref().ok_or_else(invalid)?;
        let index = record.active_index.ok_or_else(invalid)?;
        let launch = self.sealed_launch.as_ref().ok_or_else(invalid)?.clone();
        let claim = record.claim.as_ref().ok_or_else(invalid)?;
        if claim.index != index
            || claim.launch_digest != digest(&launch)?
            || claim.authority_digest != ledger::immutable(record)?
            || digest(&launch.command)? != self.definitions[index].command_digest
        {
            return Err(invalid());
        }
        drop(gate);
        let root = self
            .workspace
            .materializer
            .as_ref()
            .ok_or_else(invalid)?
            .verified_check_directory_fd(
                self.workspace.decoded.as_ref().ok_or_else(invalid)?.merge(),
                phase,
            )
            .map_err(workspace_error)?;
        let directory = relative_directory(
            root,
            &self.definitions[index].approved.definition.relative_cwd,
        )?;
        // No fresh authority is inferred from the above filesystem read.
        let gate = store.dispatch_guard().map_err(persistence)?;
        self.current(&gate)?;
        self.admission.as_ref().ok_or_else(invalid)?.check()?;
        self.workspace.control_check()?;
        if self.stop.is_cancelled() {
            return Err(invalid());
        }
        self.launch_attempted = true;
        // Keep fresh source/approval/core validation atomic with the bounded
        // child-launch call. Polling always happens after this gate is dropped.
        #[cfg(test)]
        hooks::launch_boundary(false);
        let launched = self.runtime.launch(launch, directory.as_fd(), &self.stop);
        self.admission.take();
        #[cfg(test)]
        hooks::launch_boundary(true);
        drop(gate);
        match launched {
            Ok(process) => {
                self.process = Some(process);
                Ok(())
            }
            Err(error) => {
                self.transport_failed = true;
                self.stop.cancel();
                Err(error)
            }
        }
    }
    fn poll(&mut self) -> Result<()> {
        #[cfg(test)]
        let _timing_poll = hooks::timing::span(hooks::timing::Phase::OwnerPoll);
        if self.stop.is_cancelled() || self.workspace.control_check().is_err() {
            self.stop.cancel();
            let _ = self.process.as_mut().ok_or_else(invalid)?.cancel();
        }
        #[cfg(test)]
        let timing_runner = hooks::timing::runner_poll();
        let observed = self
            .process
            .as_mut()
            .ok_or_else(invalid)?
            .poll(Duration::from_millis(10));
        #[cfg(test)]
        drop(timing_runner);
        // Poll remains outside SQL gates, even when silent. Stop is independent.
        let valid = {
            #[cfg(test)]
            let timing_gate = hooks::timing::span(hooks::timing::Phase::GateWait);
            let gate = self
                .workspace
                .coordinator
                .store
                .dispatch_guard()
                .map_err(persistence);
            #[cfg(test)]
            drop(timing_gate);
            #[cfg(test)]
            hooks::timing::gate_result(gate.is_ok());
            match gate {
                Ok(_gate) => {
                    let result = self.current(&_gate);
                    #[cfg(test)]
                    hooks::timing::current_result(&result);
                    result.is_ok()
                }
                Err(_) => false,
            }
        };
        if !valid {
            self.stop.cancel();
            let _ = self.process.as_mut().ok_or_else(invalid)?.cancel();
        }
        match observed {
            Ok(ClientPoll::Terminal(result)) => {
                if result.reason != StopReason::ProcessExited {
                    self.stop.cancel();
                }
                self.terminal = Some(*result);
                Ok(())
            }
            Ok(ClientPoll::Pending | ClientPoll::Started { .. }) => Ok(()),
            Ok(_) | Err(_) => {
                self.transport_failed = true;
                self.stop.cancel();
                let _ = self.process.as_mut().ok_or_else(invalid)?.cancel();
                Ok(())
            }
        }
    }
    fn observe(&mut self) -> Result<()> {
        let record = self.record.as_ref().ok_or_else(invalid)?;
        let index = record.active_index.ok_or_else(invalid)?;
        let (action, dispatch, runner) = ids(self.request.command_id, index);
        let current_inputs = {
            let _gate = self
                .workspace
                .coordinator
                .store
                .dispatch_guard()
                .map_err(persistence)?;
            self.current(&_gate).is_ok()
        };
        let tree_unchanged = self.physical().is_ok();
        let mut result = IntegrationCheckResult {
            index,
            action_id: action,
            dispatch_id: dispatch,
            runner_instance: runner,
            launch_digest: record
                .claim
                .as_ref()
                .ok_or_else(invalid)?
                .launch_digest
                .clone(),
            outcome: CheckCommandOutcome::Unknown,
            reason: None,
            exit_code: None,
            signal: None,
            output: None,
            raw_output_digest: None,
            output_complete: false,
            discarded_bytes: 0,
            tree_unchanged,
            current_inputs,
            descendant_quiescence_verified: false,
            workspace_reconciled: false,
            candidate_validated: false,
        };
        let blob = if let Some(t) = &self.terminal {
            result.reason = Some(t.reason);
            result.exit_code = t.exit_code;
            result.signal = t.signal;
            result.output_complete = t.output.capture_complete;
            result.discarded_bytes = t.output.discarded_bytes;
            result.outcome = observed_outcome(t.reason, t.exit_code, t.signal);
            let out = STANDARD
                .decode(&t.output.stdout_base64)
                .map_err(|_| invalid())?;
            let err = STANDARD
                .decode(&t.output.stderr_base64)
                .map_err(|_| invalid())?;
            if out
                .len()
                .checked_add(err.len())
                .is_none_or(|n| n > codeswitch_runner::MAX_CAPTURE_BYTES)
            {
                return Err(invalid());
            }
            result.raw_output_digest = Some(digest(&(&out, &err))?);
            let bytes=serde_json::to_vec(&serde_json::json!({"stdout":codeswitch_storage::redact_text(&String::from_utf8_lossy(&out)),"stderr":codeswitch_storage::redact_text(&String::from_utf8_lossy(&err)),"lossyUtf8":std::str::from_utf8(&out).is_err()||std::str::from_utf8(&err).is_err()})).map_err(persistence)?;
            if bytes.len() > ledger::MAX_OUTPUT {
                return Err(invalid());
            }
            result.output = Some(BlobRef {
                hash: format!("{:x}", Sha256::digest(&bytes)),
                size: bytes.len() as u64,
            });
            Some(bytes)
        } else {
            None
        };
        let store = &self.workspace.coordinator.store;
        let gate = store.dispatch_guard().map_err(persistence)?;
        // History can record a revoked check/input. It cannot revive eligibility.
        let saved = ledger::read(store, self.request.command_id)?.ok_or_else(invalid)?;
        if value(&saved.record)? != value(record)? {
            return Err(invalid());
        }
        let snapshot = ExecutionAuthority::new(store).snapshot()?;
        let prior = snapshot
            .check_runs
            .get(&self.request.command_id)
            .ok_or_else(invalid)?;
        if prior.immutable_digest != ledger::immutable(record)? || prior.lease != record.lease {
            return Err(invalid());
        }
        let (run, update, _) = execution::checks::advance(
            store,
            &self.workspace.core,
            self.request.command_id,
            1,
            0,
            false,
        )?;
        let mut next = record.clone();
        next.revision += 1;
        next.phase = IntegrationCheckPhase::Observed;
        next.active_index = None;
        next.results.push(result);
        next.stop_requested = self.stop.is_cancelled();
        next.lease = run.lease.clone();
        drop(gate);
        self.pending = Some(Pending {
            record: next,
            execution: Some(update),
            run,
            guards: vec![],
            blob,
        });
        self.flush()
    }
    fn finish(&mut self) -> Result<()> {
        let store = &self.workspace.coordinator.store;
        let gate = store.dispatch_guard().map_err(persistence)?;
        let snapshot = ExecutionAuthority::new(store).snapshot()?;
        if snapshot.core_instance != Some(self.workspace.core.instance())
            || snapshot.core_generation != self.workspace.core.generation()
        {
            return Err(invalid());
        }
        let run = snapshot
            .check_runs
            .get(&self.request.command_id)
            .ok_or_else(invalid)?
            .clone();
        let mut record = self.record.clone().ok_or_else(invalid)?;
        if run.immutable_digest != ledger::immutable(&record)?
            || run.lease != record.lease
            || run.result_count as usize != record.results.len()
            || run.claim_count != run.result_count
            || !run.unknown
        {
            return Err(invalid());
        }
        record.revision += 1;
        record.phase = IntegrationCheckPhase::Finished;
        record.stop_requested |= self.stop.is_cancelled();
        drop(gate);
        self.pending = Some(Pending {
            record,
            execution: None,
            run,
            guards: vec![ProjectionGuard {
                key: execution::KEY.into(),
                expected_revision: snapshot.revision,
            }],
            blob: None,
        });
        self.flush()
    }
    fn flush(&mut self) -> Result<()> {
        let pending = self.pending.as_ref().ok_or_else(invalid)?;
        let store = &self.workspace.coordinator.store;
        // Exact committed ACK always precedes Stop/current eligibility checks.
        let saved = {
            let _gate = store.dispatch_guard().map_err(persistence)?;
            ledger::read(store, self.request.command_id)?
        };
        if let Some(saved) = saved
            .as_ref()
            .filter(|s| s.record.revision >= pending.record.revision)
        {
            if value(&saved.record)? != value(&pending.record)? {
                return Err(invalid());
            }
            return self.accept_pending();
        }
        #[cfg(test)]
        let legacy = hooks::INVENTORY_LEGACY.get();
        #[cfg(not(test))]
        let legacy = false;
        if pending.blob.is_some() && !legacy {
            let gate = store.dispatch_guard().map_err(persistence)?;
            if inventory::stage(store, &gate, pending)? {
                drop(gate);
                return self.accept_pending();
            }
            drop(gate);
            #[cfg(test)]
            hooks::inventory_fail(2)?;
        }
        if let Some(bytes) = &pending.blob {
            let actual = self.workspace.blobs.put(bytes).map_err(persistence)?;
            if pending
                .record
                .results
                .last()
                .and_then(|r| r.output.as_ref())
                != Some(&actual)
            {
                return Err(invalid());
            }
        }
        #[cfg(test)]
        if pending.blob.is_some() {
            hooks::inventory_fail(3)?;
        }
        let gate = store.dispatch_guard().map_err(persistence)?;
        // Preserve a concurrent original ACK before fresh attribution/current checks.
        if inventory::acknowledged(store, pending)? {
            drop(gate);
            return self.accept_pending();
        }
        let mut guards = pending.guards.clone();
        if matches!(
            pending.record.phase,
            IntegrationCheckPhase::Reserved | IntegrationCheckPhase::LaunchClaimed
        ) {
            self.admission.as_ref().ok_or_else(invalid)?.check()?;
            guards.extend(self.current(&gate)?);
        }
        let mut updates = pending.execution.iter().cloned().collect::<Vec<_>>();
        if pending.record.revision == 1 {
            updates.push(ProjectionUpdate {
                key: ledger::binding_key(self.workspace.workspace_id),
                expected_revision: 0,
                value: serde_json::json!({"commandId":self.request.command_id}),
            });
        }
        guards.retain(|g| {
            !updates
                .iter()
                .any(|u| u.key == g.key && u.expected_revision == g.expected_revision)
        });
        let mut guards = crate::worker_repository_input::unique_guards(guards)?;
        ledger::validate(&pending.record)?;
        #[cfg(test)]
        if legacy {
            store
                .commit_with_updates_with_dispatch(
                    &gate,
                    &key(self.request.command_id),
                    pending.record.revision - 1,
                    &ledger::command(self.request.command_id, pending.record.revision),
                    &value(&pending.record)?,
                    &event(&pending.record, &pending.run)?,
                    &updates,
                    &guards,
                )
                .map_err(persistence)?;
        }
        if !legacy {
            let (metadata, stage_guard) = inventory::for_commit(store, pending, &updates)?;
            guards.extend(stage_guard);
            #[cfg(test)]
            if let Some(guard) = hooks::INVENTORY_GUARD.take() {
                guards.push(guard);
            }
            store
                .commit_with_inventory_with_dispatch(
                    &gate,
                    &key(self.request.command_id),
                    pending.record.revision - 1,
                    &ledger::command(self.request.command_id, pending.record.revision),
                    &value(&pending.record)?,
                    &event(&pending.record, &pending.run)?,
                    &updates,
                    &guards,
                    &metadata,
                )
                .map_err(persistence)?;
        }
        drop(gate);
        #[cfg(test)]
        if hooks::lose_ack(pending.record.revision) {
            return Err(Error::Persistence(
                "Injected check acknowledgment loss".into(),
            ));
        }
        self.accept_pending()
    }
    fn accept_pending(&mut self) -> Result<()> {
        let p = self.pending.take().ok_or_else(invalid)?;
        if p.record.phase == IntegrationCheckPhase::Finished {
            self.finished = true;
        }
        self.record = Some(p.record);
        Ok(())
    }
}
impl<M: HeldWorkspaceMount> Drop for IntegrationCheckOwner<'_, '_, '_, M> {
    fn drop(&mut self) {
        self.stop.cancel();
        if let Some(process) = &mut self.process {
            let _ = process.cancel();
        }
    }
}
impl CoordinatorService {
    pub fn integration_check_receipt(
        &self,
        core: &CoreSession,
        project: Uuid,
        command: &BeginIntegrationChecks,
    ) -> Result<Option<IntegrationCheckReceipt>> {
        ledger::validate_request(command)?;
        let _gate = self.store.dispatch_guard().map_err(persistence)?;
        super::current_core(&self.store, core)?;
        let receipt = ledger::read(&self.store, command.command_id)?;
        if let Some(r) = &receipt {
            if r.record.preparation.command.selection.expected_project_id != project
                || value(&r.record.request)? != value(command)?
            {
                return Err(invalid());
            }
        }
        Ok(receipt.map(|mut r| {
            r.duplicate = true;
            r
        }))
    }
    pub fn integration_check_output(
        &self,
        core: &CoreSession,
        project: Uuid,
        id: Uuid,
        index: usize,
        blobs: &BlobStore,
    ) -> Result<Option<Vec<u8>>> {
        if index >= 32 {
            return Err(invalid());
        }
        let reference = {
            let _gate = self.store.dispatch_guard().map_err(persistence)?;
            super::current_core(&self.store, core)?;
            let r = ledger::read(&self.store, id)?.ok_or_else(invalid)?;
            if r.record.preparation.command.selection.expected_project_id != project {
                return Err(invalid());
            }
            r.record
                .results
                .get(index)
                .ok_or_else(invalid)?
                .output
                .clone()
        };
        let result = reference
            .as_ref()
            .map(|reference| blobs.get(reference).map_err(persistence))
            .transpose()?;
        let _gate = self.store.dispatch_guard().map_err(persistence)?;
        super::current_core(&self.store, core)?;
        let r = ledger::read(&self.store, id)?.ok_or_else(invalid)?;
        if r.record.results.get(index).ok_or_else(invalid)?.output != reference {
            return Err(invalid());
        }
        Ok(result)
    }
    pub fn integration_check_history(
        &self,
        core: &CoreSession,
        project: Uuid,
        id: Uuid,
    ) -> Result<Option<IntegrationCheckReceipt>> {
        let _gate = self.store.dispatch_guard().map_err(persistence)?;
        super::current_core(&self.store, core)?;
        let r = ledger::read(&self.store, id)?;
        if r.as_ref()
            .is_some_and(|r| r.record.preparation.command.selection.expected_project_id != project)
        {
            return Err(invalid());
        }
        Ok(r)
    }
}
fn relative_directory(root: std::os::fd::BorrowedFd<'_>, relative: &str) -> Result<File> {
    let mut held = File::from(root.try_clone_to_owned().map_err(persistence)?);
    if relative == "." {
        return Ok(held);
    }
    for component in relative.split('/') {
        if component.is_empty() || component == "." || component == ".." {
            return Err(invalid());
        }
        let name = std::ffi::CString::new(component).map_err(|_| invalid())?;
        let fd = unsafe {
            libc::openat(
                held.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(invalid());
        }
        held = unsafe { File::from_raw_fd(fd) };
    }
    Ok(held)
}

#[cfg(test)]
pub(crate) mod hooks {
    use std::cell::{Cell, RefCell};
    type LaunchHook = Option<Box<dyn FnMut(bool)>>;
    thread_local! {
        pub static ACK:Cell<Option<u64>>=const{Cell::new(None)};
        pub static INVENTORY_LEGACY:Cell<bool>=const{Cell::new(false)};
        pub static INVENTORY_FAIL:Cell<u8>=const{Cell::new(0)};
        pub static INVENTORY_GUARD:RefCell<Option<codeswitch_storage::ProjectionGuard>>=const{RefCell::new(None)};
        pub static LAUNCH:RefCell<LaunchHook>=const{RefCell::new(None)};
    }
    pub fn inventory_fail(point: u8) -> super::Result<()> {
        if INVENTORY_FAIL.get() == point {
            INVENTORY_FAIL.set(0);
            return Err(super::Error::Persistence(format!(
                "Injected check inventory boundary {point}"
            )));
        }
        Ok(())
    }
    /// Opt-in, thread-local diagnostic data. No collector IO, sleep, callbacks,
    /// authority cache or unbounded per-poll history occurs inside a Store gate.
    pub(crate) mod timing {
        use super::RefCell;
        use serde::Serialize;
        use std::time::Instant;

        const SAMPLE_CAP: usize = 64;
        const PHASES: usize = 10;
        const CALLS: usize = 4;
        #[derive(Clone, Copy, Serialize)]
        #[serde(rename_all = "camelCase")]
        pub(crate) enum Phase {
            Current,
            WorkspaceBinding,
            CurrentDefinitions,
            SelectedValidation,
            BatchLedger,
            ExecutionSnapshot,
            RunnerPoll,
            GateWait,
            OwnerPoll,
            InterPollGap,
        }
        #[derive(Clone, Copy)]
        pub(crate) enum Call {
            SelectionOriginal,
            SelectionSource,
            SelectionCurrentDefinition,
            OwnerCurrentDefinition,
        }
        #[derive(Clone, Copy, Default, Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Total {
            count: u64,
            total_ns: u64,
            max_ns: u64,
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Sample {
            phase: Phase,
            current_pass: u64,
            start_ns: u64,
            duration_ns: u64,
            calls: [u64; CALLS],
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        pub(crate) struct Report {
            phase_order: [&'static str; PHASES],
            call_order: [&'static str; CALLS],
            totals: [Total; PHASES],
            calls: [u64; CALLS],
            samples: Vec<Sample>,
            dropped_samples: u64,
            gate_result_order: [&'static str; 2],
            gate_results: [u64; 2],
            current_result_order: [&'static str; 7],
            current_results: [u64; 7],
        }
        struct State {
            epoch: Instant,
            last_poll_end: Option<Instant>,
            current_pass: u64,
            report: Report,
        }
        thread_local! {
            static TRACE: RefCell<Option<State>> = const { RefCell::new(None) };
        }
        pub(crate) struct Session;
        impl Session {
            pub(crate) fn finish(self) -> Report {
                TRACE.with_borrow_mut(|s| s.take().expect("active timing session").report)
            }
        }
        impl Drop for Session {
            fn drop(&mut self) {
                TRACE.with_borrow_mut(|s| *s = None);
            }
        }
        pub(crate) fn begin() -> Option<Session> {
            if std::env::var_os("CODESWITCH_INTEGRATION_AUTH_TIMING").as_deref()
                != Some(std::ffi::OsStr::new("1"))
            {
                return None;
            }
            Some(begin_for_test())
        }
        pub(crate) fn begin_for_test() -> Session {
            TRACE.with_borrow_mut(|s| {
                assert!(s.is_none(), "timing session cannot nest");
                *s = Some(State {
                    epoch: Instant::now(),
                    last_poll_end: None,
                    current_pass: 0,
                    report: Report {
                        phase_order: [
                            "current",
                            "workspaceBinding",
                            "currentDefinitions",
                            "selectedValidation",
                            "batchLedger",
                            "executionSnapshot",
                            "runnerPoll",
                            "gateWait",
                            "ownerPoll",
                            "interPollGap",
                        ],
                        call_order: [
                            "selectionOriginal",
                            "selectionSource",
                            "selectionCurrentDefinition",
                            "ownerCurrentDefinition",
                        ],
                        totals: [Total::default(); PHASES],
                        calls: [0; CALLS],
                        samples: Vec::with_capacity(SAMPLE_CAP),
                        dropped_samples: 0,
                        gate_result_order: ["acquired", "failed"],
                        gate_results: [0; 2],
                        current_result_order: [
                            "ok",
                            "invalidInput",
                            "invalidState",
                            "permission",
                            "staleRevision",
                            "persistence",
                            "workerToolScopeConflict",
                        ],
                        current_results: [0; 7],
                    },
                });
            });
            Session
        }
        impl Report {
            pub(crate) fn call_counts(&self) -> [u64; CALLS] {
                self.calls
            }
        }
        fn ns(duration: std::time::Duration) -> u64 {
            duration.as_nanos().min(u128::from(u64::MAX)) as u64
        }
        fn record(s: &mut State, phase: Phase, start: Instant, calls: [u64; CALLS]) {
            let duration_ns = ns(start.elapsed());
            let total = &mut s.report.totals[phase as usize];
            total.count = total.count.saturating_add(1);
            total.total_ns = total.total_ns.saturating_add(duration_ns);
            total.max_ns = total.max_ns.max(duration_ns);
            if s.report.samples.len() < SAMPLE_CAP {
                s.report.samples.push(Sample {
                    phase,
                    current_pass: s.current_pass,
                    start_ns: ns(start.saturating_duration_since(s.epoch)),
                    duration_ns,
                    calls: std::array::from_fn(|i| s.report.calls[i].saturating_sub(calls[i])),
                });
            } else {
                s.report.dropped_samples = s.report.dropped_samples.saturating_add(1);
            }
        }
        pub(crate) struct Span(Option<(Phase, Instant, [u64; CALLS])>);
        impl Drop for Span {
            fn drop(&mut self) {
                if let Some((phase, start, calls)) = self.0 {
                    TRACE.with_borrow_mut(|s| {
                        if let Some(s) = s {
                            record(s, phase, start, calls);
                            if matches!(phase, Phase::RunnerPoll) {
                                s.last_poll_end = Some(Instant::now());
                            }
                        }
                    });
                }
            }
        }
        pub(crate) fn span(phase: Phase) -> Span {
            Span(TRACE.with_borrow_mut(|s| {
                s.as_mut().map(|s| {
                    if matches!(phase, Phase::Current) {
                        s.current_pass = s.current_pass.saturating_add(1);
                    }
                    (phase, Instant::now(), s.report.calls)
                })
            }))
        }
        pub(crate) fn runner_poll() -> Span {
            TRACE.with_borrow_mut(|s| {
                if let Some(s) = s {
                    if let Some(last) = s.last_poll_end {
                        let calls = s.report.calls;
                        record(s, Phase::InterPollGap, last, calls);
                    }
                }
            });
            span(Phase::RunnerPoll)
        }
        pub(crate) fn count(call: Call) {
            TRACE.with_borrow_mut(|s| {
                if let Some(s) = s {
                    let value = &mut s.report.calls[call as usize];
                    *value = value.saturating_add(1);
                }
            });
        }
        pub(crate) fn gate_result(ok: bool) {
            TRACE.with_borrow_mut(|s| {
                if let Some(s) = s {
                    let value = &mut s.report.gate_results[usize::from(!ok)];
                    *value = value.saturating_add(1);
                }
            });
        }
        pub(crate) fn current_result<T>(result: &crate::Result<T>) {
            let index = match result {
                Ok(_) => 0,
                Err(crate::Error::InvalidInput(_)) => 1,
                Err(crate::Error::InvalidState(_)) => 2,
                Err(crate::Error::Permission(_)) => 3,
                Err(crate::Error::StaleRevision { .. }) => 4,
                Err(crate::Error::Persistence(_)) => 5,
                Err(crate::Error::WorkerToolScopeConflict { .. }) => 6,
            };
            TRACE.with_borrow_mut(|s| {
                if let Some(s) = s {
                    let value = &mut s.report.current_results[index];
                    *value = value.saturating_add(1);
                }
            });
        }
    }
    pub(super) fn launch_boundary(returned: bool) {
        LAUNCH.with_borrow_mut(|hook| {
            if let Some(hook) = hook {
                hook(returned);
            }
        });
    }
    pub(super) fn lose_ack(revision: u64) -> bool {
        ACK.with(|v| {
            if v.get() == Some(revision) {
                v.set(None);
                true
            } else {
                false
            }
        })
    }
}
