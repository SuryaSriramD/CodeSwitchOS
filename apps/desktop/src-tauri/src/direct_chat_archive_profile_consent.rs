//! Original prelaunch consent only. Provider tool replies keep their separate
//! unavailable archive capability; saved history cannot recreate this owner.
use super::*;
use codeswitch_orchestrator::admission::conversation::ConversationProfileAuthorizationView;

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ConsentState {
    Pending,
    Queued,
    Applied,
    Declined,
    RecoveryRequired,
}
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Decision {
    ApproveOnce,
    Decline,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Observation {
    version: u8,
    project_id: Uuid,
    conversation_id: Uuid,
    turn_id: Uuid,
    original_command_id: Uuid,
    preview: ConversationProfileAuthorizationView,
    state: ConsentState,
    reply_command_id: Option<Uuid>,
    decision: Option<Decision>,
}
pub(super) struct RetainedConsent {
    preview: ConversationProfileAuthorizationView,
    response: Option<(Uuid, Decision)>,
    state: ConsentState,
}
impl PendingPublications {
    fn observe_profile_consent(&self, key: PendingKey) -> Result<Option<Observation>> {
        let worker = self.workers.get(&key).ok_or(INVALID)?;
        let Some(consent) = worker.profile_consent.as_ref() else {
            return Ok(None);
        };
        // Even settled decision metadata must remain readable through its exact
        // original project/copy/Core/lifecycle owner. A saved preview alone is
        // insufficient after source replacement or deletion.
        let current = self.send_profile_authorization(key)?;
        if consent.state == ConsentState::Pending && !worker.control.requested() {
            let current = current.ok_or(INVALID)?;
            checked(
                serde_json::to_value(&current).map_err(|_| INVALID)?
                    == serde_json::to_value(&consent.preview).map_err(|_| INVALID)?,
            )?;
        }
        let state = if worker.control.requested()
            && matches!(consent.state, ConsentState::Pending | ConsentState::Queued)
        {
            ConsentState::RecoveryRequired
        } else {
            consent.state
        };
        Ok(Some(Observation {
            version: 1,
            project_id: worker.identity.project_id,
            conversation_id: worker.identity.conversation_id,
            turn_id: worker.identity.turn_id,
            original_command_id: worker.identity.request_id,
            preview: consent.preview.clone(),
            state,
            reply_command_id: consent.response.map(|r| r.0),
            decision: consent.response.map(|r| r.1),
        }))
    }
    pub(super) fn advance_profile_consent(&mut self, key: PendingKey) -> Result<()> {
        if self
            .workers
            .get(&key)
            .ok_or(INVALID)?
            .profile_consent
            .is_none()
        {
            let preview = self.send_profile_authorization(key)?.ok_or(INVALID)?;
            let bytes = serde_json::to_vec(&preview)
                .map_err(|_| INVALID)?
                .len()
                .checked_add(std::mem::size_of::<RetainedConsent>())
                .ok_or(INVALID)?;
            checked(bytes <= 64 * 1024)?;
            let next = self
                .originals
                .retained_bytes
                .checked_add(bytes)
                .filter(|n| *n <= MAX_BODY_BYTES)
                .ok_or(INVALID)?;
            let worker = self.workers.get_mut(&key).ok_or(INVALID)?;
            worker.bytes = worker.bytes.checked_add(bytes).ok_or(INVALID)?;
            worker.profile_consent = Some(RetainedConsent {
                preview,
                response: None,
                state: ConsentState::Pending,
            });
            worker.phase = Phase::ProfileAuthorization;
            self.originals.retained_bytes = next;
        }
        let consent = self
            .workers
            .get(&key)
            .and_then(|w| w.profile_consent.as_ref())
            .ok_or(INVALID)?;
        let Some((_, decision)) = consent.response else {
            return Ok(());
        };
        checked(consent.state == ConsentState::Queued)?;
        let challenge = consent.preview.id;
        // Spend the queued application before any durable write. An unknown
        // commit leaves this original held; no automatic second application.
        self.workers
            .get_mut(&key)
            .and_then(|w| w.profile_consent.as_mut())
            .ok_or(INVALID)?
            .state = ConsentState::RecoveryRequired;
        if decision == Decision::Decline {
            let worker = self.workers.get_mut(&key).ok_or(INVALID)?;
            worker.control.request_stop();
            worker.profile_consent.as_mut().ok_or(INVALID)?.state = ConsentState::Declined;
            return Ok(());
        }
        self.authorize_send_profile(key, challenge)?;
        let worker = self.workers.get_mut(&key).ok_or(INVALID)?;
        worker.profile_consent.as_mut().ok_or(INVALID)?.state = ConsentState::Applied;
        worker.phase = Phase::Startup;
        Ok(())
    }
    pub(super) fn fail_profile_consent(&mut self, key: PendingKey) {
        if let Some(consent) = self
            .workers
            .get_mut(&key)
            .and_then(|w| w.profile_consent.as_mut())
        {
            if matches!(consent.state, ConsentState::Pending | ConsentState::Queued) {
                consent.state = ConsentState::RecoveryRequired;
            }
        }
    }
    fn queue_profile_consent(&mut self, request: &ReplyRequest) -> Result<Option<PendingKey>> {
        let project = uuid(&request.project_id)?;
        let conversation = uuid(&request.conversation_id)?;
        let turn = uuid(&request.turn_id)?;
        let challenge = uuid(&request.request_id)?;
        let command = uuid(&request.command_id)?;
        let mut selected = None;
        for (key, worker) in &self.workers {
            if worker.identity.project_id == project
                && worker.identity.conversation_id == conversation
                && worker.identity.turn_id == turn
                && worker
                    .profile_consent
                    .as_ref()
                    .is_some_and(|c| c.preview.id == challenge)
            {
                checked(selected.replace(*key).is_none())?;
            }
        }
        let Some(key) = selected else { return Ok(None) };
        let decision = match &request.response {
            RequestReply::Approval { decision }
                if *decision == provider::ApprovalDecision::ApproveOnce =>
            {
                Decision::ApproveOnce
            }
            RequestReply::Approval { decision }
                if *decision == provider::ApprovalDecision::Decline =>
            {
                Decision::Decline
            }
            _ => {
                return Err(
                    "This original request accepts only its provider-profile decision.".into(),
                )
            }
        };
        let worker = self.workers.get(&key).ok_or(INVALID)?;
        let consent = worker.profile_consent.as_ref().ok_or(INVALID)?;
        if let Some(original) = consent.response {
            checked(original == (command, decision))?;
            return Ok(Some(key));
        }
        checked(!worker.control.requested() && consent.state == ConsentState::Pending)?;
        self.observe_profile_consent(key)?.ok_or(INVALID)?;
        let worker = self.workers.get_mut(&key).ok_or(INVALID)?;
        let consent = worker.profile_consent.as_mut().ok_or(INVALID)?;
        consent.response = Some((command, decision));
        consent.state = if decision == Decision::Decline {
            ConsentState::Declined
        } else {
            ConsentState::Queued
        };
        if decision == Decision::Decline {
            worker.control.request_stop();
        }
        Ok(Some(key))
    }
}
impl DirectChatBroker {
    /// Select existing live custody only; no service is constructed by a status
    /// or reply call. Exact native backend identity is revalidated independently.
    fn retained_profile_service(&self, backend: &Backend) -> Result<Option<Arc<ChatService>>> {
        let service = self.service.lock().map_err(|_| INVALID)?.clone();
        let Some(service) = service else {
            return Ok(None);
        };
        if !matches!(&service.storage_source, service::StorageSource::Archive(_)) {
            return Ok(None);
        }
        service::same_application_lock(
            &service.backend._application_lock,
            &backend._application_lock,
        )?;
        checked(
            Arc::ptr_eq(&service.backend.service, &backend.service)
                && Arc::ptr_eq(&service.backend.session, &backend.session)
                && Arc::ptr_eq(&service.backend.blobs, &backend.blobs)
                && service.backend.workspace_root == backend.workspace_root,
        )?;
        service.require_archive_current()?;
        Ok(Some(service))
    }
    pub(in crate::direct_chat) fn annotate_original_profile_consent(
        &self,
        backend: &Backend,
        status: &mut Status,
    ) -> Result<()> {
        status.original_profile_authorization = None;
        let Some(service) = self.retained_profile_service(backend)? else {
            return Ok(());
        };
        let Some((project, conversation, command, turn)) = wire::profile_consent_target(status)
        else {
            return Ok(());
        };
        let (project, conversation, command, turn) = (
            uuid(project)?,
            uuid(conversation)?,
            uuid(command)?,
            uuid(turn)?,
        );
        let pending = service
            .pending_publications
            .try_lock()
            .map_err(|_| "Original profile status is busy; refresh the same message.")?;
        let mut observation = None;
        for (key, worker) in &pending.workers {
            if worker.identity.project_id == project
                && worker.identity.conversation_id == conversation
                && worker.identity.request_id == command
                && worker.identity.turn_id == turn
            {
                if let Some(found) = pending.observe_profile_consent(*key)? {
                    checked(observation.replace(found).is_none())?;
                }
            }
        }
        status.original_profile_authorization = observation;
        Ok(())
    }
    pub(in crate::direct_chat) fn reply_original_profile_consent(
        &self,
        backend: &Backend,
        request: &ReplyRequest,
    ) -> Result<Option<Status>> {
        let Some(service) = self.retained_profile_service(backend)? else {
            return Ok(None);
        };
        let mut pending = service.pending_publications.lock().map_err(|_| INVALID)?;
        let Some(key) = pending.queue_profile_consent(request)? else {
            return Ok(None);
        };
        // This acknowledgment never joins a native thread or waits for consent
        // application. The existing original worker consumes the fixed decision.
        let worker = pending.workers.get(&key).ok_or(INVALID)?;
        let mut status = wire::send_retained(
            &worker.identity,
            match worker.control.provider() {
                codeswitch_storage::ordinary_archive::ArchiveProvider::Codex => ChatProvider::Codex,
                codeswitch_storage::ordinary_archive::ArchiveProvider::Claude => {
                    ChatProvider::Claude
                }
            },
            "Your provider-profile decision is retained for this message.",
        )?;
        status.original_profile_authorization = pending.observe_profile_consent(key)?;
        Ok(Some(status))
    }
}

#[cfg(test)]
#[path = "direct_chat_archive_profile_consent_tests.rs"]
mod tests;
