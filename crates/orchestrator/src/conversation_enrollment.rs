//! Explicit initial enrollment. Missing finite limits are required user inputs;
//! existing rows and policies are never widened by a conversation turn.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationAttemptLimits {
    pub max_active_attempts: u32,
    pub max_total_attempts: u32,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationEnrollmentSelection {
    pub project: Option<ConversationAttemptLimits>,
    pub account: Option<ConversationAttemptLimits>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationEnrollmentView {
    pub id: Uuid,
    pub project_id: Uuid,
    pub project_name: String,
    pub working_copy_id: String,
    pub provider: ProviderKind,
    pub account_label: Option<String>,
    pub runtime_version: String,
    pub policy_profile_id: Uuid,
    pub maximum_active_attempts: u32,
    pub existing_project: Option<ConversationAttemptLimits>,
    pub existing_account: Option<ConversationAttemptLimits>,
}
/// Not deserializable: only a live native setup flow owns this challenge.
pub struct ConversationEnrollment {
    view: ConversationEnrollmentView,
    request_digest: String,
    profile_digest: String,
    snapshot_revision: u64,
    scheduler_revision: u64,
    core_instance: Uuid,
    core_generation: u64,
    expires_at_ms: u64,
}
impl ConversationEnrollment {
    pub fn view(&self) -> &ConversationEnrollmentView {
        &self.view
    }
}
impl CoordinatorService {
    pub fn prepare_conversation_enrollment(
        &self,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
    ) -> Result<Option<ConversationEnrollment>> {
        let _gate = self.store.dispatch_guard().map_err(persistence)?;
        let (project, _, binding) = self.conversation_owner(session, owners, request)?;
        let profile = self.load_conversation_profile(session, request.profile_id)?;
        if request.purpose != ConversationPurpose::DirectedTurn
            || !profile.purposes.contains(&request.purpose)
            || profile.working_directory.canonical_path != owners.writer.root_path
            || profile.charge_exposure == ChargeExposure::Metered
        {
            return Err(denied(
                "This execution profile cannot offer ordinary conversation enrollment",
            ));
        }
        let snapshot = AdmissionService::new(&self.store).snapshot()?;
        let existing_project = if let Some(policy) = snapshot.policies.get(&project) {
            // Finite account setup is separate from authorizing this template.
            // Requiring allowlist membership here would prevent a new provider
            // from obtaining its account limits before the explicit challenge.
            if policy.revision != profile.policy_revision {
                return Err(denied("The project policy changed before account setup"));
            }
            validate_limits(policy.max_active_attempts, policy.max_total_attempts)?;
            Some(ConversationAttemptLimits {
                max_active_attempts: policy.max_active_attempts,
                max_total_attempts: policy.max_total_attempts,
            })
        } else {
            if profile.policy_revision != 1 {
                return Err(denied("Initial profile policy revision is invalid"));
            }
            None
        };
        let existing_account = snapshot
            .account_limits
            .get(&profile.connection.id)
            .map(|limit| ConversationAttemptLimits {
                max_active_attempts: limit.max_active_attempts,
                max_total_attempts: limit.max_total_attempts,
            });
        if existing_project.is_some() && existing_account.is_some() {
            return Ok(None);
        }
        let scheduler = self.project_activity(session, project)?;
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
        Ok(Some(ConversationEnrollment {
            view: ConversationEnrollmentView {
                id: Uuid::new_v4(),
                project_id: project,
                project_name,
                working_copy_id: binding.working_copy_id,
                provider: profile.connection.provider,
                account_label: connection.account_label,
                runtime_version: profile.connection.runtime_version.clone(),
                policy_profile_id: profile.policy_profile_id,
                maximum_active_attempts: scheduler.concurrency_limit as u32,
                existing_project,
                existing_account,
            },
            request_digest: hash(&serde_json::to_vec(request).map_err(persistence)?),
            profile_digest: hash(&serde_json::to_vec(&profile).map_err(persistence)?),
            snapshot_revision: snapshot.revision,
            scheduler_revision: scheduler.revision,
            core_instance: session.instance(),
            core_generation: session.generation(),
            expires_at_ms: profile.expires_at_ms.min(now_ms().saturating_add(300_000)),
        }))
    }
    pub fn enroll_conversation_policy(
        &self,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
        enrollment: &ConversationEnrollment,
        selection: &ConversationEnrollmentSelection,
    ) -> Result<()> {
        if enrollment.request_digest != hash(&serde_json::to_vec(request).map_err(persistence)?) {
            return Err(denied("Enrollment no longer matches its native turn"));
        }
        for (existing, selected) in [
            (&enrollment.view.existing_project, &selection.project),
            (&enrollment.view.existing_account, &selection.account),
        ] {
            match (existing, selected) {
                (None, Some(limits)) => {
                    validate_limits(limits.max_active_attempts, limits.max_total_attempts)?;
                    if limits.max_active_attempts > enrollment.view.maximum_active_attempts { return Err(denied("Selected concurrency exceeds the observed application bound")); }
                },
                (Some(_), None) => {},
                _ => return Err(denied("Choose finite limits only for missing rows; existing limits cannot be changed here")),
            }
        }
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        let admission = AdmissionService::new(&self.store);
        let digest = hash(
            &serde_json::to_vec(&(
                "conversationEnrollmentV1",
                enrollment.view.id,
                &enrollment.request_digest,
                &enrollment.profile_digest,
                enrollment.snapshot_revision,
                enrollment.scheduler_revision,
                selection,
            ))
            .map_err(persistence)?,
        );
        let command = format!("conversation-enrollment:{}", enrollment.view.id);
        if admission.original_snapshot(&command, &digest)?.is_some() {
            return Ok(());
        }
        let (project, _, _) = self.conversation_owner(session, owners, request)?;
        let profile = self.load_conversation_profile(session, request.profile_id)?;
        let scheduler = self.project_activity(session, project)?;
        if enrollment.core_instance != session.instance()
            || enrollment.core_generation != session.generation()
            || enrollment.expires_at_ms <= now_ms()
            || enrollment.view.project_id != project
            || enrollment.profile_digest
                != hash(&serde_json::to_vec(&profile).map_err(persistence)?)
            || enrollment.scheduler_revision != scheduler.revision
            || enrollment.view.maximum_active_attempts != scheduler.concurrency_limit as u32
        {
            return Err(denied(
                "Enrollment changed or expired; review a fresh setup request",
            ));
        }
        let mut snapshot = admission.snapshot()?;
        if snapshot.revision != enrollment.snapshot_revision {
            return Err(Error::StaleRevision {
                expected: enrollment.snapshot_revision,
                actual: snapshot.revision,
            });
        }
        if let Some(limits) = &selection.project {
            if snapshot.policies.contains_key(&project) {
                return Err(denied(
                    "Existing project policy cannot be overwritten by enrollment",
                ));
            }
            snapshot.policies.insert(
                project,
                ProjectAdmissionPolicy {
                    project_id: project,
                    revision: 1,
                    allowed_profiles: BTreeSet::from([profile.policy_profile_id]),
                    allow_unattended: false,
                    max_active_attempts: limits.max_active_attempts,
                    max_total_attempts: limits.max_total_attempts,
                },
            );
        }
        if let Some(limits) = &selection.account {
            if snapshot.account_limits.contains_key(&profile.connection.id) {
                return Err(denied(
                    "Existing account limits cannot be overwritten by enrollment",
                ));
            }
            snapshot.account_limits.insert(
                profile.connection.id,
                AccountAttemptLimit {
                    connection_id: profile.connection.id,
                    max_active_attempts: limits.max_active_attempts,
                    max_total_attempts: limits.max_total_attempts,
                },
            );
        }
        let policy = snapshot
            .policies
            .get(&project)
            .ok_or_else(|| denied("Project policy is unavailable"))?;
        if policy.revision != profile.policy_revision {
            return Err(denied("The project policy changed before account setup"));
        }
        check_capacity(&snapshot, policy, &profile.connection)?;
        let revision = snapshot.revision;
        snapshot.revision += 1;
        snapshot.last_command_digest = digest;
        let lifecycle = crate::project_lifecycle::active_project_fence(&self.store, project)?;
        self.store.commit_with_inventory_with_dispatch(&gate, KEY, revision, &command, &serde_json::to_value(snapshot).map_err(persistence)?,
            &[NewEvent::new(project.to_string(), "conversationPolicyEnrolled", serde_json::json!({"enrollmentId":enrollment.view.id,"policyProfileId":profile.policy_profile_id,"limits":selection}))],
            &[], &[lifecycle.projection_guard, codeswitch_storage::ProjectionGuard { key: crate::project_activity::KEY.into(), expected_revision: scheduler.revision }],
            &admission_inventory(vec![InventoryAttribution::project(project.to_string())])).map_err(persistence)?;
        Ok(())
    }
}
