//! Retain the actual native qualification through one original startup. Saved
//! profile rows/IDs alone cannot construct this value. Registration is separate
//! from user template consent, finite limits, charge acknowledgment and dispatch.
use super::*;
use codeswitch_providers::runner::CommandSpec;
use std::sync::Arc;

pub struct RetainedConversationProfile {
    service: Arc<CoordinatorService>,
    core: (Uuid, u64),
    grant: QualifiedConversationProfile,
}
/// Persistence observation only, private to native original-start recording.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ConversationStartupBinding {
    pub(crate) runtime: MeasuredExecutable,
    pub(crate) launch_digest: String,
    pub(crate) profile_id: Uuid,
    pub(crate) template_id: Uuid,
    pub(crate) qualification_receipt: Uuid,
    pub(crate) credential_precedence_receipt: Uuid,
    pub(crate) project_policy_revision: u64,
    pub(crate) signed_policy: crate::runtime_policy::storage::PolicyBinding,
    pub(crate) expires_at_ms: u64,
}
impl RetainedConversationProfile {
    /// Bounded native custody accounting only; no profile fields or authority
    /// leave this owner. The same profile is still revalidated at submission.
    pub fn retained_bytes(&self) -> Result<usize> {
        serde_json::to_vec(&self.grant.evidence)
            .map_err(persistence)?
            .len()
            .checked_add(std::mem::size_of::<Self>())
            .ok_or_else(|| denied("Retained profile exceeds its custody budget"))
    }
    pub(crate) fn profile_id(&self) -> Uuid {
        self.grant.evidence.id
    }
    pub(crate) fn provider(&self) -> ProviderKind {
        self.grant.evidence.connection.provider
    }
    pub(crate) fn runtime(&self) -> &MeasuredExecutable {
        &self.grant.evidence.runtime
    }
    pub(crate) fn account(&self) -> &str {
        &self.grant.evidence.provider_account
    }
    pub(crate) fn credentials(&self) -> &str {
        &self.grant.evidence.connection.configuration_digest
    }
}
impl CoordinatorService {
    /// Only the genuine qualification producer may supply `grant`. Keeping it
    /// alive does not approve its template or alter any project/account limits.
    pub fn register_retained_conversation_profile(
        self: &Arc<Self>,
        session: &CoreSession,
        grant: QualifiedConversationProfile,
    ) -> Result<RetainedConversationProfile> {
        // Persist an observation of this same grant. No public Clone or
        // constructor from the saved row is introduced by this internal copy.
        self.register_conversation_profile(
            session,
            QualifiedConversationProfile {
                evidence: grant.evidence.clone(),
            },
        )?;
        Ok(RetainedConversationProfile {
            service: Arc::clone(self),
            core: (session.instance(), session.generation()),
            grant,
        })
    }
    /// Caller holds the original Store dispatch gate through stage commit and
    /// process effect. This does not acquire/reenter the gate or spawn anything.
    #[allow(clippy::too_many_arguments)]
    fn validate_retained_conversation_identity(
        &self,
        _gate: &codeswitch_storage::DispatchGuard,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
        retained: &RetainedConversationProfile,
        spec: &CommandSpec,
        guarded: Option<&codeswitch_providers::ordinary_runtime_owner::GuardedOrdinaryLaunch>,
    ) -> Result<(
        ConversationProfileEvidence,
        Uuid,
        ConversationStartupBinding,
        codeswitch_storage::ProjectionGuard,
    )> {
        self.store
            .validate_dispatch_guard(_gate)
            .map_err(persistence)?;
        if !std::ptr::eq(self, retained.service.as_ref())
            || retained.core != (session.instance(), session.generation())
            || request.purpose != ConversationPurpose::DirectedTurn
            || request.profile_id != retained.grant.evidence.id
        {
            return Err(denied("Original live startup qualification changed"));
        }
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
            return Err(denied("Original startup run/copy/lifecycle changed"));
        }
        let profile = self.load_conversation_profile(session, request.profile_id)?;
        let launch_runtime = if let Some(guarded) = guarded {
            guarded.verify().map_err(persistence)?;
            if guarded.runtime() != &profile.runtime
                || guarded.launch_digest() != profile.launch_digest
                || codeswitch_providers::connection::ordinary::ordinary_launch_digest(
                    guarded.specification(),
                )
                .map_err(persistence)?
                    != codeswitch_providers::connection::ordinary::ordinary_launch_digest(spec)
                        .map_err(persistence)?
            {
                return Err(denied("Original guarded runtime/configuration changed"));
            }
            &guarded.runtime().path
        } else {
            &spec.program
        };
        if serde_json::to_vec(&profile).map_err(persistence)?
            != serde_json::to_vec(&retained.grant.evidence).map_err(persistence)?
            || !profile
                .purposes
                .contains(&ConversationPurpose::DirectedTurn)
            || profile.working_directory.canonical_path != owners.writer.root_path
            || profile.working_directory.canonical_path != spec.cwd
            || &profile.runtime.path != launch_runtime
            || profile.launch_digest
                != match guarded {
                    Some(owner) => owner.launch_digest().to_owned(),
                    None => {
                        codeswitch_providers::connection::ordinary::ordinary_launch_digest(spec)
                            .map_err(persistence)?
                    }
                }
        {
            return Err(denied(
                "The exact qualified native launch or account changed",
            ));
        }
        if profile.charge_exposure == ChargeExposure::Metered {
            return Err(denied(
                "Metered startup cannot enter ordinary subscription admission",
            ));
        }
        let (signed_policy, policy_guard) = crate::runtime_policy::storage::bind_guarded(
            &self.store,
            _gate,
            self.runtime_policy_trust,
            profile.connection.provider,
            &profile.connection.runtime_version,
            crate::runtime_policy::PolicyAuthMode::ProviderSubscription,
        )?;
        let binding = ConversationStartupBinding {
            runtime: profile.runtime.clone(),
            launch_digest: profile.launch_digest.clone(),
            profile_id: profile.id,
            template_id: profile.policy_profile_id,
            qualification_receipt: profile.qualification_receipt,
            credential_precedence_receipt: profile.credential_precedence_receipt,
            project_policy_revision: profile.policy_revision,
            signed_policy,
            expires_at_ms: profile.expires_at_ms,
        };
        if serde_json::to_vec(&binding).map_err(persistence)?.len() > 32 * 1024 {
            return Err(denied(
                "Original startup qualification exceeds its retained metadata bound",
            ));
        }
        Ok((profile, project, binding, policy_guard))
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn validate_retained_conversation_startup(
        &self,
        gate: &codeswitch_storage::DispatchGuard,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
        retained: &RetainedConversationProfile,
        spec: &CommandSpec,
        guarded: Option<&codeswitch_providers::ordinary_runtime_owner::GuardedOrdinaryLaunch>,
    ) -> Result<(
        ConversationStartupBinding,
        codeswitch_storage::ProjectionGuard,
    )> {
        let (profile, project, binding, policy_guard) = self
            .validate_retained_conversation_identity(
                gate, session, owners, request, retained, spec, guarded,
            )?;
        let admission = AdmissionService::new(&self.store);
        let snapshot = admission.snapshot()?;
        let policy = eligible_policy(
            &snapshot,
            project,
            profile.policy_revision,
            profile.policy_profile_id,
            InferenceMode::DirectedTurn,
        )?;
        if let Some(record) = snapshot.attempts.get(&request.dispatch_id) {
            let (_, subject, binding) = self.conversation_owner(session, owners, request)?;
            if record.project_id != project
                || record.subject != subject
                || record.core_instance != session.instance()
                || record.core_generation != session.generation()
                || record.profile_id != profile.id
                || record.profile_hash != profile.launch_digest
                || record.connection != profile.connection
                || record.context_hash != request.context_digest
                || record.input_hash != request.settings_digest
                || record.intent_digest
                    != hash(
                        &serde_json::to_vec(&(
                            request,
                            &binding,
                            configuration_hash(&snapshot, project, &profile.connection)?,
                        ))
                        .map_err(persistence)?,
                    )
            {
                return Err(denied(
                    "The original retained admission no longer matches startup",
                ));
            }
            // This exact original already occupies one finite slot. An outward
            // reply retry does not request a second slot or mint another permit.
            check_reserved_capacity(&snapshot, record)?;
        } else {
            check_capacity(&snapshot, policy, &profile.connection)?;
        }

        Ok((binding, policy_guard))
    }
    /// This path can only prepare local consent before stage5. It validates the
    /// same genuine live qualification and signed policy, but grants no template
    /// permission and creates no inference attempt or process.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare_retained_conversation_consent(
        &self,
        gate: &codeswitch_storage::DispatchGuard,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
        retained: &RetainedConversationProfile,
        spec: &CommandSpec,
        guarded: Option<&codeswitch_providers::ordinary_runtime_owner::GuardedOrdinaryLaunch>,
    ) -> Result<Option<ConversationProfileAuthorization>> {
        let (profile, project, _, _) = self.validate_retained_conversation_identity(
            gate, session, owners, request, retained, spec, guarded,
        )?;
        let snapshot = AdmissionService::new(&self.store).snapshot()?;
        let policy = snapshot
            .policies
            .get(&project)
            .ok_or_else(|| denied("Complete initial finite project setup first"))?;
        let account = snapshot
            .account_limits
            .get(&profile.connection.id)
            .ok_or_else(|| denied("Complete initial finite account setup first"))?;
        validate_limits(policy.max_active_attempts, policy.max_total_attempts)?;
        validate_limits(account.max_active_attempts, account.max_total_attempts)?;
        if policy.revision != profile.policy_revision
            || snapshot.attempts.contains_key(&request.dispatch_id)
        {
            return Err(denied("Original prelaunch policy or admission changed"));
        }
        check_capacity(&snapshot, policy, &profile.connection)?;
        self.prepare_conversation_profile_authorization_with_dispatch(
            gate, session, owners, request,
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn validate_retained_conversation_qualification(
        &self,
        gate: &codeswitch_storage::DispatchGuard,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
        retained: &RetainedConversationProfile,
        spec: &CommandSpec,
        guarded: Option<&codeswitch_providers::ordinary_runtime_owner::GuardedOrdinaryLaunch>,
    ) -> Result<()> {
        self.validate_retained_conversation_identity(
            gate, session, owners, request, retained, spec, guarded,
        )?;
        Ok(())
    }
    pub(crate) fn rebind_retained_conversation_consent(
        &self,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        original: &ConversationSubmission,
        consent: &ConversationProfileAuthorization,
        retained: &mut RetainedConversationProfile,
    ) -> Result<()> {
        if !std::ptr::eq(self, retained.service.as_ref())
            || retained.core != (session.instance(), session.generation())
        {
            return Err(denied("Original live provider qualification changed"));
        }
        let actual = self.validate_conversation_consent_replacement(
            session,
            owners,
            original,
            consent,
            &retained.grant.evidence,
        )?;
        // Retain the actual qualification allocation; change only the exact
        // consent replacement ID and policy revision, after current validation.
        retained.grant.evidence.id = actual.id;
        retained.grant.evidence.policy_revision = actual.policy_revision;
        Ok(())
    }
}
