//! Evidence-only bridge for the pre-existing ordinary native execution path.
//! No qualified admission producer is installed by this module. Admission,
//! account and measured runtime provenance remain unavailable unless observed
//! by a separate accepting integration; these receipts never authorize inference.
use super::*;
use codeswitch_orchestrator::{
    chat_evidence::{
        AppendChatEvidence, ChatEvidenceData, ChatEvidenceIdentity, ChatObservationInput,
        RawChatEvidenceInput,
    },
    chat_evidence_outbox::{ChatEvidenceDelivery, ChatEvidenceDeliveryState},
};
use sha2::{Digest, Sha256};

fn stable_id(source: &str, purpose: &str) -> Uuid {
    let hash = Sha256::digest(format!("codeswitch-chat-evidence-v1:{purpose}:{source}").as_bytes());
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash[..16]);
    Uuid::from_bytes(bytes)
}
pub(super) fn native_child_event_id(command: Uuid) -> Uuid {
    stable_id(&command.to_string(), "retained-native-output-child")
}
fn input_id(command: &str) -> Uuid {
    stable_id(command, "accepted-input")
}
fn identity(
    c: &Conversation,
    t: &Turn,
    inherited: Option<&ChatEvidenceIdentity>,
) -> Result<ChatEvidenceIdentity> {
    let mut value = inherited.cloned().unwrap_or(ChatEvidenceIdentity {
        project_id: uuid(&c.project_id)?,
        conversation_id: uuid(&c.id)?,
        turn_id: uuid(&t.id)?,
        originating_request_id: uuid(&t.command_id)?,
        run_id: None,
        provider: match c.provider {
            ChatProvider::Codex => codeswitch_orchestrator::Provider::Codex,
            ChatProvider::Claude => codeswitch_orchestrator::Provider::Claude,
        },
        native_session_id: None,
        account_binding: None,
        runtime_version: None,
        runtime_fingerprint: None,
        requested_model: t.requested_settings.model.clone(),
        effective_model: None,
        requested_effort: t.requested_settings.effort.clone(),
        effective_effort: None,
        admission_id: None,
    });
    if value.project_id != uuid(&c.project_id)?
        || value.conversation_id != uuid(&c.id)?
        || value.turn_id != uuid(&t.id)?
        || value.originating_request_id != uuid(&t.command_id)?
    {
        return Err("Original chat evidence identity changed".into());
    }
    value.native_session_id = c
        .native_session
        .as_ref()
        .map(|session| session.id.clone())
        .or(value.native_session_id);
    value.effective_model = t.effective_model.clone().or(value.effective_model);
    value.effective_effort = t.effective_effort.clone().or(value.effective_effort);
    Ok(value)
}
fn observation(
    event_id: Uuid,
    data: ChatEvidenceData,
    source_event_id: Option<String>,
) -> ChatObservationInput {
    ChatObservationInput { event_id, source_event_id, data, normalized_pre_redacted: false,
        raw: RawChatEvidenceInput::Unavailable { reason: "This is a normalized native observation; its original provider JSON is not captured by this event.".into() } }
}
/// Freeze source evidence once before publication. Parsing/normalization does
/// not assert provider admission. The caller supplies actual original custody.
pub(super) fn effect_request(
    c: &Conversation,
    t: &Turn,
    inherited: Option<&ChatEvidenceIdentity>,
    run_id: Uuid,
    effect: &Effect,
) -> Result<Option<AppendChatEvidence>> {
    let mut provenance = identity(c, t, inherited)?;
    if provenance.run_id.is_some_and(|prior| prior != run_id) {
        return Err("Original native evidence run changed".into());
    }
    provenance.run_id = Some(run_id);
    let mut source_id = None;
    let mut captured_raw = None;
    let data = match effect {
        Effect::ProtocolObservation {
            source_event_id,
            value,
        } => {
            source_id = source_event_id.clone();
            captured_raw = Some(
                if serde_json::to_vec(value)
                    .map_err(|error| error.to_string())?
                    .len()
                    <= 256 * 1024
                {
                    RawChatEvidenceInput::Captured {
                        value: value.clone(),
                        pre_redacted: false,
                    }
                } else {
                    RawChatEvidenceInput::Omitted {
                        reason: "Parsed provider frame exceeds the 256 KiB raw evidence limit."
                            .into(),
                    }
                },
            );
            ChatEvidenceData::ProviderObservation {
                name: "providerProtocol".into(),
                summary: value
                    .get("method")
                    .or_else(|| value.get("type"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("response")
                    .chars()
                    .take(256)
                    .collect(),
            }
        }
        Effect::Session(session) => {
            provenance.native_session_id = Some(session.id.clone());
            // NativeSession::new copies the adapter pin into this field;
            // it is not a version reported by the coding subprocess.
            ChatEvidenceData::ProviderObservation {
                    name: "nativeSession".into(),
                    summary: format!(
                        "Native session {} observed; pinned adapter runtime {} (actual runtime version unavailable).",
                        session.id, session.runtime_version
                    ),
                }
        }
        Effect::Settings { model, effort } => {
            provenance.effective_model = model.clone().or(provenance.effective_model);
            provenance.effective_effort = effort.clone().or(provenance.effective_effort);
            ChatEvidenceData::ProviderObservation {
                name: "effectiveSettings".into(),
                summary: serde_json::json!({"model":model,"effort":effort}).to_string(),
            }
        }
        Effect::StreamMessage { id, text, complete } => {
            if !complete {
                return Ok(None);
            }
            source_id = Some(id.clone());
            ChatEvidenceData::AssistantMessage {
                text: text.clone(),
                complete: *complete,
            }
        }
        Effect::CommandCompleted {
            command,
            output,
            exit_code,
        } => ChatEvidenceData::ProviderCommandResult {
            command: command.clone(),
            output: output.clone(),
            exit_code: exit_code.and_then(|code| i32::try_from(code).ok()),
        },
        Effect::FilesChanged { text, paths } => ChatEvidenceData::FileObservation {
            summary: text.clone(),
            paths: paths.clone(),
        },
        Effect::Event(kind, text) => ChatEvidenceData::ProviderObservation {
            name: format!("providerEvent:{kind:?}"),
            summary: text.clone(),
        },
        Effect::Usage(usage) => ChatEvidenceData::ProviderObservation {
            name: "usage".into(),
            summary: serde_json::to_string(usage).map_err(|error| error.to_string())?,
        },
        Effect::Request(request) => {
            source_id = Some(request.id.clone());
            ChatEvidenceData::ProviderObservation {
                name: "nativeRequest".into(),
                summary: serde_json::to_string(request).map_err(|error| error.to_string())?,
            }
        }
        Effect::RequestWritten(id) => {
            source_id = Some(id.clone());
            ChatEvidenceData::ProviderObservation {
                name: "nativeRequestWritten".into(),
                summary: "The original native request reply was written.".into(),
            }
        }
        Effect::Resolved(id) => {
            source_id = Some(id.clone());
            ChatEvidenceData::ProviderObservation {
                name: "nativeRequestResolved".into(),
                summary: "The original native request was resolved.".into(),
            }
        }
        Effect::Delivered(ack) => ChatEvidenceData::ProviderObservation {
            name: "inputDelivery".into(),
            summary: if *ack {
                "Provider acknowledged the original turn.".into()
            } else {
                "Input write completed; provider acknowledgment is not established.".into()
            },
        },
        Effect::ContextDelivery {
            manifest_id,
            acknowledged,
        } => ChatEvidenceData::ProviderObservation {
            name: "contextDelivery".into(),
            summary: serde_json::json!({"manifestId":manifest_id,"acknowledged":acknowledged})
                .to_string(),
        },
    };
    let mut observation = observation(Uuid::new_v4(), data, source_id);
    if let Some(raw) = captured_raw {
        observation.raw = raw;
    }
    let request = AppendChatEvidence {
        command_id: Uuid::new_v4(),
        expected_revision: 0,
        identity: provenance,
        observations: vec![observation],
    };
    Ok(Some(request))
}

/// Freeze the original status evidence identity before a retained child save.
/// This is bookkeeping only; account/runtime/admission remain separately proven.
pub(super) fn turn_status_request(
    c: &Conversation,
    t: &Turn,
    inherited: Option<&ChatEvidenceIdentity>,
) -> Result<AppendChatEvidence> {
    Ok(AppendChatEvidence {
        command_id: Uuid::new_v4(),
        expected_revision: 0,
        identity: identity(c, t, inherited)?,
        observations: vec![observation(
            Uuid::new_v4(),
            ChatEvidenceData::TurnStatus {
                phase: serde_json::to_value(&t.phase)
                    .map_err(|error| error.to_string())?
                    .as_str()
                    .ok_or("Invalid turn phase")?
                    .into(),
                detail: t.error.clone(),
            },
            None,
        )],
    })
}

impl ChatService {
    pub(super) fn retain_chat_evidence(
        &self,
        request: &AppendChatEvidence,
    ) -> Result<ChatEvidenceDelivery> {
        #[cfg(test)]
        if self.fail_evidence_retention.load(Ordering::Acquire) {
            return Err("Injected evidence staging failure".into());
        }
        let digest = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(request).map_err(|error| error.to_string())?)
        );
        let staged = match self
            .backend
            .service
            .stage_chat_evidence(&self.backend.session, request)
        {
            Ok(value) => value,
            Err(original) => match self
                .backend
                .service
                .chat_evidence_delivery(&self.backend.session, request.command_id)
                .map_err(|error| error.to_string())?
            {
                Some(value) if value.input_digest == digest => value,
                _ => return Err(original.to_string()),
            },
        };
        if staged.input_digest != digest || staged.state == ChatEvidenceDeliveryState::Omitted {
            return Err("Chat evidence does not match its original active input".into());
        }
        // A proven durable pending descriptor is sufficient for recovery. A
        // canonical append failure never replays the provider operation.
        match self.backend.service.flush_chat_evidence(
            &self.backend.session,
            &self.backend.blobs,
            request.command_id,
        ) {
            Ok(value) if value.state != ChatEvidenceDeliveryState::Omitted => Ok(value),
            Ok(_) => Err("Chat evidence project was deleted".into()),
            Err(error) => match self
                .backend
                .service
                .chat_evidence_delivery(&self.backend.session, request.command_id)
                .map_err(|error| error.to_string())?
            {
                Some(value)
                    if value.input_digest == digest
                        && value.state != ChatEvidenceDeliveryState::Omitted =>
                {
                    Ok(value)
                }
                _ => Err(error.to_string()),
            },
        }
    }
    pub(super) fn retain_accepted_input(&self, c: &Conversation, t: &Turn) -> Result<()> {
        self.retain_input(c, t, false)
    }
    fn retain_input(&self, c: &Conversation, t: &Turn, historical: bool) -> Result<()> {
        self.require_legacy_source()?;
        let command = input_id(&t.command_id);
        let mut provenance = identity(c, t, None)?;
        if historical {
            // The journal's current native session belongs to the conversation,
            // not necessarily this old turn. Never backdate current provenance.
            provenance.native_session_id = None;
            provenance.effective_model = None;
            provenance.effective_effort = None;
        }
        let request = AppendChatEvidence {
            command_id: command,
            expected_revision: 0,
            identity: provenance,
            observations: vec![
                observation(
                    stable_id(&t.command_id, "user-message"),
                    ChatEvidenceData::UserMessage {
                        text: t.prompt.clone(),
                    },
                    None,
                ),
                observation(
                    stable_id(&t.command_id, "input-settings"),
                    ChatEvidenceData::ProviderObservation {
                        name: if historical {
                            "historicalAcceptedInput"
                        } else {
                            "acceptedNativeInput"
                        }
                        .into(),
                        summary: if historical {
                            serde_json::json!({"requestedSettings":t.requested_settings,"selectedSkill":t.selected_skill,"provenanceOmission":"Recovered from the saved legacy turn. Original native session, account, runtime, admission, run and effective settings are unavailable; the current conversation session is not original-turn evidence."}).to_string()
                        } else {
                            serde_json::json!({"requestedSettings":t.requested_settings,"launchSettings":t.launch_settings,"parallelEnabled":t.parallel_enabled,"workingCopyId":t.working_copy_id,"selectedSkill":t.selected_skill,"nativeSessionMeaning":"Intended resume session at input acceptance, not proof that this turn was accepted or executed by the provider."}).to_string()
                        },
                    },
                    None,
                ),
            ],
        };
        self.retain_chat_evidence(&request)?;
        Ok(())
    }
    pub(super) fn retain_user_reply(
        &self,
        c: &Conversation,
        t: &Turn,
        target: &PendingRequest,
        reply: &ReplyRequest,
        recorded: bool,
    ) -> Result<()> {
        self.require_legacy_source()?;
        let command = stable_id(&reply.command_id, "accepted-reply");
        // A durable stage without the corresponding journal acceptance is an
        // uncertain original operation, never permission to re-arm its answer.
        if !recorded
            && self
                .backend
                .service
                .chat_evidence_delivery(&self.backend.session, command)
                .map_err(|error| error.to_string())?
                .is_some()
        {
            return Err("Original reply evidence was retained before its journal acceptance was confirmed. It requires recovery; this response was not submitted again.".into());
        }
        let mut provenance = identity(c, t, None)?;
        // A replay can occur after session replacement. Keep only immutable
        // request linkage; this baseline does not reconstruct execution proof.
        provenance.native_session_id = None;
        provenance.effective_model = None;
        provenance.effective_effort = None;
        self.retain_chat_evidence(&AppendChatEvidence {
            command_id: command, expected_revision: 0, identity: provenance,
            observations: vec![observation(
                stable_id(&reply.command_id, "user-reply"),
                ChatEvidenceData::ProviderObservation {
                    name: "acceptedUserReply".into(),
                    summary: serde_json::json!({
                        "requestId": target.id, "requestKind": target.kind,
                        "replyCommandId": reply.command_id, "response": reply.response,
                        "provenanceOmission": "This reply receipt preserves original request linkage and the user choice; it does not reconstruct native session, account, runtime, run, admission or effective-settings provenance."
                    }).to_string(),
                }, Some(target.id.clone()),
            )],
        })?;
        Ok(())
    }
    pub(super) fn reconcile_accepted_input(
        &self,
        inner: &Inner,
        c: &Conversation,
        command: &str,
    ) -> Result<()> {
        self.require_legacy_source()?;
        let turn = c
            .turns
            .iter()
            .find(|turn| turn.command_id == command)
            .ok_or("Original input is unavailable")?;
        if inner.storage_failed {
            return Err("Original input evidence is retained, but the conversation save needs recovery. Reopen the app; this request will not be dispatched again.".into());
        }
        let delivery = self
            .backend
            .service
            .chat_evidence_delivery(&self.backend.session, input_id(command))
            .map_err(|error| error.to_string())?;
        if let Some(value) = delivery {
            if value.project_id != uuid(&c.project_id)?
                || value.conversation_id != uuid(&c.id)?
                || value.turn_id != uuid(&turn.id)?
                || value.originating_request_id != uuid(command)?
                || value.state == ChatEvidenceDeliveryState::Omitted
            {
                return Err(
                    "The original accepted input evidence no longer matches this conversation"
                        .into(),
                );
            }
            // Preserve the exact original staged descriptor; model/session
            // observations may have changed since input acceptance.
            let current = match self.backend.service.flush_chat_evidence(
                &self.backend.session,
                &self.backend.blobs,
                value.command_id,
            ) {
                Ok(current) => current,
                Err(error) => self
                    .backend
                    .service
                    .chat_evidence_delivery(&self.backend.session, value.command_id)
                    .map_err(|error| error.to_string())?
                    .ok_or_else(|| error.to_string())?,
            };
            if current.command_id != value.command_id
                || current.project_id != value.project_id
                || current.conversation_id != value.conversation_id
                || current.turn_id != value.turn_id
                || current.originating_request_id != value.originating_request_id
                || current.input_digest != value.input_digest
                || current.descriptor_digest != value.descriptor_digest
                || current.state == ChatEvidenceDeliveryState::Omitted
            {
                return Err(
                    "Original accepted input evidence changed during reconciliation".into(),
                );
            }
        } else {
            // A pre-upgrade journal turn is already durable, and is also covered
            // by the frozen historical watermark. Retain its original input
            // once without reconstructing provider raw bytes or dispatch.
            self.retain_input(c, turn, true)?;
        }
        Ok(())
    }
    pub(super) fn refuse_orphaned_input_retry(&self, command: &str) -> Result<()> {
        if self
            .backend
            .service
            .chat_evidence_delivery(&self.backend.session, input_id(command))
            .map_err(|error| error.to_string())?
            .is_some()
        {
            return Err("This input was retained before an interrupted conversation save. Its original evidence requires recovery; no new provider request was created.".into());
        }
        Ok(())
    }
    pub(super) fn recover_pending_chat_evidence(&self) -> Result<()> {
        self.require_legacy_source()?;
        let mut through = None;
        loop {
            if self.lifecycle.closing.load(Ordering::Acquire) {
                return Err("CodeSwitchOS is closing. No provider request was sent.".into());
            }
            // has_more describes staged receipt pages, including delivered
            // history. Drain the captured prefix without holding Inner or a
            // Store gate across pages, and never chase other turns' new events.
            let progress = self
                .backend
                .service
                .recover_chat_evidence_step_through(
                    &self.backend.session,
                    &self.backend.blobs,
                    16,
                    through,
                )
                .map_err(|error| error.to_string())?;
            if through.is_some_and(|expected| expected != progress.through_stage_revision) {
                return Err("Original evidence recovery watermark changed.".into());
            }
            through = Some(progress.through_stage_revision);
            if !progress.has_more {
                if self.lifecycle.closing.load(Ordering::Acquire) {
                    return Err("CodeSwitchOS is closing. No provider request was sent.".into());
                }
                return Ok(());
            }
        }
    }
    pub(super) fn retain_effect(
        &self,
        conversation_id: &str,
        turn_id: &str,
        run_id: Uuid,
        effect: &Effect,
    ) -> Result<()> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "Chat evidence owner is unavailable")?;
        let c = inner
            .journal
            .conversations
            .iter()
            .find(|c| c.id == conversation_id)
            .ok_or("Conversation is unavailable")?;
        let t = c
            .turns
            .iter()
            .find(|t| t.id == turn_id)
            .ok_or("Response is unavailable")?;
        let Some(request) =
            effect_request(c, t, inner.evidence_identities.get(turn_id), run_id, effect)?
        else {
            return Ok(());
        };
        let provenance = request.identity.clone();
        self.retain_chat_evidence(&request)?;
        inner.evidence_identities.insert(turn_id.into(), provenance);
        Ok(())
    }
    pub(super) fn retain_turn_status(
        &self,
        c: &Conversation,
        t: &Turn,
        inherited: Option<&ChatEvidenceIdentity>,
    ) -> Result<()> {
        self.retain_chat_evidence(&turn_status_request(c, t, inherited)?)?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "direct_chat_evidence_tests.rs"]
mod tests;
