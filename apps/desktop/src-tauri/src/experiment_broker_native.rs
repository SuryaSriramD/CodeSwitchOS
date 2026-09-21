//! Concrete construction stays inside the original desktop thread. There is no
//! path/owner injection entrypoint in the production broker.
use super::*;
use codeswitch_orchestrator::{
    codex_qualification_candidate::sidecar_v2::Codex01534SidecarQualificationRecipe,
    experiment_workspace::*,
    native_qualification_experiment::{
        ExperimentReservation, ExperimentReservationHistory, ReserveExperimentCommand,
        SyntheticExperimentFixture,
    },
    Actor, Error,
};
use codeswitch_storage::experiment_key::{
    experiment_signing_preflight, ExperimentSigningPreflightState,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::time::Instant;
const ERROR_DRAIN: Duration = Duration::from_secs(3);

pub(super) fn run(
    inputs: Inputs,
    broker: &DesktopExperimentBroker,
    ids: Identities,
    controls: Arc<Controls>,
    receiver: Receiver<Action>,
    request: PrepareExperiment,
) {
    // Keep resources in this scope until the original owner loop exits. The
    // key worker separately receives the genuine lock Arc from native owner.
    let preflight = catch_unwind(AssertUnwindSafe(|| {
        if controls.stop.is_cancelled() { return Err(ExperimentIssue::Stopped); }
        preflight_candidate(experiment_signing_preflight().state, &controls.stop, || {
        let helper = crate::managed_runtime_probe::packaged_helper(&std::env::current_exe().map_err(|_| ExperimentIssue::CandidateUnavailable)?, false).map_err(|_| ExperimentIssue::CandidateUnavailable)?;
        let runtime = codeswitch_providers::discovery::locate_codex_executable().ok_or(ExperimentIssue::CandidateUnavailable)?;
        let measured = codeswitch_providers::qualification::measure_launch_files_with_checkpoint(&runtime, &helper, || {
            if controls.stop.is_cancelled() { Err(codeswitch_providers::connection::inspection::InspectionError::MeasurementTimedOut) } else { Ok(()) }
        }).map_err(|_| ExperimentIssue::CandidateUnavailable)?;
        let recipe = Codex01534SidecarQualificationRecipe::fixed();
        let candidate = recipe.measure_candidate(measured).map_err(|_| ExperimentIssue::CandidateUnavailable)?;
        let comparison = candidate.comparison().clone();
        Ok((candidate, comparison))
        })
    })).unwrap_or(Err(ExperimentIssue::CandidateUnavailable));
    let candidate = match preflight {
        Ok(v) => v,
        Err(issue) => {
            broker.fail_before_owner(
                ids.experiment,
                ExperimentPhase::PreflightUnavailable,
                issue,
                None,
            );
            return;
        }
    };
    let command = ReserveExperimentCommand {
        command_id: request.command_id,
        expected_revision: request.expected_capacity_revision,
        actor: Actor::User,
        experiment_id: ids.experiment,
        volume_id: ids.volume,
        workspace_id: ids.workspace,
    };
    // This latch is deliberately one-way: even a failed call may have consumed
    // capacity. Never call reserve a second time or turn a read into a permit.
    let reservation = inputs.service.qualification_experiments().reserve(
        &inputs.session,
        &command,
        candidate.candidate(),
        &SyntheticExperimentFixture::boundary_canaries_v1(),
    );
    let (saved, permit) = match reservation {
        Ok(ExperimentReservation::Fresh { history, permit }) => (history, permit),
        Ok(ExperimentReservation::Existing(saved)) => {
            let evidence = reservation_evidence(&saved)
                .ok()
                .map(|r| ExperimentEvidence {
                    reservation: Some(r),
                    ..Default::default()
                });
            broker.fail_before_owner(
                ids.experiment,
                ExperimentPhase::HistoryOnly,
                ExperimentIssue::HistoricalReservation,
                evidence,
            );
            return;
        }
        Err(_) => {
            let evidence = history(&inputs.service, &inputs.session)
                .ok()
                .filter(|v| v.experiment_id == Some(ids.experiment))
                .map(|v| v.evidence);
            broker.fail_before_owner(
                ids.experiment,
                ExperimentPhase::ReservationUncertain,
                ExperimentIssue::ReservationUncertain,
                evidence,
            );
            return;
        }
    };
    let original = inputs.service.experiment_workspaces().begin_native(
        &inputs.session,
        permit,
        NativeExperimentResources::from_application_owner(
            inputs.directory,
            inputs.application_lock,
        ),
    );
    let owner = NativeOwner {
        original,
        reservation: *saved,
        intent_command: ids.intent,
        attempt: ids.attempt,
        intent_request: None,
        drain_deadline: None,
    };
    // No IPC completion occurs between receipt and retaining this original owner.
    drive(
        broker,
        ids.experiment,
        &controls,
        receiver,
        owner,
        Action::Prepare(request),
    );
}

struct NativeOwner<'a> {
    original: NativeExperimentWorkspaceOwner<'a>,
    reservation: ExperimentReservationHistory,
    intent_command: Uuid,
    attempt: Uuid,
    intent_request: Option<ExperimentExecutionIntentRequest>,
    drain_deadline: Option<Instant>,
}
impl RetainedOwner for NativeOwner<'_> {
    fn token(&self) -> VolumeCancellation {
        self.original.stop_token()
    }
    fn step(&mut self, action: &Action) -> Step {
        let result = match action {
            Action::Prepare(_) => self.prepare(),
            Action::Positive(r) => self.positive(r),
            Action::Restricted(r) => self.restricted(r),
        };
        match result {
            Ok(true) => Step::Complete,
            Ok(false) if self.drain_deadline.is_some_and(|at| Instant::now() >= at) => {
                self.original.request_stop();
                Step::Failed
            }
            Ok(false) => Step::Continue,
            Err(_) => {
                let (pending, claimed) = match action {
                    Action::Prepare(_) => (
                        self.original.persistence_pending()
                            || self.original.configuration_persistence_pending()
                            || self.original.execution_intent_persistence_pending(),
                        false,
                    ),
                    Action::Positive(_) => (
                        self.original.positive_control_persistence_pending(),
                        self.original.positive_control_record().is_some_and(|v| {
                            v.record.phase == ExperimentPositiveControlPhase::LaunchClaimed
                        }),
                    ),
                    Action::Restricted(_) => (
                        self.original.restricted_canary_persistence_pending(),
                        self.original.restricted_canary_record().is_some_and(|v| {
                            v.record.phase == ExperimentRestrictedCanaryPhase::SequenceClaimed
                        }),
                    ),
                };
                failed_step(
                    pending,
                    claimed,
                    &mut self.drain_deadline,
                    &self.original.stop_token(),
                    Instant::now(),
                )
            }
        }
    }
    fn evidence(&self) -> Result<ExperimentEvidence, ()> {
        Ok(ExperimentEvidence {
            reservation: Some(reservation_evidence(&self.reservation)?),
            preparation: self.original.record().map(workspace_evidence).transpose()?,
            configuration: self
                .original
                .configuration_record()
                .map(configuration_evidence)
                .transpose()?,
            intent: self
                .original
                .execution_intent_record()
                .map(intent_evidence)
                .transpose()?,
            positive: self
                .original
                .positive_control_record()
                .map(positive_evidence)
                .transpose()?,
            restricted: self
                .original
                .restricted_canary_record()
                .map(restricted_evidence)
                .transpose()?,
        })
    }
}
impl NativeOwner<'_> {
    fn prepare(&mut self) -> codeswitch_orchestrator::Result<bool> {
        if self.original.persistence_pending()
            || self
                .original
                .record()
                .is_none_or(|r| r.record.phase != ExperimentWorkspacePhase::PreparedEvidence)
        {
            let r = self.original.advance()?;
            if matches!(
                r.record.phase,
                ExperimentWorkspacePhase::ReconciliationRequired
                    | ExperimentWorkspacePhase::StoppedBeforeEffects
            ) {
                return Err(stopped());
            }
            return Ok(false);
        }
        if self.original.configuration_persistence_pending()
            || self
                .original
                .configuration_record()
                .is_none_or(|r| r.record.phase != ExperimentConfigurationPhase::StagedEvidence)
        {
            let r = self.original.advance_configuration()?;
            if matches!(
                r.record.phase,
                ExperimentConfigurationPhase::ReconciliationRequired
                    | ExperimentConfigurationPhase::StoppedBeforeStaging
            ) {
                return Err(stopped());
            }
            return Ok(false);
        }
        if self.intent_request.is_none() {
            let config = self.original.configuration_record().ok_or_else(stopped)?;
            self.intent_request = Some(ExperimentExecutionIntentRequest {
                command_id: self.intent_command,
                attempt_id: self.attempt,
                expected_configuration_revision: config.record.revision,
                expected_binding_digest: config.record.binding.binding_digest.clone(),
            });
        }
        let r = self
            .original
            .prepare_execution_intent(self.intent_request.as_ref().ok_or_else(stopped)?)?;
        if r.record.phase != ExperimentExecutionIntentPhase::Intent || r.record.stop_requested {
            return Err(stopped());
        }
        Ok(true)
    }
    fn positive(
        &mut self,
        request: &ExperimentPositiveControlRequest,
    ) -> codeswitch_orchestrator::Result<bool> {
        if self.original.positive_control_record().is_none()
            || self.original.positive_control_persistence_pending()
        {
            self.original.request_positive_control(request)?;
        } else {
            self.original.advance_positive_control()?;
        }
        match self
            .original
            .positive_control_record()
            .map(|r| r.record.phase)
        {
            Some(ExperimentPositiveControlPhase::Observed) => Ok(true),
            Some(ExperimentPositiveControlPhase::LaunchClaimed) | None => Ok(false),
            _ => Err(stopped()),
        }
    }
    fn restricted(
        &mut self,
        request: &ExperimentRestrictedCanaryRequest,
    ) -> codeswitch_orchestrator::Result<bool> {
        if self.original.restricted_canary_record().is_none()
            || self.original.restricted_canary_persistence_pending()
        {
            self.original.request_restricted_canary(request)?;
        } else {
            self.original.advance_restricted_canary()?;
        }
        match self
            .original
            .restricted_canary_record()
            .map(|r| r.record.phase)
        {
            Some(ExperimentRestrictedCanaryPhase::Observed) => Ok(true),
            Some(ExperimentRestrictedCanaryPhase::SequenceClaimed) | None => Ok(false),
            _ => Err(stopped()),
        }
    }
}
fn stopped() -> Error {
    Error::Permission("Original experiment stage is unavailable".into())
}
fn digest(v: &impl Serialize) -> Result<String, ()> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(v).map_err(|_| ())?)
    ))
}
fn evidence(
    record: &impl Serialize,
    revision: u64,
    phase: EvidencePhase,
    command: &str,
    event: &str,
    sequence: u64,
) -> Result<StageEvidence, ()> {
    if command.len() > 256 || event.len() > 36 || sequence == 0 || revision == 0 {
        return Err(());
    }
    Ok(StageEvidence {
        revision,
        phase,
        command_id: command.into(),
        event_id: event.into(),
        event_sequence: sequence,
        record_digest: digest(record)?,
    })
}
fn reservation_evidence(v: &ExperimentReservationHistory) -> Result<StageEvidence, ()> {
    evidence(
        &v.record,
        v.record.revision,
        EvidencePhase::Reserved,
        &v.source.command_id,
        &v.source.event_id,
        v.source.event_sequence,
    )
}
fn workspace_evidence(v: &ExperimentWorkspaceHistory) -> Result<StageEvidence, ()> {
    use ExperimentWorkspacePhase::*;
    let phase = match v.record.phase {
        Intent => EvidencePhase::Intent,
        AllocationStarted => EvidencePhase::AllocationStarted,
        AllocationObserved => EvidencePhase::AllocationObserved,
        PreparationStarted => EvidencePhase::PreparationStarted,
        PreparedEvidence => EvidencePhase::Prepared,
        ReconciliationRequired => EvidencePhase::ReconciliationRequired,
        StoppedBeforeEffects => EvidencePhase::Stopped,
    };
    evidence(
        &v.record,
        v.record.revision,
        phase,
        &v.command_id,
        &v.event_id,
        v.event_sequence,
    )
}
fn configuration_evidence(v: &ExperimentConfigurationHistory) -> Result<StageEvidence, ()> {
    use ExperimentConfigurationPhase::*;
    let phase = match v.record.phase {
        Intent => EvidencePhase::Intent,
        StagingStarted => EvidencePhase::StagingStarted,
        StagedEvidence => EvidencePhase::Staged,
        StoppedBeforeStaging => EvidencePhase::Stopped,
        ReconciliationRequired => EvidencePhase::ReconciliationRequired,
    };
    evidence(
        &v.record,
        v.record.revision,
        phase,
        &v.command_id,
        &v.event_id,
        v.event_sequence,
    )
}
fn intent_evidence(v: &ExperimentExecutionIntentHistory) -> Result<StageEvidence, ()> {
    evidence(
        &v.record,
        v.record.revision,
        if v.record.phase == ExperimentExecutionIntentPhase::Intent {
            EvidencePhase::Intent
        } else {
            EvidencePhase::Stopped
        },
        &v.command_id,
        &v.event_id,
        v.event_sequence,
    )
}
fn positive_evidence(v: &ExperimentPositiveControlHistory) -> Result<StageEvidence, ()> {
    use ExperimentPositiveControlPhase::*;
    let phase = match v.record.phase {
        LaunchClaimed => EvidencePhase::Claimed,
        Observed => EvidencePhase::Observed,
        StoppedBeforeLaunch => EvidencePhase::Stopped,
        ReconciliationRequired => EvidencePhase::ReconciliationRequired,
    };
    evidence(
        &v.record,
        v.record.revision,
        phase,
        &v.command_id,
        &v.event_id,
        v.event_sequence,
    )
}
fn restricted_evidence(v: &ExperimentRestrictedCanaryHistory) -> Result<StageEvidence, ()> {
    use ExperimentRestrictedCanaryPhase::*;
    let phase = match v.record.phase {
        SequenceClaimed => EvidencePhase::Claimed,
        Observed => EvidencePhase::Observed,
        StoppedBeforeLaunch => EvidencePhase::Stopped,
        ReconciliationRequired => EvidencePhase::ReconciliationRequired,
    };
    evidence(
        &v.record,
        v.record.revision,
        phase,
        &v.command_id,
        &v.event_id,
        v.event_sequence,
    )
}
pub(super) fn history(
    service: &CoordinatorService,
    session: &CoreSession,
) -> Result<ExperimentHistory, ()> {
    let reservation = service
        .qualification_experiments()
        .snapshot(session)
        .map_err(|_| ())?;
    let mut result = ExperimentHistory {
        read_core: session.instance(),
        read_generation: session.generation(),
        experiment_id: None,
        volume_id: None,
        workspace_id: None,
        originating_core: None,
        originating_generation: None,
        evidence: ExperimentEvidence::default(),
        execution_available: false,
    };
    let Some(reserved) = reservation.reserved else {
        return Ok(result);
    };
    let id = reserved.record.identity.experiment_id;
    result.experiment_id = Some(id);
    result.volume_id = Some(reserved.record.identity.volume_id);
    result.workspace_id = Some(reserved.record.identity.workspace_id);
    result.originating_core = Some(reserved.record.originating_core);
    result.originating_generation = Some(reserved.record.originating_generation);
    let service = service.experiment_workspaces();
    result.evidence = ExperimentEvidence {
        reservation: Some(reservation_evidence(&reserved)?),
        preparation: service
            .snapshot(session, id)
            .map_err(|_| ())?
            .as_ref()
            .map(workspace_evidence)
            .transpose()?,
        configuration: service
            .configuration_snapshot(session, id)
            .map_err(|_| ())?
            .as_ref()
            .map(configuration_evidence)
            .transpose()?,
        intent: service
            .execution_intent_snapshot(session, id)
            .map_err(|_| ())?
            .as_ref()
            .map(intent_evidence)
            .transpose()?,
        positive: service
            .positive_control_snapshot(session, id)
            .map_err(|_| ())?
            .as_ref()
            .map(positive_evidence)
            .transpose()?,
        restricted: service
            .restricted_canary_snapshot(session, id)
            .map_err(|_| ())?
            .as_ref()
            .map(restricted_evidence)
            .transpose()?,
    };
    Ok(result)
}

// Pure gate shared by real measured candidates and data-only unit fixtures.
fn preflight_candidate<T>(
    signing: ExperimentSigningPreflightState,
    stop: &VolumeCancellation,
    measure: impl FnOnce() -> Result<
        (
            T,
            codeswitch_orchestrator::codex_qualification_candidate::CandidateRuntimeComparison,
        ),
        ExperimentIssue,
    >,
) -> Result<T, ExperimentIssue> {
    if stop.is_cancelled() {
        return Err(ExperimentIssue::Stopped);
    }
    if signing != ExperimentSigningPreflightState::MetadataCompatibleUnverified {
        return Err(ExperimentIssue::SigningUnavailable);
    }
    let (candidate, comparison) = measure()?;
    if !comparison.matches_historical_sha256 || !comparison.matches_historical_size {
        return Err(ExperimentIssue::CandidateMismatch);
    }
    if stop.is_cancelled() {
        return Err(ExperimentIssue::Stopped);
    }
    Ok(candidate)
}
// A persistence error during a live current-source read is not an immutable
// pending ACK. Keep servicing the same claimed stage after Stop so its existing
// bounded cancellation/drain can finish. Never re-request a claim or input.
fn failed_step(
    pending: bool,
    claimed: bool,
    deadline: &mut Option<Instant>,
    stop: &VolumeCancellation,
    now: Instant,
) -> Step {
    if pending {
        return Step::Persistence;
    }
    stop.cancel();
    if claimed {
        let end = deadline.get_or_insert(now + ERROR_DRAIN);
        if now < *end {
            return Step::Continue;
        }
    }
    Step::Failed
}

#[cfg(test)]
mod tests {
    use super::*;
    use codeswitch_orchestrator::codex_qualification_candidate::CandidateRuntimeComparison;
    fn comparison(hash: bool, size: bool) -> CandidateRuntimeComparison {
        CandidateRuntimeComparison {
            matches_historical_sha256: hash,
            matches_historical_size: size,
            runtime_version_observed: false,
            executed_image_observed: false,
            permission_enforcement_observed: false,
        }
    }
    #[test]
    fn live_read_failure_keeps_draining_without_rearming_deadline_or_claim() {
        let stop = VolumeCancellation::default();
        let now = Instant::now();
        let mut deadline = None;
        assert_eq!(
            failed_step(false, true, &mut deadline, &stop, now),
            Step::Continue
        );
        assert!(stop.is_cancelled());
        let original = deadline;
        assert_eq!(
            failed_step(
                false,
                true,
                &mut deadline,
                &stop,
                now + Duration::from_secs(1)
            ),
            Step::Continue
        );
        assert_eq!(deadline, original);
        assert_eq!(
            failed_step(false, true, &mut deadline, &stop, now + ERROR_DRAIN),
            Step::Failed
        );
        assert_eq!(deadline, original);
        assert_eq!(
            failed_step(true, true, &mut deadline, &stop, now + ERROR_DRAIN),
            Step::Persistence
        );
        assert_eq!(
            failed_step(false, false, &mut deadline, &stop, now),
            Step::Failed
        );
    }
    #[test]
    fn unavailable_signing_and_prior_stop_never_reach_file_measurement() {
        let stop = VolumeCancellation::default();
        assert_eq!(
            preflight_candidate::<()>(
                ExperimentSigningPreflightState::KnownUnavailable,
                &stop,
                || panic!("must not measure")
            ),
            Err(ExperimentIssue::SigningUnavailable)
        );
        stop.cancel();
        assert_eq!(
            preflight_candidate::<()>(
                ExperimentSigningPreflightState::MetadataCompatibleUnverified,
                &stop,
                || panic!("must not measure")
            ),
            Err(ExperimentIssue::Stopped)
        );
    }
    #[test]
    fn both_runtime_hash_and_size_are_required_before_candidate_can_leave_preflight() {
        for (hash, size) in [(false, true), (true, false), (false, false)] {
            assert_eq!(
                preflight_candidate(
                    ExperimentSigningPreflightState::MetadataCompatibleUnverified,
                    &VolumeCancellation::default(),
                    || Ok(((), comparison(hash, size)))
                ),
                Err(ExperimentIssue::CandidateMismatch)
            );
        }
        let stop = VolumeCancellation::default();
        assert_eq!(
            preflight_candidate(
                ExperimentSigningPreflightState::MetadataCompatibleUnverified,
                &stop,
                || {
                    stop.cancel();
                    Ok(((), comparison(true, true)))
                }
            ),
            Err(ExperimentIssue::Stopped)
        );
    }
}
