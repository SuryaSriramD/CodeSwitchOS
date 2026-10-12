//! Native admission for ordinary conversations, independent of legacy team plans.
//! Durable observations are evidence; only a live native producer can enroll a
//! profile. Neither JSON nor a saved login result constructs that grant.
use super::*;
use crate::{
    execution::direct_chat::DirectChatWriter, project_activity::ProjectRunHandle,
    service::CoordinatorService, working_copy::WorkingCopyBinding,
};
use codeswitch_providers::{connection::inspection::MeasuredExecutable, ProviderKind};

#[path = "conversation_runtime_profile.rs"]
mod runtime_profile;
pub(crate) use runtime_profile::ConversationStartupBinding;
pub use runtime_profile::RetainedConversationProfile;

#[cfg(unix)]
#[path = "ordinary_egress/mod.rs"]
pub mod egress;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConversationPurpose {
    DirectedTurn,
    Helper,
    Evaluation,
    Verification,
    Reflection,
}
impl ConversationPurpose {
    fn mode(self) -> InferenceMode {
        if self == Self::DirectedTurn {
            InferenceMode::DirectedTurn
        } else {
            InferenceMode::Unattended
        }
    }
}

/// Exact native launch, including its environment and arguments, is hashed by
/// the desktop adapter. A provider account fingerprint here is the adapter's
/// observed identity, independently correlated with the connection registry.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ConversationProfileEvidence {
    pub id: Uuid,
    /// Stable qualified template permitted by the user; id is this exact launch.
    pub policy_profile_id: Uuid,
    pub connection: ConnectionBinding,
    pub provider_account: String,
    pub runtime: MeasuredExecutable,
    pub launch_digest: String,
    pub working_directory: PhysicalScope,
    pub qualification_receipt: Uuid,
    pub credential_precedence_receipt: Uuid,
    pub charge_exposure: ChargeExposure,
    pub policy_revision: u64,
    pub expires_at_ms: u64,
    pub purposes: Vec<ConversationPurpose>,
}

/// Deliberately no Deserialize or public constructor. The qualification owner
/// must authenticate its evidence and exact launch before using this constructor.
pub struct QualifiedConversationProfile {
    evidence: ConversationProfileEvidence,
}
impl QualifiedConversationProfile {
    #[allow(dead_code)] // Native qualification producer is a separate integration.
    pub(crate) fn from_native_evidence(evidence: ConversationProfileEvidence) -> Result<Self> {
        if evidence.id.is_nil()
            || evidence.policy_profile_id.is_nil()
            || evidence.qualification_receipt.is_nil()
            || evidence.credential_precedence_receipt.is_nil()
            || !valid_digest(&evidence.provider_account)
            || evidence.connection.id.is_nil()
            || evidence.connection.generation == 0
            || evidence.policy_revision == 0
            || evidence.purposes.is_empty()
            || evidence.expires_at_ms <= now_ms()
            || !valid_digest(&evidence.launch_digest)
        {
            return Err(denied(
                "Qualified conversation profile evidence is incomplete",
            ));
        }
        codeswitch_providers::qualification::verify_file_identity(&evidence.runtime)
            .map_err(persistence)?;
        evidence.working_directory.verify()?;
        Ok(Self { evidence })
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProfileRecord {
    evidence: ConversationProfileEvidence,
    core_instance: Uuid,
    core_generation: u64,
    revoked: bool,
}

/// Borrowed original owners stay alive through final admission and every write.
pub struct ConversationOwners<'a> {
    pub writer: &'a DirectChatWriter,
    pub run: &'a ProjectRunHandle,
}
#[derive(Debug, Clone, Serialize)]
pub struct ConversationSubmission {
    pub command_id: String,
    pub dispatch_id: Uuid,
    pub profile_id: Uuid,
    pub purpose: ConversationPurpose,
    pub conversation_id: Uuid,
    pub lifecycle_generation: u64,
    pub context_digest: String,
    pub settings_digest: String,
    pub acknowledgment_id: Option<Uuid>,
}

/// Original live transmission, never reconstructed from the durable Claimed
/// receipt. It is intentionally non-Clone and not serializable. Only the native
/// writer can advance its offset; callers cannot resupply a frame or offset.
pub struct ConversationTransmission {
    dispatch_id: Uuid,
    core_instance: Uuid,
    core_generation: u64,
    frame: Vec<u8>,
    offset: usize,
    write_uncertain: bool,
    #[cfg(unix)]
    egress_owner: Option<Uuid>,
    egress_uncertain: bool,
    egress_revoked: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}
impl ConversationTransmission {
    pub fn bytes_written(&self) -> usize {
        self.offset
    }
    pub fn complete(&self) -> bool {
        self.offset == self.frame.len() && !self.write_uncertain && !self.egress_unavailable()
    }
    fn egress_unavailable(&self) -> bool {
        self.egress_uncertain
            || self
                .egress_revoked
                .as_ref()
                .is_some_and(|revoked| revoked.load(std::sync::atomic::Ordering::Acquire))
    }
}
fn valid_digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}
fn profile_key(id: Uuid) -> String {
    format!("conversation.execution-profile.v1.{id}")
}

/// Only policy and this account's finite configuration participate. Unrelated
/// attempt counters or settings do not invalidate an exact user approval.
fn configuration_hash(
    snapshot: &AdmissionSnapshot,
    project: Uuid,
    connection: &ConnectionBinding,
) -> Result<String> {
    let policy = snapshot
        .policies
        .get(&project)
        .ok_or_else(|| denied("Project admission policy is missing"))?;
    let limits = snapshot
        .account_limits
        .get(&connection.id)
        .ok_or_else(|| denied("Account attempt limits are missing"))?;
    Ok(hash(
        &serde_json::to_vec(&("conversationLimitsV1", policy, limits)).map_err(persistence)?,
    ))
}
pub(super) fn acknowledgment_hash(
    snapshot: &AdmissionSnapshot,
    project: Uuid,
    connection: &ConnectionBinding,
    frame_hash: &str,
) -> Result<String> {
    Ok(hash(
        &serde_json::to_vec(&(
            "conversationAcknowledgmentV1",
            frame_hash,
            configuration_hash(snapshot, project, connection)?,
        ))
        .map_err(persistence)?,
    ))
}

impl CoordinatorService {
    pub fn register_conversation_profile(
        &self,
        session: &CoreSession,
        grant: QualifiedConversationProfile,
    ) -> Result<Uuid> {
        let admission = AdmissionService::new(&self.store);
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        admission.current_core(session)?;
        admission.validate_connection(&grant.evidence.connection)?;
        let id = grant.evidence.id;
        let record = ProfileRecord {
            evidence: grant.evidence,
            core_instance: session.instance(),
            core_generation: session.generation(),
            revoked: false,
        };
        let index_key = format!(
            "conversation.launch-profile.v1.{}",
            record.evidence.launch_digest
        );
        let index_revision = self
            .store
            .load_projection(&index_key)
            .map_err(persistence)?
            .map_or(0, |p| p.revision);
        let projection = serde_json::to_value(&record).map_err(persistence)?;
        if let Some(original) = self
            .store
            .read_admission_original(&profile_key(id), &format!("conversation-profile:{id}"))
            .map_err(persistence)?
        {
            if original.revision != 1 || original.value != projection {
                return Err(denied("Original profile registration changed"));
            }
            return Ok(id);
        }
        let mut inventory = admission_inventory(vec![]);
        inventory
            .companions
            .insert(index_key.clone(), application_attribution());
        self.store
            .commit_with_inventory_with_dispatch(
                &gate,
                &profile_key(id),
                0,
                &format!("conversation-profile:{id}"),
                &projection,
                &[],
                &[codeswitch_storage::ProjectionUpdate {
                    key: index_key,
                    expected_revision: index_revision,
                    value: serde_json::to_value(id).map_err(persistence)?,
                }],
                &[],
                &inventory,
            )
            .map_err(persistence)?;
        Ok(id)
    }

    /// Only an already enrolled profile can be selected. A fresh login, runtime
    /// version or renderer setting never creates one.
    pub fn conversation_profile(
        &self,
        session: &CoreSession,
        profile_id: Uuid,
        provider: ProviderKind,
        launch_digest: &str,
        root: &std::path::Path,
    ) -> Result<()> {
        let profile = self.load_conversation_profile(session, profile_id)?;
        if profile.connection.provider != provider
            || profile.launch_digest != launch_digest
            || profile.working_directory.canonical_path != root
        {
            return Err(denied(
                "Conversation launch differs from its qualified profile",
            ));
        }
        Ok(())
    }

    fn load_conversation_profile(
        &self,
        session: &CoreSession,
        id: Uuid,
    ) -> Result<ConversationProfileEvidence> {
        let admission = AdmissionService::new(&self.store);
        admission.current_core(session)?;
        let row = self
            .store
            .load_projection(&profile_key(id))
            .map_err(persistence)?
            .ok_or_else(|| {
                denied("Conversation setup required: no qualified native execution profile")
            })?;
        let record: ProfileRecord = serde_json::from_value(row.value).map_err(persistence)?;
        let profile = record.evidence;
        if record.revoked
            || record.core_instance != session.instance()
            || record.core_generation != session.generation()
            || profile.id != id
            || profile.expires_at_ms <= now_ms()
        {
            return Err(denied(
                "Conversation profile expired, was revoked, or belongs to an earlier lifecycle",
            ));
        }
        admission.validate_connection(&profile.connection)?;
        codeswitch_providers::qualification::verify_file_identity(&profile.runtime)
            .map_err(persistence)?;
        profile.working_directory.verify()?;
        Ok(profile)
    }
}

impl CoordinatorService {
    /// Find only previously enrolled exact native launch evidence. Lookup is not
    /// enrollment and never reconnects an app-disconnected provider.
    pub fn conversation_profile_for_launch(
        &self,
        session: &CoreSession,
        provider: ProviderKind,
        launch_digest: &str,
        root: &std::path::Path,
    ) -> Result<Uuid> {
        let row = self
            .store
            .load_projection(&format!("conversation.launch-profile.v1.{launch_digest}"))
            .map_err(persistence)?
            .ok_or_else(|| {
                denied("Conversation setup required: this native launch has not been qualified")
            })?;
        let id: Uuid = serde_json::from_value(row.value).map_err(persistence)?;
        self.conversation_profile(session, id, provider, launch_digest, root)?;
        Ok(id)
    }

    fn conversation_owner(
        &self,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
    ) -> Result<(Uuid, AdmissionSubject, WorkingCopyBinding)> {
        let project = self.project_activity_writer(session, owners.writer)?;
        let fence = crate::project_lifecycle::active_project_fence(&self.store, project)?;
        if fence.generation != request.lifecycle_generation {
            return Err(denied(
                "Project lifecycle changed after conversation preparation",
            ));
        }
        let run = self.inspect_project_run(session, owners.run)?;
        if run.phase != crate::project_activity::RunPhase::Running
            || run.project_id != project
            || run.run_id != owners.writer.run_id
            || run.conversation_id != request.conversation_id.to_string()
            || run.working_copy != owners.writer.working_copy
        {
            return Err(denied("Conversation execution owner or copy changed"));
        }
        let subject = AdmissionSubject::Conversation {
            run_id: run.run_id,
            action_id: run.run_id,
            generation: owners.writer.generation,
            purpose: request.purpose,
        };
        Ok((project, subject, run.working_copy))
    }

    /// Compare the coding process's own effective credential report with the
    /// qualified profile. Raw account/config bodies are never persisted here.
    pub fn verify_conversation_codex_credentials(
        &self,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
        account: &serde_json::Value,
        configuration: &serde_json::Value,
    ) -> Result<()> {
        let _gate = self.store.dispatch_guard().map_err(persistence)?;
        self.conversation_owner(session, owners, request)?;
        let profile = self.load_conversation_profile(session, request.profile_id)?;
        let (native_account, credential_digest) =
            codeswitch_providers::connection::ordinary::codex_credential_route(
                account,
                configuration,
            )
            .map_err(persistence)?;
        if profile.connection.provider != ProviderKind::Codex
            || profile.provider_account != native_account
            || profile.connection.configuration_digest != credential_digest
        {
            return Err(denied(
                "The coding process credential route differs from its qualified profile",
            ));
        }
        Ok(())
    }

    /// Creates a single-use permit for the exact actual provider frame. This
    /// shares the ordinary admission ledger, acknowledgments and account budgets.
    pub fn admit_conversation(
        &self,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
        account: &str,
        frame: &[u8],
    ) -> Result<AdmissionReceipt> {
        validate_command(&request.command_id)?;
        if frame.is_empty()
            || frame.len() > MAX_INPUT_BYTES
            || request.dispatch_id.is_nil()
            || !valid_digest(&request.context_digest)
            || !valid_digest(&request.settings_digest)
        {
            return Err(invalid("Invalid bounded conversation submission"));
        }
        let admission = AdmissionService::new(&self.store);
        let digest = hash(
            &serde_json::to_vec(&(
                "conversationSubmissionV1",
                session.instance(),
                session.generation(),
                request,
                account,
                hash(frame),
            ))
            .map_err(persistence)?,
        );
        if let Some(record) = admission.original_attempt(&request.command_id, &digest)? {
            return Ok(AdmissionReceipt {
                record,
                duplicate: true,
                permit: None,
            });
        }
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        // Recheck after waiting for another sender/setting operation.
        if let Some(record) = admission.original_attempt(&request.command_id, &digest)? {
            return Ok(AdmissionReceipt {
                record,
                duplicate: true,
                permit: None,
            });
        }
        let (project, subject, binding) = self.conversation_owner(session, owners, request)?;
        let lifecycle = crate::project_lifecycle::active_project_fence(&self.store, project)?;
        let profile = self.load_conversation_profile(session, request.profile_id)?;
        if profile.provider_account != account
            || !profile.purposes.contains(&request.purpose)
            || profile.working_directory.canonical_path != owners.writer.root_path
        {
            return Err(denied(
                "Conversation account, purpose or workspace differs from qualification",
            ));
        }
        let mut snapshot = admission.snapshot()?;
        if snapshot.attempts.contains_key(&request.dispatch_id)
            || snapshot.attempts.values().any(|a| a.subject == subject)
        {
            return Err(denied(
                "This conversation turn already has an admitted attempt",
            ));
        }
        let mode = request.purpose.mode();
        let policy = eligible_policy(
            &snapshot,
            project,
            profile.policy_revision,
            profile.policy_profile_id,
            mode,
        )?;
        check_capacity(&snapshot, policy, &profile.connection)?;
        let request_hash = hash(frame);
        let acknowledgment_hash =
            acknowledgment_hash(&snapshot, project, &profile.connection, &request_hash)?;
        let ack = request
            .acknowledgment_id
            .map(|id| {
                let ack = snapshot
                    .acknowledgments
                    .get(&id)
                    .ok_or_else(|| denied("Directed turn acknowledgment missing"))?;
                if ack.subject != subject
                    || ack.project_id != project
                    || ack.profile_id != profile.id
                    || ack.policy_revision != profile.policy_revision
                    || ack.request_hash != acknowledgment_hash
                    || ack.consumed_by.is_some()
                    || ack.expires_at_ms <= now_ms()
                {
                    return Err(denied(
                        "Directed turn acknowledgment is stale or differs from this request",
                    ));
                }
                Ok(ack.clone())
            })
            .transpose()?;
        admit_inference(
            &InferenceRequest {
                provider: profile.connection.provider,
                turn_id: subject.action_id().to_string(),
                account_id: profile.connection.id.to_string(),
                binding_revision: profile.connection.generation,
                mode,
                now_ms: now_ms(),
                acknowledgment: ack.as_ref().map(|a| TurnAcknowledgment {
                    id: a.id.to_string(),
                    turn_id: subject.action_id().to_string(),
                    account_id: profile.connection.id.to_string(),
                    binding_revision: profile.connection.generation,
                    expires_at_ms: a.expires_at_ms,
                    consumed: false,
                }),
            },
            &BillingEvidence {
                provider: profile.connection.provider,
                account_id: profile.connection.id.to_string(),
                binding_revision: profile.connection.generation,
                authentication: AuthenticationMode::ProviderSubscription,
                charge_exposure: profile.charge_exposure,
                credential_precedence_verified: true,
                native_profile_qualified: true,
            },
        )
        .map_err(|e| denied(&e.to_string()))?;
        let acknowledged_by = if profile.charge_exposure == ChargeExposure::Unknown {
            ack.map(|a| a.id)
        } else {
            None
        };
        if let Some(id) = acknowledged_by {
            snapshot
                .acknowledgments
                .get_mut(&id)
                .ok_or_else(|| invalid("Acknowledgment disappeared"))?
                .consumed_by = Some(request.dispatch_id);
        }
        let record = AdmittedAttempt {
            dispatch_id: request.dispatch_id,
            subject,
            project_id: project,
            conversation_id: request.conversation_id,
            profile_id: profile.id,
            profile_hash: profile.launch_digest.clone(),
            launch_command_digest: Some(profile.launch_digest.clone()),
            runtime_policy: Some(crate::runtime_policy::storage::bind(
                &self.store,
                &gate,
                self.runtime_policy_trust,
                profile.connection.provider,
                &profile.connection.runtime_version,
                crate::runtime_policy::PolicyAuthMode::ProviderSubscription,
            )?),
            connection: profile.connection.clone(),
            policy_revision: profile.policy_revision,
            request_hash,
            request_bytes: frame.len(),
            context_hash: request.context_digest.clone(),
            input_hash: request.settings_digest.clone(),
            intent_digest: hash(
                &serde_json::to_vec(&(
                    request,
                    &binding,
                    configuration_hash(&snapshot, project, &profile.connection)?,
                ))
                .map_err(persistence)?,
            ),
            worker_slot: None,
            managed_workspace: None,
            runner_instance: owners.run.run_id,
            core_instance: session.instance(),
            core_generation: session.generation(),
            mode,
            acknowledged_by,
            state: AdmissionState::Reserved,
            request_digest: digest.clone(),
            supervisor_trigger: None,
        };
        let revision = snapshot.revision;
        snapshot.revision += 1;
        snapshot.last_command_digest = digest.clone();
        snapshot.attempts.insert(record.dispatch_id, record.clone());
        self.store.commit_with_inventory_with_dispatch(&gate, KEY, revision, &request.command_id, &serde_json::to_value(snapshot).map_err(persistence)?, &[NewEvent::new(project.to_string(),"conversationInferenceAdmitted",serde_json::json!({"dispatchId":record.dispatch_id,"runId":owners.run.run_id,"purpose":request.purpose,"profileId":profile.id}))], &[], &[lifecycle.projection_guard], &admission_inventory(vec![InventoryAttribution::project(project.to_string())])).map_err(persistence)?;
        Ok(AdmissionReceipt {
            record,
            duplicate: false,
            permit: Some(DispatchPermit {
                dispatch_id: request.dispatch_id,
                core_instance: session.instance(),
                core_generation: session.generation(),
                request_digest: digest,
                supervisor_trigger: None,
            }),
        })
    }

    /// Consume the only admission permit. Claim commits before returning the
    /// sealed live transmission; a lost claim reply cannot create another one.
    #[allow(clippy::too_many_arguments)]
    pub fn claim_conversation(
        &self,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
        account: &str,
        permit: DispatchPermit,
        original_frame: &[u8],
    ) -> Result<ConversationTransmission> {
        self.with_conversation_dispatch(
            session,
            owners,
            request,
            account,
            Some(permit),
            original_frame,
            || {
                Ok(ConversationTransmission {
                    dispatch_id: request.dispatch_id,
                    core_instance: session.instance(),
                    core_generation: session.generation(),
                    frame: original_frame.to_vec(),
                    offset: 0,
                    write_uncertain: false,
                    #[cfg(unix)]
                    egress_owner: None,
                    egress_uncertain: false,
                    egress_revoked: None,
                })
            },
        )
    }

    /// Write only the next bounded slice of the original frame. Progress is
    /// recorded in the live handle before returning, so a lost caller reply
    /// cannot resend offset zero. An ambiguous error or unwinding callback
    /// permanently fences this handle; only WouldBlock proves zero bytes.
    #[allow(clippy::too_many_arguments)]
    pub fn write_conversation(
        &self,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
        account: &str,
        transmission: &mut ConversationTransmission,
        write: impl FnOnce(&[u8]) -> std::io::Result<usize>,
    ) -> Result<std::io::Result<usize>> {
        if transmission.dispatch_id != request.dispatch_id
            || transmission.core_instance != session.instance()
            || transmission.core_generation != session.generation()
            || transmission.write_uncertain
            || transmission.egress_unavailable()
            || transmission.complete()
        {
            return Err(denied(
                "The original live transmission is unavailable or complete",
            ));
        }
        let end = transmission
            .offset
            .saturating_add(16 * 1024)
            .min(transmission.frame.len());
        // Disjoint borrows retain the immutable frame while the guarded callback
        // advances only the private native cursor.
        let frame = &transmission.frame;
        let offset = &mut transmission.offset;
        let uncertain = &mut transmission.write_uncertain;
        self.with_conversation_dispatch(session, owners, request, account, None, frame, || {
            *uncertain = true;
            let result = write(&frame[*offset..end]);
            match &result {
                Ok(count) if *count > 0 && *count <= end - *offset => {
                    *offset += *count;
                    *uncertain = false;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    *uncertain = false;
                }
                Ok(_) => return Err(denied("Native transport reported an invalid write count")),
                Err(_) => {}
            }
            Ok(result)
        })
    }

    // Internal gate only. Public callers must present either the original
    // permit to claim or its sealed live transmission for subsequent writes.
    #[allow(clippy::too_many_arguments)]
    fn with_conversation_dispatch<T>(
        &self,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
        account: &str,
        permit: Option<DispatchPermit>,
        original_frame: &[u8],
        write: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        let admission = AdmissionService::new(&self.store);
        let (project, subject, binding) = self.conversation_owner(session, owners, request)?;
        let lifecycle = crate::project_lifecycle::active_project_fence(&self.store, project)?;
        let profile = self.load_conversation_profile(session, request.profile_id)?;
        let mut snapshot = admission.snapshot()?;
        let record = snapshot
            .attempts
            .get(&request.dispatch_id)
            .ok_or_else(|| denied("Conversation has no inference admission"))?
            .clone();
        if record.subject != subject
            || record.project_id != project
            || record.core_instance != session.instance()
            || record.core_generation != session.generation()
            || record.connection != profile.connection
            || record.profile_hash != profile.launch_digest
            || record.profile_id != profile.id
            || record.request_hash != hash(original_frame)
            || record.request_bytes != original_frame.len()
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
            || profile.provider_account != account
            || profile.working_directory.canonical_path != owners.writer.root_path
        {
            return Err(denied("Conversation admission identity changed"));
        }
        eligible_policy(
            &snapshot,
            project,
            profile.policy_revision,
            profile.policy_profile_id,
            record.mode,
        )?;
        check_reserved_capacity(&snapshot, &record)?;
        crate::runtime_policy::storage::recheck(
            &self.store,
            &gate,
            self.runtime_policy_trust,
            record.runtime_policy.as_ref(),
            record.connection.provider,
            &record.connection.runtime_version,
            crate::runtime_policy::PolicyAuthMode::ProviderSubscription,
        )?;
        let ack_expiry = validate_claimed_ack(&snapshot, &record)?;
        if let Some(permit) = permit {
            if permit.dispatch_id != record.dispatch_id
                || permit.core_instance != session.instance()
                || permit.core_generation != session.generation()
                || permit.request_digest != record.request_digest
                || record.state != AdmissionState::Reserved
                || permit.supervisor_trigger.is_some()
            {
                return Err(denied(
                    "Conversation permit differs from its unused reservation",
                ));
            }
            let revision = snapshot.revision;
            snapshot.revision += 1;
            snapshot.last_command_digest =
                hash(&serde_json::to_vec(&("conversationClaim", &record)).map_err(persistence)?);
            snapshot
                .attempts
                .get_mut(&record.dispatch_id)
                .ok_or_else(|| invalid("Admission disappeared"))?
                .state = AdmissionState::Claimed;
            self.store
                .commit_with_inventory_with_dispatch(
                    &gate,
                    KEY,
                    revision,
                    &format!("conversation-claim:{}", record.dispatch_id),
                    &serde_json::to_value(snapshot).map_err(persistence)?,
                    &[NewEvent::new(
                        project.to_string(),
                        "conversationSubmissionClaimed",
                        serde_json::json!({"dispatchId":record.dispatch_id}),
                    )],
                    &[],
                    &[lifecycle.projection_guard],
                    &admission_inventory(vec![InventoryAttribution::project(project.to_string())]),
                )
                .map_err(persistence)?;
        } else if record.state != AdmissionState::Claimed {
            return Err(denied("Conversation is not a claimed native dispatch"));
        }
        if profile.expires_at_ms <= now_ms() || ack_expiry.is_some_and(|expiry| expiry <= now_ms())
        {
            return Err(denied("Conversation authorization expired before write"));
        }
        crate::runtime_policy::storage::recheck(
            &self.store,
            &gate,
            self.runtime_policy_trust,
            record.runtime_policy.as_ref(),
            record.connection.provider,
            &record.connection.runtime_version,
            crate::runtime_policy::PolicyAuthMode::ProviderSubscription,
        )?;
        write()
    }
}

impl CoordinatorService {
    /// Metadata/setup frames cannot infer. Recheck launch and account policy
    /// beneath the same gate used by disconnect and policy changes.
    pub fn with_conversation_preflight<T>(
        &self,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
        action: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let _gate = self.store.dispatch_guard().map_err(persistence)?;
        let (project, _, _) = self.conversation_owner(session, owners, request)?;
        let profile = self.load_conversation_profile(session, request.profile_id)?;
        if !profile.purposes.contains(&request.purpose)
            || profile.working_directory.canonical_path != owners.writer.root_path
        {
            return Err(denied("Conversation purpose or workspace is not qualified"));
        }
        let admission = AdmissionService::new(&self.store);
        let snapshot = admission.snapshot()?;
        let policy = eligible_policy(
            &snapshot,
            project,
            profile.policy_revision,
            profile.policy_profile_id,
            request.purpose.mode(),
        )?;
        check_capacity(&snapshot, policy, &profile.connection)?;
        if profile.charge_exposure == ChargeExposure::Metered
            || (profile.charge_exposure == ChargeExposure::Unknown
                && request.purpose.mode() == InferenceMode::Unattended)
        {
            return Err(denied(
                "Unattended or metered conversation is not eligible for subscription admission",
            ));
        }
        action()
    }
}

#[cfg(test)]
#[path = "conversation_admission_tests.rs"]
mod tests;

impl CoordinatorService {
    /// Native settings path; revocation shares the transport dispatch gate.
    /// Existing receipts and unknown reservations remain preserved.
    pub fn revoke_conversation_profile(
        &self,
        session: &CoreSession,
        command_id: &str,
        profile_id: Uuid,
    ) -> Result<()> {
        validate_command(command_id)?;
        let key = profile_key(profile_id);
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        AdmissionService::new(&self.store).current_core(session)?;
        if let Some(original) = self
            .store
            .read_admission_original(&key, command_id)
            .map_err(persistence)?
        {
            let record: ProfileRecord =
                serde_json::from_value(original.value).map_err(persistence)?;
            if record.evidence.id != profile_id || !record.revoked {
                return Err(denied("Original profile revocation changed"));
            }
            return Ok(());
        }
        let row = self
            .store
            .load_projection(&key)
            .map_err(persistence)?
            .ok_or_else(|| denied("Unknown conversation profile"))?;
        let mut record: ProfileRecord = serde_json::from_value(row.value).map_err(persistence)?;
        if record.evidence.id != profile_id {
            return Err(denied("Conversation profile identity mismatch"));
        }
        record.revoked = true;
        self.store
            .commit_with_inventory_with_dispatch(
                &gate,
                &key,
                row.revision,
                command_id,
                &serde_json::to_value(record).map_err(persistence)?,
                &[],
                &[],
                &[],
                &admission_inventory(vec![]),
            )
            .map_err(persistence)?;
        Ok(())
    }
}

impl CoordinatorService {
    pub fn conversation_project_generation(
        &self,
        session: &CoreSession,
        writer: &DirectChatWriter,
    ) -> Result<u64> {
        let _gate = self.store.dispatch_guard().map_err(persistence)?;
        let project = self.project_activity_writer(session, writer)?;
        Ok(crate::project_lifecycle::active_project_fence(&self.store, project)?.generation)
    }
}

impl CoordinatorService {
    /// Called only after the original ordinary writer has independently closed.
    /// Reconciliation frees active capacity, not the total attempt charge/count,
    /// and does not assert cost certainty, containment or permission to replay.
    pub fn reconcile_conversation_after_owner(
        &self,
        session: &CoreSession,
        dispatch_id: Uuid,
    ) -> Result<()> {
        let admission = AdmissionService::new(&self.store);
        let snapshot = admission.snapshot()?;
        let Some(record) = snapshot.attempts.get(&dispatch_id) else {
            return Ok(());
        };
        if !matches!(record.subject, AdmissionSubject::Conversation { .. })
            || record.core_instance != session.instance()
            || record.core_generation != session.generation()
        {
            return Err(denied("Conversation reconciliation owner changed"));
        }
        if record.state == AdmissionState::Reconciled {
            return Ok(());
        }
        admission.reconcile_reservation(
            session,
            &format!("conversation-reconcile-{dispatch_id}"),
            snapshot.revision,
            dispatch_id,
        )?;
        Ok(())
    }
}

#[path = "conversation_spending.rs"]
mod spending;
pub use spending::ConversationUsageApproval;

#[path = "conversation_enrollment.rs"]
mod enrollment;
pub use enrollment::{
    ConversationAttemptLimits, ConversationEnrollment, ConversationEnrollmentSelection,
    ConversationEnrollmentView,
};

#[path = "conversation_profile_authorization.rs"]
mod profile_authorization;
pub use profile_authorization::{
    ConversationProfileAuthorization, ConversationProfileAuthorizationView,
};

impl CoordinatorService {
    /// Serializes the original in-memory stop flag with outbound dispatch. This
    /// cancels future bounded writes only; it neither settles nor releases owners.
    pub fn fence_conversation_stop(
        &self,
        session: &CoreSession,
        stop: &std::sync::atomic::AtomicBool,
    ) -> Result<()> {
        let _gate = self.store.dispatch_guard().map_err(persistence)?;
        stop.store(true, std::sync::atomic::Ordering::Release);
        AdmissionService::new(&self.store).current_core(session)?;
        Ok(())
    }
}
