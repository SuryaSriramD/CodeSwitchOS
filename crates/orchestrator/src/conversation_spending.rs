//! Explicit approval for one frozen native inference frame. This uses existing
//! fixed project/account limits and never enrolls or broadens a policy.
use super::*;

/// Only the native preparation path can construct this in-memory challenge.
/// Persistence of its display text cannot restore approval after restart.
pub struct ConversationUsageApproval {
    id: Uuid,
    ack: DirectedTurnAcknowledgment,
    digest: String,
    submission_digest: String,
    core_instance: Uuid,
    core_generation: u64,
}
impl ConversationUsageApproval {
    pub fn id(&self) -> Uuid {
        self.id
    }
}
fn approval_digest(
    request: &ConversationSubmission,
    account: &str,
    frame: &[u8],
    profile: &ConversationProfileEvidence,
) -> Result<String> {
    Ok(hash(
        &serde_json::to_vec(&(
            "conversationUsageApprovalV1",
            request,
            account,
            hash(frame),
            profile,
        ))
        .map_err(persistence)?,
    ))
}
impl CoordinatorService {
    /// Prepare only after actual account/profile inspection, before any model
    /// input byte. Acknowledging usage cannot repair missing qualification,
    /// disabled connections, exhausted budgets or unattended authorization.
    pub fn prepare_conversation_usage(
        &self,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
        account: &str,
        frame: &[u8],
    ) -> Result<Option<ConversationUsageApproval>> {
        let _gate = self.store.dispatch_guard().map_err(persistence)?;
        let (project, subject, _) = self.conversation_owner(session, owners, request)?;
        let profile = self.load_conversation_profile(session, request.profile_id)?;
        if frame.is_empty()
            || frame.len() > MAX_INPUT_BYTES
            || request.acknowledgment_id.is_some()
            || profile.provider_account != account
            || !profile.purposes.contains(&request.purpose)
            || profile.working_directory.canonical_path != owners.writer.root_path
        {
            return Err(denied(
                "Usage approval does not match the qualified native turn",
            ));
        }
        let snapshot = AdmissionService::new(&self.store).snapshot()?;
        let policy = eligible_policy(
            &snapshot,
            project,
            profile.policy_revision,
            profile.policy_profile_id,
            request.purpose.mode(),
        )?;
        check_capacity(&snapshot, policy, &profile.connection)?;
        if snapshot.attempts.contains_key(&request.dispatch_id) {
            return Err(denied(
                "An admitted attempt cannot request another usage approval",
            ));
        }
        match profile.charge_exposure {
            ChargeExposure::SubscriptionOnly => return Ok(None),
            ChargeExposure::Metered => return Err(denied("Metered execution is not eligible for subscription admission")),
            ChargeExposure::Unknown if request.purpose != ConversationPurpose::DirectedTurn => return Err(denied("Helpers and other unattended inference remain disabled while charge exposure is unknown")),
            ChargeExposure::Unknown => {}
        }
        let id = Uuid::new_v4();
        Ok(Some(ConversationUsageApproval {
            id,
            ack: DirectedTurnAcknowledgment {
                id,
                subject,
                project_id: project,
                profile_id: profile.id,
                policy_revision: profile.policy_revision,
                request_hash: acknowledgment_hash(
                    &snapshot,
                    project,
                    &profile.connection,
                    &hash(frame),
                )?,
                expires_at_ms: profile.expires_at_ms.min(now_ms().saturating_add(300_000)),
                consumed_by: None,
            },
            digest: approval_digest(request, account, frame, &profile)?,
            submission_digest: hash(
                &serde_json::to_vec(&(request, account, hash(frame))).map_err(persistence)?,
            ),
            core_instance: session.instance(),
            core_generation: session.generation(),
        }))
    }

    /// The desktop invokes this only for the user's Approve Once reply to the
    /// original native PendingRequest. No model/tool path is given this token.
    pub fn approve_conversation_usage(
        &self,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
        account: &str,
        frame: &[u8],
        approval: &ConversationUsageApproval,
    ) -> Result<Uuid> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        let admission = AdmissionService::new(&self.store);
        let command = format!("conversation-usage-approval:{}", approval.id);
        if approval.submission_digest
            != hash(&serde_json::to_vec(&(request, account, hash(frame))).map_err(persistence)?)
        {
            return Err(denied(
                "Usage approval retry differs from its original native turn",
            ));
        }
        // A lost acknowledgment may resolve its original receipt even after
        // revocation; a subsequent admission/write must still recheck all gates.
        if let Some(previous) = admission.original_snapshot(&command, &approval.digest)? {
            let ack = previous
                .acknowledgments
                .get(&approval.id)
                .ok_or_else(|| denied("Usage approval receipt is inconsistent"))?;
            if ack.request_hash != approval.ack.request_hash || request.acknowledgment_id.is_some()
            {
                return Err(denied(
                    "Usage approval retry differs from its original frame",
                ));
            }
            return Ok(approval.id);
        }
        let (project, subject, _) = self.conversation_owner(session, owners, request)?;
        let lifecycle = crate::project_lifecycle::active_project_fence(&self.store, project)?;
        let profile = self.load_conversation_profile(session, request.profile_id)?;
        if approval.core_instance != session.instance()
            || approval.core_generation != session.generation()
            || approval.ack.subject != subject
            || approval.ack.project_id != project
            || approval.ack.expires_at_ms <= now_ms()
            || request.purpose != ConversationPurpose::DirectedTurn
            || request.acknowledgment_id.is_some()
            || profile.charge_exposure != ChargeExposure::Unknown
            || approval.digest != approval_digest(request, account, frame, &profile)?
        {
            return Err(denied(
                "Usage approval expired or the native turn changed; no inference was sent",
            ));
        }
        let mut snapshot = admission.snapshot()?;
        let policy = eligible_policy(
            &snapshot,
            project,
            profile.policy_revision,
            profile.policy_profile_id,
            request.purpose.mode(),
        )?;
        check_capacity(&snapshot, policy, &profile.connection)?;
        if approval.ack.request_hash
            != acknowledgment_hash(&snapshot, project, &profile.connection, &hash(frame))?
        {
            return Err(denied(
                "Relevant project or account limits changed; review a fresh usage request",
            ));
        }
        if snapshot.attempts.contains_key(&request.dispatch_id)
            || snapshot.acknowledgments.contains_key(&approval.id)
        {
            return Err(denied(
                "This native turn already has a usage approval or admission",
            ));
        }
        let revision = snapshot.revision;
        snapshot.revision += 1;
        snapshot.last_command_digest = approval.digest.clone();
        snapshot
            .acknowledgments
            .insert(approval.id, approval.ack.clone());
        self.store
            .commit_with_inventory_with_dispatch(
                &gate,
                KEY,
                revision,
                &command,
                &serde_json::to_value(snapshot).map_err(persistence)?,
                &[NewEvent::new(
                    project.to_string(),
                    "conversationUsageApproved",
                    serde_json::json!({"approvalId":approval.id,"dispatchId":request.dispatch_id}),
                )],
                &[],
                &[lifecycle.projection_guard],
                &admission_inventory(vec![InventoryAttribution::project(project.to_string())]),
            )
            .map_err(persistence)?;
        Ok(approval.id)
    }
}
