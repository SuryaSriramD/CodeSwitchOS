//! Reviewer accounting is a distinct subject: it has no conversation, copy or
//! writer. An aggregate is historical capacity, never a reconstructed permit.
use super::*;
use codeswitch_providers::ProviderKind;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewerCapacity {
    pub project_id: Uuid,
    pub provider: ProviderKind,
    pub account_fingerprint: String,
    pub active: u64,
    pub total: u64,
}
impl ReviewerCapacity {
    fn key(&self) -> Result<String> {
        Ok(hash(
            &serde_json::to_vec(&(
                "CodeSwitchOS/reviewer-capacity/v1",
                self.project_id,
                self.provider,
                &self.account_fingerprint,
            ))
            .map_err(persistence)?,
        ))
    }
    pub(crate) fn validate(&self, key: &str) -> Result<()> {
        if self.project_id.is_nil()
            || self.account_fingerprint.is_empty()
            || self.account_fingerprint.len() > 4096
            || self.active > self.total
            || self.total == 0
            || self.key()? != key
        {
            return Err(denied("Reviewer capacity evidence is invalid"));
        }
        Ok(())
    }
}
/// Only an already policy-checked native producer may prepare these counters;
/// the storage publisher compares the original admission revision atomically
/// with the job, quota, global slot and raw attempt UUID. No standalone write.
pub(super) fn reserve_capacity(
    snapshot: &mut AdmissionSnapshot,
    project: Uuid,
    connection: &ConnectionBinding,
) -> Result<()> {
    let candidate = ReviewerCapacity {
        project_id: project,
        provider: connection.provider,
        account_fingerprint: connection.account_fingerprint.clone(),
        active: 0,
        total: 0,
    };
    let key = candidate.key()?;
    let current = snapshot.reviewer_capacity.entry(key).or_insert(candidate);
    current.active = current
        .active
        .checked_add(1)
        .ok_or_else(|| denied("Reviewer capacity overflowed"))?;
    current.total = current
        .total
        .checked_add(1)
        .ok_or_else(|| denied("Reviewer lifetime count overflowed"))?;
    Ok(())
}

/// Native subject selection, deliberately without a conversation/turn or writer.
/// It is neither a renderer DTO nor a restricted runtime registration.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LearningReview {
    pub project_id: Uuid,
    pub job_id: Uuid,
    pub expected_job_revision: u64,
    pub settings_revision: u64,
    pub lifecycle_generation: u64,
    pub manifest_digest: String,
    pub profile_id: Uuid,
    pub policy_revision: u64,
    pub connection: ConnectionBinding,
}
impl crate::service::CoordinatorService {
    /// Actual native reservation producer. This spends quota/identity only after
    /// current opt-in, source, account, billing, policy and restricted profile
    /// checks. It does not launch a process, send input or reconstruct a permit.
    /// A desktop scheduler must retain its original runtime/activity owner when
    /// invoking this fixed method; actual outbound execution is a separate gate.
    pub fn reserve_learning_review_attempt(
        &self,
        session: &CoreSession,
        subject: &LearningReview,
    ) -> Result<codeswitch_storage::ReviewerAttemptReservation> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        self.reserve_learning_review_attempt_with_dispatch(session, subject, &gate)
    }
    pub(crate) fn reserve_learning_review_attempt_with_dispatch(
        &self,
        session: &CoreSession,
        subject: &LearningReview,
        gate: &codeswitch_storage::DispatchGuard<'_>,
    ) -> Result<codeswitch_storage::ReviewerAttemptReservation> {
        self.store
            .validate_dispatch_guard(gate)
            .map_err(persistence)?;
        let admission =
            AdmissionService::with_runtime_policy_trust(&self.store, self.runtime_policy_trust);
        let execution = admission.current_core(session)?;
        let mut guards = crate::learning_review::registered(self, session, subject.project_id)?;
        // Disabled learning exits before evidence preparation or model work.
        let settings = crate::learning_review::settings(self, gate, subject.project_id)?
            .ok_or_else(|| denied("Learning settings are unavailable"))?;
        if !settings.enabled || settings.revision != subject.settings_revision {
            return Err(denied(
                "Automatic learning is disabled or its selection changed",
            ));
        }
        // Foreground/unresolved native owners take priority. This comparison is
        // committed against the same exact Core revision as the reservation.
        if execution
            .runs
            .values()
            .any(|r| r.lease.state != LeaseState::Released)
            || execution
                .direct_chat_runs
                .values()
                .any(|r| !r.finished || r.leases.iter().any(|l| l.state != LeaseState::Released))
            || execution
                .supervisor_runs
                .values()
                .any(|r| r.state != SupervisorRunState::Closed)
        {
            return Err(denied("Foreground or unresolved inference has priority"));
        }
        let job = crate::learning_review::read_job(self, gate, subject.project_id, subject.job_id)?;
        if job.revision != subject.expected_job_revision
            || job.evidence_digest != subject.manifest_digest
            || job.lifecycle_generation != subject.lifecycle_generation
            || job.attempt.is_some()
            || job.phase != crate::learning_review::ReviewPhase::Queued
        {
            return Err(denied(
                "Original reviewer selection changed or was already reserved",
            ));
        }
        let mut snapshot = admission.snapshot()?;
        let profile = eligible_profile(
            &self.store,
            &snapshot,
            subject.profile_id,
            &subject.connection,
            AdmissionRole::LearningReview,
        )?
        .clone();
        let reference = profile
            .qualification
            .as_ref()
            .ok_or_else(|| denied("A genuine restricted reviewer qualification is required"))?;
        let readiness = crate::qualification::QualificationService::new(&self.store)
            .inspect(session, reference.id)?;
        if !readiness.execution_eligible
            || readiness.record.binding.role != AdmissionRole::LearningReview
            || !readiness.record.binding.enabled_surfaces.is_empty()
            || profile.workspace_write
            || readiness.record.binding.project_id != subject.project_id
            || readiness.record.binding.policy_revision != subject.policy_revision
            || readiness.record.measurement_digest != reference.measurement_digest
            || profile.charge_exposure != ChargeExposure::SubscriptionOnly
        {
            return Err(denied(
                "Restricted reviewer qualification is absent, changed or allows tools",
            ));
        }
        let policy = eligible_policy(
            &snapshot,
            subject.project_id,
            subject.policy_revision,
            subject.profile_id,
            InferenceMode::Unattended,
        )?;
        check_capacity(&snapshot, policy, &subject.connection)?;
        guards.push(admission.validate_connection(&subject.connection)?);
        guards.extend(crate::qualification::profile_guard(&self.store, &profile)?);
        let (runtime_policy, runtime_guard) = crate::runtime_policy::storage::bind_guarded(
            &self.store,
            gate,
            self.runtime_policy_trust,
            subject.connection.provider,
            &subject.connection.runtime_version,
            crate::runtime_policy::PolicyAuthMode::ProviderSubscription,
        )?;
        guards.push(runtime_guard);
        admit_inference(
            &InferenceRequest {
                provider: subject.connection.provider,
                turn_id: subject.job_id.to_string(),
                account_id: subject.connection.id.to_string(),
                binding_revision: subject.connection.generation,
                mode: InferenceMode::Unattended,
                now_ms: now_ms(),
                acknowledgment: None,
            },
            &BillingEvidence {
                provider: subject.connection.provider,
                account_id: subject.connection.id.to_string(),
                binding_revision: subject.connection.generation,
                authentication: AuthenticationMode::ProviderSubscription,
                charge_exposure: profile.charge_exposure,
                credential_precedence_verified: true,
                native_profile_qualified: true,
            },
        )
        .map_err(|e| denied(&e.to_string()))?;
        let budget = self.store.evidence_read_budget(gate).map_err(persistence)?;
        let source = crate::learning::native::resolve(self, subject.project_id, &job.evidence.pin)?;
        let decoded: serde_json::Value =
            serde_json::from_str(&source.context).map_err(persistence)?;
        let redacted = serde_json::to_string(&codeswitch_storage::redact_value(&decoded))
            .map_err(persistence)?;
        if source.context_digest != job.evidence.source_digest
            || redacted != job.evidence.redacted_context
        {
            return Err(denied(
                "Original reviewer evidence changed or became unavailable",
            ));
        }
        budget.check().map_err(persistence)?;
        codeswitch_storage::screen_bytes(redacted.as_bytes()).map_err(persistence)?;
        let binding = serde_json::json!({"subject":"learningReview","selection":subject,"coreInstance":session.instance(),"coreGeneration":session.generation(),"profile":profile,"signedPolicy":runtime_policy,"deadlineSeconds":crate::learning_review::REVIEW_DEADLINE_SECONDS,"mode":"unattended","authentication":"providerSubscription","tools":[],"promotionAllowed":false});
        let policy_digest = hash(&serde_json::to_vec(&binding).map_err(persistence)?);
        reserve_capacity(&mut snapshot, subject.project_id, &subject.connection)?;
        let revision = snapshot.revision;
        snapshot.revision = revision
            .checked_add(1)
            .ok_or_else(|| denied("Admission revision overflowed"))?;
        snapshot.last_command_digest = policy_digest.clone();
        let lifecycle =
            crate::project_lifecycle::active_project_fence(&self.store, subject.project_id)?;
        if lifecycle.generation != subject.lifecycle_generation {
            return Err(denied("Reviewer lifecycle changed"));
        }
        guards
            .retain(|g| g.key != crate::execution::KEY && g.key != lifecycle.projection_guard.key);
        let spec = codeswitch_storage::ReviewerReservationSpec {
            project: subject.project_id,
            job: subject.job_id,
            expected_job_revision: subject.expected_job_revision,
            expected_settings_revision: subject.settings_revision,
            policy_digest,
            admission_binding: binding,
            core_guard: ProjectionGuard {
                key: crate::execution::KEY.into(),
                expected_revision: execution.revision,
            },
            lifecycle_guard: lifecycle.projection_guard,
            guards: crate::worker_repository_input::unique_guards(guards)?,
            admission_update: codeswitch_storage::ProjectionUpdate {
                key: KEY.into(),
                expected_revision: revision,
                value: serde_json::to_value(snapshot).map_err(persistence)?,
            },
        };
        self.store
            .reserve_reviewer_attempt_with_dispatch(gate, &spec)
            .map_err(persistence)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn connection() -> ConnectionBinding {
        ConnectionBinding {
            id: Uuid::new_v4(),
            generation: 1,
            provider: ProviderKind::Codex,
            account_fingerprint: "original-account".into(),
            runtime_version: "fixture".into(),
            configuration_digest: "a".repeat(64),
        }
    }
    #[test]
    fn shared_limits_include_reviewer_and_reconnect_does_not_reattribute_history() {
        let project = Uuid::new_v4();
        let original = connection();
        let mut snapshot = AdmissionSnapshot::default();
        let policy = ProjectAdmissionPolicy {
            project_id: project,
            revision: 1,
            allowed_profiles: BTreeSet::new(),
            allow_unattended: true,
            max_active_attempts: 1,
            max_total_attempts: 2,
        };
        snapshot.account_limits.insert(
            original.id,
            AccountAttemptLimit {
                connection_id: original.id,
                max_active_attempts: 1,
                max_total_attempts: 2,
            },
        );
        assert!(check_capacity(&snapshot, &policy, &original).is_ok());
        reserve_capacity(&mut snapshot, project, &original).unwrap();
        assert!(check_capacity(&snapshot, &policy, &original).is_err());
        assert_eq!(usage(&snapshot, Some(project), None).unwrap(), (1, 1));
        let mut reconnected = original.clone();
        reconnected.id = Uuid::new_v4();
        reconnected.generation = 2;
        assert_eq!(usage(&snapshot, None, Some(&reconnected)).unwrap(), (1, 1));
        reconnected.account_fingerprint = "replacement-account".into();
        assert_eq!(usage(&snapshot, None, Some(&reconnected)).unwrap(), (0, 0));
        assert_eq!(usage(&snapshot, Some(project), None).unwrap(), (1, 1));
    }
    #[test]
    fn empty_aggregate_preserves_old_bytes_and_invalid_or_overflow_counts_refuse() {
        let mut snapshot = AdmissionSnapshot::default();
        assert!(serde_json::to_value(&snapshot)
            .unwrap()
            .get("reviewerCapacity")
            .is_none());
        let project = Uuid::new_v4();
        let connection = connection();
        reserve_capacity(&mut snapshot, project, &connection).unwrap();
        let copy: AdmissionSnapshot =
            serde_json::from_slice(&serde_json::to_vec(&snapshot).unwrap()).unwrap();
        assert_eq!(usage(&copy, None, None).unwrap(), (1, 1));
        let first = snapshot.reviewer_capacity.values_mut().next().unwrap();
        first.active = 2;
        assert!(usage(&snapshot, None, None).is_err());
        let first = snapshot.reviewer_capacity.values_mut().next().unwrap();
        first.active = u64::MAX;
        first.total = u64::MAX;
        assert!(reserve_capacity(&mut snapshot, project, &connection).is_err());
    }
}
