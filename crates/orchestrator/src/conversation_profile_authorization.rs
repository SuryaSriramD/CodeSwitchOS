//! Explicitly authorize one already-qualified ordinary provider template.
//! This changes only the allowlist/revision. It neither qualifies a runtime nor
//! creates an inference permit, changes finite limits, or approves unknown spend.
use super::*;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationProfileAuthorizationView {
    pub id: Uuid,
    pub project_id: Uuid,
    pub project_name: String,
    pub working_copy_id: String,
    pub provider: ProviderKind,
    pub account_label: Option<String>,
    pub account_fingerprint: String,
    pub runtime_version: String,
    pub runtime_sha256: String,
    pub policy_profile_id: Uuid,
    pub policy_revision: u64,
    pub project_limits: ConversationAttemptLimits,
    pub account_limits: ConversationAttemptLimits,
    pub allow_unattended: bool,
}

/// The renderer receives only the view. This sealed live challenge is retained
/// by the native owner and cannot be reconstructed from a historical receipt.
pub struct ConversationProfileAuthorization {
    view: ConversationProfileAuthorizationView,
    request_digest: String,
    profile_digest: String,
    configuration_digest: String,
    replacement_profile_id: Uuid,
    core_instance: Uuid,
    core_generation: u64,
    expires_at_ms: u64,
}
impl ConversationProfileAuthorization {
    pub(crate) fn retained_bytes(&self) -> Result<usize> {
        let bytes = serde_json::to_vec(&(
            &self.view,
            &self.request_digest,
            &self.profile_digest,
            &self.configuration_digest,
            self.replacement_profile_id,
            self.core_instance,
            self.core_generation,
            self.expires_at_ms,
        ))
        .map_err(persistence)?
        .len();
        bytes
            .checked_add(std::mem::size_of::<Self>())
            .ok_or_else(|| denied("Original provider consent exceeds its custody budget"))
    }
    fn original_identity(&self) -> Result<(String, String)> {
        let command = format!("conversation-profile-consent:{}", self.view.id);
        let digest = hash(
            &serde_json::to_vec(&(
                "conversationProfileAuthorizationV1",
                &self.view,
                &self.request_digest,
                &self.profile_digest,
                &self.configuration_digest,
                self.replacement_profile_id,
                self.core_instance,
                self.core_generation,
                self.expires_at_ms,
            ))
            .map_err(persistence)?,
        );
        Ok((command, digest))
    }
    pub fn view(&self) -> &ConversationProfileAuthorizationView {
        &self.view
    }
}

impl CoordinatorService {
    pub fn prepare_conversation_profile_authorization(
        &self,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
    ) -> Result<Option<ConversationProfileAuthorization>> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        self.prepare_conversation_profile_authorization_with_dispatch(
            &gate, session, owners, request,
        )
    }
    pub(crate) fn prepare_conversation_profile_authorization_with_dispatch(
        &self,
        gate: &codeswitch_storage::DispatchGuard,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
    ) -> Result<Option<ConversationProfileAuthorization>> {
        self.store
            .validate_dispatch_guard(gate)
            .map_err(persistence)?;
        let (project, binding) = self.conversation_consent_owner(session, owners, request)?;
        let profile = self.load_conversation_profile(session, request.profile_id)?;
        if request.purpose != ConversationPurpose::DirectedTurn
            || !profile.purposes.contains(&request.purpose)
            || profile.working_directory.canonical_path != owners.writer.root_path
            || profile.charge_exposure == ChargeExposure::Metered
        {
            return Err(denied(
                "Only a qualified directed conversation can request provider authorization",
            ));
        }
        let snapshot = AdmissionService::new(&self.store).snapshot()?;
        let policy = snapshot
            .policies
            .get(&project)
            .ok_or_else(|| denied("Complete initial finite project setup first"))?;
        if policy.revision != profile.policy_revision {
            return Err(denied(
                "The qualified launch is bound to a different policy revision",
            ));
        }
        if policy.allowed_profiles.contains(&profile.policy_profile_id) {
            return Ok(None);
        }
        if policy.allowed_profiles.len() >= 64 {
            return Err(denied(
                "The project provider-profile limit has been reached",
            ));
        }
        let limits = snapshot
            .account_limits
            .get(&profile.connection.id)
            .ok_or_else(|| {
                denied("Complete finite account setup before authorizing this provider")
            })?;
        validate_limits(policy.max_active_attempts, policy.max_total_attempts)?;
        validate_limits(limits.max_active_attempts, limits.max_total_attempts)?;
        let connection = self
            .connections()?
            .connections
            .into_iter()
            .find(|connection| connection.id == profile.connection.id.to_string())
            .ok_or_else(|| denied("Current app account binding is unavailable"))?;
        let project_name = self
            .project_catalog(session)?
            .projects
            .into_iter()
            .find(|entry| entry.id == project.to_string())
            .ok_or_else(|| denied("Project is no longer registered"))?
            .name;
        Ok(Some(ConversationProfileAuthorization {
            view: ConversationProfileAuthorizationView {
                id: Uuid::new_v4(),
                project_id: project,
                project_name,
                working_copy_id: binding.working_copy_id,
                provider: profile.connection.provider,
                account_label: connection.account_label,
                account_fingerprint: profile.connection.account_fingerprint.clone(),
                runtime_version: profile.connection.runtime_version.clone(),
                runtime_sha256: profile.runtime.sha256.clone(),
                policy_profile_id: profile.policy_profile_id,
                policy_revision: policy.revision,
                project_limits: ConversationAttemptLimits {
                    max_active_attempts: policy.max_active_attempts,
                    max_total_attempts: policy.max_total_attempts,
                },
                account_limits: ConversationAttemptLimits {
                    max_active_attempts: limits.max_active_attempts,
                    max_total_attempts: limits.max_total_attempts,
                },
                allow_unattended: policy.allow_unattended,
            },
            request_digest: hash(&serde_json::to_vec(request).map_err(persistence)?),
            profile_digest: hash(&serde_json::to_vec(&profile).map_err(persistence)?),
            configuration_digest: configuration_hash(&snapshot, project, &profile.connection)?,
            replacement_profile_id: Uuid::new_v4(),
            core_instance: session.instance(),
            core_generation: session.generation(),
            expires_at_ms: profile.expires_at_ms.min(now_ms().saturating_add(300_000)),
        }))
    }

    /// Called only for the user's explicit reply to this native challenge.
    /// Return an exact profile ID, never an inference permit. The caller must
    /// update its prepared submission and independently obtain usage approval.
    pub fn authorize_conversation_profile(
        &self,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
        authorization: &ConversationProfileAuthorization,
    ) -> Result<Uuid> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        self.authorize_conversation_profile_with_dispatch(
            &gate,
            session,
            owners,
            request,
            authorization,
        )
    }
    pub(crate) fn authorize_conversation_profile_with_dispatch(
        &self,
        gate: &codeswitch_storage::DispatchGuard,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
        authorization: &ConversationProfileAuthorization,
    ) -> Result<Uuid> {
        self.store
            .validate_dispatch_guard(gate)
            .map_err(persistence)?;
        let request_digest = hash(&serde_json::to_vec(request).map_err(persistence)?);
        if request_digest != authorization.request_digest {
            return Err(denied(
                "Provider authorization differs from its original native turn",
            ));
        }
        let admission = AdmissionService::new(&self.store);
        admission.current_core(session)?;
        let (command, digest) = authorization.original_identity()?;
        // Exact lost-reply lookup remains historical even after revocation.
        // The returned ID cannot bypass fresh profile/connection/policy checks.
        if admission.original_snapshot(&command, &digest)?.is_some() {
            return Ok(authorization.replacement_profile_id);
        }
        let (project, _) = self.conversation_consent_owner(session, owners, request)?;
        let profile = self.load_conversation_profile(session, request.profile_id)?;
        let mut snapshot = admission.snapshot()?;
        if authorization.core_instance != session.instance()
            || authorization.core_generation != session.generation()
            || authorization.expires_at_ms <= now_ms()
            || authorization.view.project_id != project
            || authorization.profile_digest
                != hash(&serde_json::to_vec(&profile).map_err(persistence)?)
            || authorization.configuration_digest
                != configuration_hash(&snapshot, project, &profile.connection)?
        {
            return Err(denied(
                "Provider authorization changed or expired; review a fresh request",
            ));
        }
        let policy = snapshot
            .policies
            .get_mut(&project)
            .ok_or_else(|| denied("Project policy is unavailable"))?;
        if policy.revision != authorization.view.policy_revision
            || policy.allowed_profiles.contains(&profile.policy_profile_id)
            || policy.allowed_profiles.len() >= 64
        {
            return Err(denied(
                "Provider authorization no longer matches the project policy",
            ));
        }
        policy.allowed_profiles.insert(profile.policy_profile_id);
        policy.revision = policy
            .revision
            .checked_add(1)
            .ok_or_else(|| invalid("Policy revision exhausted"))?;
        let mut replacement = profile.clone();
        replacement.id = authorization.replacement_profile_id;
        replacement.policy_revision = policy.revision;
        let replacement_key = profile_key(replacement.id);
        let index_key = format!(
            "conversation.launch-profile.v1.{}",
            replacement.launch_digest
        );
        let index_revision = self
            .store
            .load_projection(&index_key)
            .map_err(persistence)?
            .map_or(0, |row| row.revision);
        let revision = snapshot.revision;
        snapshot.revision = revision
            .checked_add(1)
            .ok_or_else(|| invalid("Admission revision exhausted"))?;
        snapshot.last_command_digest = digest;
        let lifecycle = crate::project_lifecycle::active_project_fence(&self.store, project)?;
        let record = ProfileRecord {
            evidence: replacement,
            core_instance: session.instance(),
            core_generation: session.generation(),
            revoked: false,
        };
        let mut inventory =
            admission_inventory(vec![InventoryAttribution::project(project.to_string())]);
        inventory
            .companions
            .insert(replacement_key.clone(), application_attribution());
        inventory
            .companions
            .insert(index_key.clone(), application_attribution());
        self.store
            .commit_with_inventory_with_dispatch(
                gate,
                KEY,
                revision,
                &command,
                &serde_json::to_value(&snapshot).map_err(persistence)?,
                &[NewEvent::new(
                    project.to_string(),
                    "conversationProviderProfileAuthorized",
                    serde_json::json!({
                        "authorizationId": authorization.view.id,
                        "policyProfileId": authorization.view.policy_profile_id,
                        "previousPolicyRevision": authorization.view.policy_revision,
                        "profileId": authorization.replacement_profile_id,
                    }),
                )],
                &[
                    codeswitch_storage::ProjectionUpdate {
                        key: replacement_key,
                        expected_revision: 0,
                        value: serde_json::to_value(record).map_err(persistence)?,
                    },
                    codeswitch_storage::ProjectionUpdate {
                        key: index_key,
                        expected_revision: index_revision,
                        value: serde_json::to_value(authorization.replacement_profile_id)
                            .map_err(persistence)?,
                    },
                ],
                &[lifecycle.projection_guard],
                &inventory,
            )
            .map_err(persistence)?;
        Ok(authorization.replacement_profile_id)
    }
    /// Read only the fixed original after a lost commit reply. This never
    /// repeats the write or treats its historical result as current authority.
    pub(crate) fn observe_conversation_profile_authorization_with_dispatch(
        &self,
        gate: &codeswitch_storage::DispatchGuard,
        session: &CoreSession,
        request: &ConversationSubmission,
        authorization: &ConversationProfileAuthorization,
    ) -> Result<Option<Uuid>> {
        self.store
            .validate_dispatch_guard(gate)
            .map_err(persistence)?;
        let admission = AdmissionService::new(&self.store);
        admission.current_core(session)?;
        if hash(&serde_json::to_vec(request).map_err(persistence)?) != authorization.request_digest
        {
            return Err(denied(
                "Provider authorization differs from its original native turn",
            ));
        }
        let (command, digest) = authorization.original_identity()?;
        Ok(admission
            .original_snapshot(&command, &digest)?
            .map(|_| authorization.replacement_profile_id))
    }
    /// Consent may precede the process start. This deliberately does not widen
    /// the Running-only owner check used by actual inference admission.
    fn conversation_consent_owner(
        &self,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
    ) -> Result<(Uuid, WorkingCopyBinding)> {
        let project = self.project_activity_writer(session, owners.writer)?;
        let lifecycle = crate::project_lifecycle::active_project_fence(&self.store, project)?;
        let run = self.inspect_project_run(session, owners.run)?;
        if lifecycle.generation != request.lifecycle_generation
            || !matches!(
                run.phase,
                crate::project_activity::RunPhase::Queued
                    | crate::project_activity::RunPhase::Running
            )
            || run.project_id != project
            || run.run_id != owners.writer.run_id
            || run.conversation_id != request.conversation_id.to_string()
            || run.working_copy != owners.writer.working_copy
        {
            return Err(denied("Original provider consent owner or copy changed"));
        }
        Ok((project, run.working_copy))
    }
    pub(crate) fn validate_pending_conversation_consent(
        &self,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
        consent: &ConversationProfileAuthorization,
    ) -> Result<()> {
        let (project, _) = self.conversation_consent_owner(session, owners, request)?;
        let profile = self.load_conversation_profile(session, request.profile_id)?;
        let snapshot = AdmissionService::new(&self.store).snapshot()?;
        if consent.core_instance != session.instance()
            || consent.core_generation != session.generation()
            || consent.expires_at_ms <= now_ms()
            || consent.view.project_id != project
            || consent.request_digest != hash(&serde_json::to_vec(request).map_err(persistence)?)
            || consent.profile_digest != hash(&serde_json::to_vec(&profile).map_err(persistence)?)
            || consent.configuration_digest
                != configuration_hash(&snapshot, project, &profile.connection)?
        {
            return Err(denied("Original provider consent changed or expired"));
        }
        Ok(())
    }
    /// Rebinding a retained genuine grant is allowed only for the exact delta
    /// committed by this consent. A historical successful receipt is insufficient.
    pub(super) fn validate_conversation_consent_replacement(
        &self,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        original: &ConversationSubmission,
        consent: &ConversationProfileAuthorization,
        evidence: &ConversationProfileEvidence,
    ) -> Result<ConversationProfileEvidence> {
        let (project, _) = self.conversation_consent_owner(session, owners, original)?;
        if consent.core_instance != session.instance()
            || consent.core_generation != session.generation()
            || consent.expires_at_ms <= now_ms()
            || consent.view.project_id != project
            || consent.request_digest != hash(&serde_json::to_vec(original).map_err(persistence)?)
        {
            return Err(denied("Original provider consent expired or changed"));
        }
        let mut before = evidence.clone();
        before.id = original.profile_id;
        before.policy_revision = consent.view.policy_revision;
        if consent.profile_digest != hash(&serde_json::to_vec(&before).map_err(persistence)?) {
            return Err(denied(
                "Retained qualification differs from original provider consent",
            ));
        }
        let revision = consent
            .view
            .policy_revision
            .checked_add(1)
            .ok_or_else(|| invalid("Policy revision exhausted"))?;
        if !((evidence.id == original.profile_id
            && evidence.policy_revision == consent.view.policy_revision)
            || (evidence.id == consent.replacement_profile_id
                && evidence.policy_revision == revision))
        {
            return Err(denied("Retained provider consent replacement changed"));
        }
        let mut expected = before;
        expected.id = consent.replacement_profile_id;
        expected.policy_revision = revision;
        let actual = self.load_conversation_profile(session, expected.id)?;
        if serde_json::to_vec(&actual).map_err(persistence)?
            != serde_json::to_vec(&expected).map_err(persistence)?
        {
            return Err(denied(
                "Saved provider consent replacement differs from original live grant",
            ));
        }
        let mut snapshot = AdmissionService::new(&self.store).snapshot()?;
        let policy = snapshot
            .policies
            .get_mut(&project)
            .ok_or_else(|| denied("Project policy is unavailable"))?;
        if policy.revision != revision
            || !policy.allowed_profiles.remove(&expected.policy_profile_id)
        {
            return Err(denied("Provider consent is no longer current"));
        }
        policy.revision = consent.view.policy_revision;
        if configuration_hash(&snapshot, project, &expected.connection)?
            != consent.configuration_digest
        {
            return Err(denied(
                "Frozen provider consent limits or configuration changed",
            ));
        }
        Ok(actual)
    }
}
