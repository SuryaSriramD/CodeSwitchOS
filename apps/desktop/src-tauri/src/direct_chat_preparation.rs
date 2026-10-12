//! Native-only fresh request identities. Preparation has no provider/copy/writer
//! effect and grants no admission. A consumed or restored handle is history-only.
use super::*;

#[path = "direct_chat_archive_preparation.rs"]
pub(super) mod archive;

const MAX_PREPARED: usize = 64;
const PREPARED_TTL: Duration = Duration::from_secs(300);

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrepareRequest {
    pub project_id: String,
    pub conversation_id: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub provider: ChatProvider,
    #[serde(default)]
    pub parallel_enabled: bool,
    #[serde(default)]
    pub working_copy_id: Option<String>,
    #[serde(default)]
    pub selected_skill: Option<codeswitch_orchestrator::skills::SkillVersionRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recall: Option<codeswitch_orchestrator::recall::RecallSelection>,
    #[serde(default)]
    pub settings: Option<ModelSettings>,
}
impl PrepareRequest {
    fn freeze(self) -> Result<SendRequest> {
        uuid(&self.project_id)?;
        if let Some(id) = &self.conversation_id {
            uuid(id)?;
        }
        if self.prompt.trim().is_empty() || self.prompt.len() > MAX_PROMPT {
            return Err("Write a message of up to 32 KB.".into());
        }
        self.settings.clone().unwrap_or_default().validate_shape()?;
        if let Some(selection) = &self.recall {
            selection.validate().map_err(|e| e.to_string())?;
        }
        let input = SendRequest {
            command_id: Uuid::new_v4().to_string(),
            project_id: self.project_id,
            conversation_id: self.conversation_id,
            prompt: self.prompt,
            provider: self.provider,
            parallel_enabled: self.parallel_enabled,
            working_copy_id: self.working_copy_id,
            selected_skill: self.selected_skill,
            recall: self.recall,
            settings: self.settings,
        };
        // Bound settings independently: JSON escaping may expand an otherwise
        // valid 32 KiB prompt, and must not silently reduce the prompt limit.
        if serde_json::to_vec(&(
            &input.working_copy_id,
            &input.selected_skill,
            &input.settings,
        ))
        .map_err(|_| "Message could not be prepared")?
        .len()
            > 8192
        {
            return Err("Message settings exceed the preparation limit.".into());
        }
        Ok(input)
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedMessage {
    pub intent_id: String,
    pub input: SendRequest,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubmitRequest {
    pub intent_id: String,
    pub input: SendRequest,
}

/// Only returned to the live caller after consuming its exact process-local
/// handle and observing a refusal before any copy, writer, run or inference.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmissionRefusal {
    pub project_id: String,
    pub command_id: String,
    pub intent_id: String,
}

struct PreparedIntent {
    input: SendRequest,
    created: Instant,
    epoch: (Uuid, u64),
}

enum PreparedEntry {
    Legacy(Box<PreparedIntent>),
    // Internal only until the complete archive writer consumer is connected.
    Archive(Box<archive::ArchiveIntent>),
}
impl PreparedEntry {
    fn input(&self) -> &SendRequest {
        match self {
            Self::Legacy(entry) => &entry.input,
            Self::Archive(entry) => entry.input(),
        }
    }
    fn created(&self) -> Instant {
        match self {
            Self::Legacy(entry) => entry.created,
            Self::Archive(entry) => entry.created(),
        }
    }
}
#[derive(Default)]
pub(super) struct PreparedIntents {
    entries: BTreeMap<String, PreparedEntry>,
}
impl PreparedIntents {
    #[cfg(test)]
    pub(in crate::direct_chat) fn retained_count(&self) -> usize {
        self.entries.len()
    }
    fn prepare(
        &mut self,
        input: SendRequest,
        epoch: (Uuid, u64),
        at: Instant,
    ) -> Result<PreparedMessage> {
        self.entries
            .retain(|_, entry| at.saturating_duration_since(entry.created()) < PREPARED_TTL);
        if self.entries.len() >= MAX_PREPARED {
            return Err(
                "Too many unsubmitted messages are prepared. Wait before preparing another.".into(),
            );
        }
        let intent_id = Uuid::new_v4().to_string();
        self.entries.insert(
            intent_id.clone(),
            PreparedEntry::Legacy(Box::new(PreparedIntent {
                input: input.clone(),
                created: at,
                epoch,
            })),
        );
        Ok(PreparedMessage { intent_id, input })
    }

    fn consume(
        &mut self,
        request: &SubmitRequest,
        epoch: (Uuid, u64),
        at: Instant,
    ) -> Result<Option<SendRequest>> {
        uuid(&request.intent_id)?;
        uuid(&request.input.command_id)?;
        let Some(entry) = self.entries.get(&request.intent_id) else {
            return Ok(None);
        };
        if serde_json::to_value(entry.input()).map_err(|_| "Prepared message is unavailable")?
            != serde_json::to_value(&request.input)
                .map_err(|_| "Prepared message is unavailable")?
        {
            return Err("The submitted message differs from its native preparation.".into());
        }
        let entry = self
            .entries
            .remove(&request.intent_id)
            .ok_or("Prepared message is unavailable")?;
        let PreparedEntry::Legacy(entry) = entry else {
            // A mode change cannot unwrap archived native authority as a legacy
            // SendRequest. This consumed handle is historical-only.
            return Ok(None);
        };
        let expired =
            at.saturating_duration_since(entry.created) >= PREPARED_TTL || entry.epoch != epoch;
        Ok((!expired).then_some(entry.input))
    }
}

impl ChatService {
    pub(super) fn prepare_message(
        &self,
        intents: &Mutex<PreparedIntents>,
        request: PrepareRequest,
    ) -> Result<PreparedMessage> {
        if self.storage_source != archive_codec::service::StorageSource::Legacy {
            return self.refuse_unqualified_archive_prepare();
        }
        if self.lifecycle.closing.load(Ordering::SeqCst) {
            return Err("CodeSwitchOS is closing. Reopen it before preparing a message.".into());
        }
        let input = request.freeze()?;
        self.project(&input.project_id, true)?;
        {
            let inner = self
                .inner
                .lock()
                .map_err(|_| "Conversation history is unavailable")?;
            if inner.storage_failed {
                return Err(
                    "Conversation history could not be saved. Reopen the app before sending."
                        .into(),
                );
            }
            if let Some(id) = &input.conversation_id {
                let conversation = inner
                    .journal
                    .conversations
                    .iter()
                    .find(|c| c.id == *id && c.project_id == input.project_id)
                    .ok_or("This conversation is not in the selected project")?;
                if conversation.provider != input.provider {
                    return Err("Continue this conversation with its original provider.".into());
                }
            }
        }
        let session = &self.backend.session;
        intents
            .lock()
            .map_err(|_| "Message preparation is unavailable")?
            .prepare(
                input,
                (session.instance(), session.generation()),
                Instant::now(),
            )
    }

    pub(super) fn submit_prepared_message(
        self: &Arc<Self>,
        intents: &Mutex<PreparedIntents>,
        request: SubmitRequest,
    ) -> Result<Status> {
        self.require_legacy_source()?;
        // Remove authority before opening any provider or creating any copy. No
        // panic, lost IPC reply, expiry or process restart can recreate it.
        let session = &self.backend.session;
        let fresh = intents
            .lock()
            .map_err(|_| "Message preparation is unavailable")?
            .consume(
                &request,
                (session.instance(), session.generation()),
                Instant::now(),
            )?;
        let Some(input) = fresh else {
            self.project(&request.input.project_id, false)?;
            let inner = self
                .inner
                .lock()
                .map_err(|_| "Conversation history is unavailable")?;
            let conversation = prior(&inner.journal, &request.input)?
                .ok_or("This message has no fresh native preparation. Inspect its original status; it cannot be submitted again.")?;
            return snapshot(
                &inner,
                &StatusRequest {
                    project_id: request.input.project_id,
                    conversation_id: Some(conversation.id.clone()),
                    command_id: Some(request.input.command_id),
                    provider: request.input.provider,
                },
            );
        };
        let refusal = SubmissionRefusal {
            project_id: input.project_id.clone(),
            command_id: input.command_id.clone(),
            intent_id: request.intent_id,
        };
        let lookup = StatusRequest {
            project_id: input.project_id.clone(),
            conversation_id: input.conversation_id.clone(),
            command_id: None,
            provider: input.provider,
        };
        let mut effects_possible = false;
        let mut accepted = false;
        match self.send_admitted(
            input,
            &mut accepted,
            None,
            None,
            Some(&mut effects_possible),
        ) {
            Err(error) if !effects_possible => {
                let inner = self
                    .inner
                    .lock()
                    .map_err(|_| "Conversation history is unavailable")?;
                let mut status = snapshot(&inner, &lookup)?;
                status.error = Some(safe(error.as_bytes(), 4096));
                status.submission_refusal = Some(refusal);
                Ok(status)
            }
            Ok(mut status)
                if !effects_possible
                    && !status.conversation.as_ref().is_some_and(|c| {
                        c.turns.iter().any(|t| t.command_id == refusal.command_id)
                    }) =>
            {
                status.error.get_or_insert_with(|| {
                    "The provider is not ready. Reconnect before sending.".into()
                });
                status.submission_refusal = Some(refusal);
                Ok(status)
            }
            result => result,
        }
    }
}

#[cfg(test)]
#[path = "direct_chat_preparation_tests.rs"]
mod tests;
