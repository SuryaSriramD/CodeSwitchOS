//! Explicit cross-provider continuation: reviewed reference text in a new native
//! session. A provider's internal session identity never crosses this boundary.
use super::*;
use sha2::{Digest, Sha256};
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContinuationCheckpoint {
    pub command_id: String,
    pub source_conversation_id: String,
    pub source_provider: ChatProvider,
    pub source_updated_at: u64,
    pub target_provider: ChatProvider,
    pub content: String,
    pub digest: String,
    pub omitted_turns: usize,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewRequest {
    pub project_id: String,
    pub conversation_id: String,
    pub target_provider: ChatProvider,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateRequest {
    pub project_id: String,
    pub conversation_id: String,
    pub target_provider: ChatProvider,
    pub digest: String,
    pub command_id: String,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub source_conversation_id: String,
    pub source_provider: ChatProvider,
    pub target_provider: ChatProvider,
    pub content: String,
    pub digest: String,
    pub omitted_turns: usize,
    pub working_copy_id: String,
}
fn make_preview(source: &Conversation, target: ChatProvider) -> Result<Preview> {
    if source.provider == target {
        return Err(
            "This provider already owns the native session. Continue in the current conversation."
                .into(),
        );
    }
    if (source.turns.is_empty() && source.legacy_history.is_none())
        || source.turns.iter().any(|t| t.phase.active())
    {
        return Err(
            "Wait for or stop the current response before preparing a continuation.".into(),
        );
    }
    let omitted = source.turns.len().saturating_sub(6);
    let turns=source.turns.iter().skip(omitted).map(|t|serde_json::json!({
        "id":t.id,"outcome":t.phase,"userRequestExcerpt":safe(t.prompt.as_bytes(),3000),
        "assistantReportExcerpts":t.events.iter().filter(|e|e.kind==DemoEventKind::Message).rev().take(2).map(|e|safe(e.text.as_bytes(),2500)).collect::<Vec<_>>(),
        "observedActivityExcerpts":t.events.iter().filter(|e|e.kind!=DemoEventKind::Message).rev().take(3).map(|e|serde_json::json!({"kind":e.kind,"text":safe(e.text.as_bytes(),1000)})).collect::<Vec<_>>(),
        "error":t.error
    })).collect::<Vec<_>>();
    let content=serde_json::to_string_pretty(&serde_json::json!({
        "sourceConversationId":source.id,"sourceProvider":source.provider,"sourceUpdatedAt":source.updated_at,
        "workingCopy":source.working_copy,"importedHistoryReference":source.legacy_history,"omittedOlderTurns":omitted,"excerptLimits":"Last six turns, user requests up to 3000 bytes, last two assistant reports up to 2500 bytes each, last three native activity events up to 1000 bytes each. Excerpts are reference data; model reports are not proof of checks. Inspect current project files and shared context before acting.","turns":turns
    })).map_err(|e|e.to_string())?;
    if content.len() > 96 * 1024 {
        return Err("The continuation exceeds the review limit. Start a new conversation with a shorter explicit summary.".into());
    }
    let digest = format!("{:x}", Sha256::digest(format!("{target:?}:{content}")));
    Ok(Preview {
        source_conversation_id: source.id.clone(),
        source_provider: source.provider,
        target_provider: target,
        content,
        digest,
        omitted_turns: omitted,
        working_copy_id: source
            .working_copy
            .as_ref()
            .map_or("original", |c| c.working_copy_id.as_str())
            .into(),
    })
}
impl ChatService {
    pub(super) fn continuation_preview(&self, request: PreviewRequest) -> Result<Preview> {
        uuid(&request.conversation_id)?;
        self.project(&request.project_id, true)?;
        let inner = self
            .inner
            .lock()
            .map_err(|_| "Conversation history is unavailable")?;
        let source = inner
            .journal
            .conversations
            .iter()
            .find(|c| c.id == request.conversation_id && c.project_id == request.project_id)
            .ok_or("Source conversation is not in this project")?;
        make_preview(source, request.target_provider)
    }
    pub(super) fn create_continuation(&self, request: CreateRequest) -> Result<Status> {
        uuid(&request.command_id)?;
        uuid(&request.project_id)?;
        uuid(&request.conversation_id)?;
        let lookup = |inner: &Inner| -> Result<Option<Status>> {
            if let Some(c) = inner.journal.conversations.iter().find(|c| {
                c.checkpoint
                    .as_ref()
                    .is_some_and(|p| p.command_id == request.command_id)
            }) {
                let p = c.checkpoint.as_ref().expect("matched checkpoint");
                if c.project_id != request.project_id
                    || p.source_conversation_id != request.conversation_id
                    || p.target_provider != request.target_provider
                    || p.digest != request.digest
                {
                    return Err(
                        "This continuation receipt names a different reviewed checkpoint.".into(),
                    );
                }
                return snapshot(
                    inner,
                    &StatusRequest {
                        project_id: request.project_id.clone(),
                        conversation_id: Some(c.id.clone()),
                        command_id: None,
                        provider: request.target_provider,
                    },
                )
                .map(Some);
            }
            Ok(None)
        };
        if let Some(saved) = lookup(
            &*self
                .inner
                .lock()
                .map_err(|_| "Conversation history is unavailable")?,
        )? {
            return Ok(saved);
        }
        self.project(&request.project_id, true)?;
        self.inspect(request.target_provider, true)?;
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "Conversation history is unavailable")?;
        if let Some(saved) = lookup(&inner)? {
            return Ok(saved);
        }
        if inner.storage_failed || self.lifecycle.closing.load(Ordering::Acquire) {
            return Err("Conversation storage is unavailable or the app is closing.".into());
        }
        if inner.journal.conversations.len() >= 128 {
            return Err("Conversation storage is full for this preview.".into());
        }
        let source = inner
            .journal
            .conversations
            .iter()
            .find(|c| c.id == request.conversation_id && c.project_id == request.project_id)
            .ok_or("Source conversation is not in this project")?;
        let preview = make_preview(source, request.target_provider)?;
        if request.digest != preview.digest {
            return Err(
                "The source conversation changed after review. Review a fresh checkpoint.".into(),
            );
        }
        let id = Uuid::new_v4().to_string();
        let conversation = Conversation {
            id: id.clone(),
            project_id: request.project_id.clone(),
            title: format!("Continue: {}", source.title),
            updated_at: now(),
            turns: vec![],
            provider: request.target_provider,
            settings: ModelSettings::default(),
            native_session: None,
            working_copy: source.working_copy.clone(),
            working_copy_root: source.working_copy_root.clone(),
            legacy_history: source.legacy_history.clone(),
            checkpoint: Some(ContinuationCheckpoint {
                command_id: request.command_id,
                source_conversation_id: source.id.clone(),
                source_provider: source.provider,
                source_updated_at: source.updated_at,
                target_provider: request.target_provider,
                content: preview.content,
                digest: preview.digest,
                omitted_turns: preview.omitted_turns,
            }),
        };
        inner.journal.conversations.push(conversation);
        self.save(&mut inner)?;
        snapshot(
            &inner,
            &StatusRequest {
                project_id: request.project_id,
                conversation_id: Some(id),
                command_id: None,
                provider: request.target_provider,
            },
        )
    }
}
