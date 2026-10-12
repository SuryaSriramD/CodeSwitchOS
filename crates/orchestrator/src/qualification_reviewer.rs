//! Enrollment for a distinct no-tool reviewer. This module consumes actual
//! qualification; it does not produce or accept substitute evidence.
use super::*;
use codeswitch_providers::session::SessionAccess;
/// Native-only retained exact launch. No Deserialize or history constructor.
pub struct QualifiedReviewerRegistration {
    reference: QualificationReference,
    project: Uuid,
    policy: u64,
    profile: Uuid,
    connection: ConnectionBinding,
    launch: WorkerLaunchConfiguration,
}
impl QualifiedReviewerRegistration {
    pub fn project_id(&self) -> Uuid {
        self.project
    }
    pub fn profile_id(&self) -> Uuid {
        self.profile
    }
    pub(crate) fn policy_revision(&self) -> u64 {
        self.policy
    }
    pub(crate) fn connection(&self) -> &ConnectionBinding {
        &self.connection
    }
    pub(crate) fn launch(&self) -> &WorkerLaunchConfiguration {
        &self.launch
    }
    pub(crate) fn reference(&self) -> &QualificationReference {
        &self.reference
    }
}
fn restricted(record: &QualificationRecord, launch: &WorkerLaunchConfiguration) -> Result<()> {
    if record.binding.role != AdmissionRole::LearningReview
        || record.binding.connection.provider != ProviderKind::Codex
        || !record.binding.enabled_surfaces.is_empty()
        || record.binding.workspace_write
        || launch.profile.access() != SessionAccess::ReadOnly
        || !launch.profile.has_learning_review_v1()
        || launch.profile.has_supervisor_reads_v1()
        || launch.profile.has_worker_context_reads_v1()
        || launch.profile.has_codex_worker_input_answers_v1()
        || launch.policy.max_runtime_ms > 120_000
        || launch.policy.io_mode != codeswitch_runner::RunnerIoMode::Duplex
    {
        return Err(denied(
            "Reviewer requires the exact qualified no-tool, no-writer profile",
        ));
    }
    Ok(())
}
impl QualificationService<'_> {
    /// Full native gates must already be satisfied for this exact launch. The
    /// existing file-only producer cannot reach this positive enrollment path.
    pub fn enroll_reviewer(
        &self,
        session: &CoreSession,
        id: Uuid,
        command: &str,
        admission_revision: u64,
        launch: WorkerLaunchConfiguration,
    ) -> Result<QualifiedReviewerRegistration> {
        valid_command(command)?;
        let ready = self.inspect(session, id)?;
        if !ready.execution_eligible {
            return Err(denied("Restricted reviewer qualification is incomplete"));
        }
        self.match_launch(&ready.record, &launch)?;
        restricted(&ready.record, &launch)?;
        let binding = &ready.record.binding;
        let reference = QualificationReference {
            id,
            measurement_digest: ready.record.measurement_digest.clone(),
        };
        let profile = NativeExecutionProfile {
            id: binding.profile_id,
            connection: binding.connection.clone(),
            role: AdmissionRole::LearningReview,
            profile_hash: binding.protocol_digest.clone(),
            // Full readiness includes actual credential precedence and the
            // subscription billing gate; file measurements cannot imply either.
            charge_exposure: ChargeExposure::SubscriptionOnly,
            expires_at_ms: ready.record.expires_at_ms,
            credential_precedence_evidence: id,
            containment_evidence: id,
            runtime_profile_evidence: id,
            revoked: false,
        };
        let observation = NativeProfileObservation::observed_launch(
            profile,
            &launch.profile,
            &launch.command,
            &launch.policy,
        )?
        .with_qualification(reference.clone());
        AdmissionService::new(self.store).record_profile(
            session,
            command,
            admission_revision,
            observation,
        )?;
        let owner = QualifiedReviewerRegistration {
            reference,
            project: binding.project_id,
            policy: binding.policy_revision,
            profile: binding.profile_id,
            connection: binding.connection.clone(),
            launch,
        };
        self.validate_reviewer_registration(session, &owner)?;
        Ok(owner)
    }
    pub fn validate_reviewer_registration(
        &self,
        session: &CoreSession,
        owner: &QualifiedReviewerRegistration,
    ) -> Result<()> {
        let ready = self.inspect(session, owner.reference.id)?;
        let binding = &ready.record.binding;
        if !ready.execution_eligible
            || ready.record.measurement_digest != owner.reference.measurement_digest
            || binding.project_id != owner.project
            || binding.policy_revision != owner.policy
            || binding.profile_id != owner.profile
            || binding.connection != owner.connection
        {
            return Err(denied("Original reviewer qualification changed"));
        }
        self.match_launch(&ready.record, &owner.launch)?;
        restricted(&ready.record, &owner.launch)?;
        let snapshot = AdmissionService::new(self.store).snapshot()?;
        let profile = snapshot.profiles.get(&owner.profile).ok_or_else(invalid)?;
        if profile.qualification.as_ref() != Some(&owner.reference)
            || profile.charge_exposure != ChargeExposure::SubscriptionOnly
        {
            return Err(denied("Original reviewer profile changed"));
        }
        validate_registered_profile(self.store, profile)
    }
}
