//! Project-scoped ranked history discovery and exact normalized evidence reads.
//! Search results are bounded previews; neither search nor reads grant dispatch.
use crate::{
    chat_evidence::*, execution::CoreSession, project_lifecycle::active_project_fence,
    service::CoordinatorService, working_copy, Error, Provider, Result,
};
use codeswitch_storage::EventSearchScope;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ChatEvidenceKind {
    UserMessage,
    NativeTransportBatch,
    AssistantMessage,
    ProviderObservation,
    ProviderCommandResult,
    FileObservation,
    TurnStatus,
    CheckpointReference,
    HistoricalSnapshot,
}
impl ChatEvidenceKind {
    fn key(self) -> &'static str {
        match self {
            Self::UserMessage => "userMessage",
            Self::NativeTransportBatch => "nativeTransportBatch",
            Self::AssistantMessage => "assistantMessage",
            Self::ProviderObservation => "providerObservation",
            Self::ProviderCommandResult => "providerCommandResult",
            Self::FileObservation => "fileObservation",
            Self::TurnStatus => "turnStatus",
            Self::CheckpointReference => "checkpointReference",
            Self::HistoricalSnapshot => "historicalSnapshot",
        }
    }
    fn of(data: &ChatEvidenceData) -> Self {
        match data {
            ChatEvidenceData::UserMessage { .. } => Self::UserMessage,
            ChatEvidenceData::NativeTransportBatch { .. } => Self::NativeTransportBatch,
            ChatEvidenceData::AssistantMessage { .. } => Self::AssistantMessage,
            ChatEvidenceData::ProviderObservation { .. } => Self::ProviderObservation,
            ChatEvidenceData::ProviderCommandResult { .. } => Self::ProviderCommandResult,
            ChatEvidenceData::FileObservation { .. } => Self::FileObservation,
            ChatEvidenceData::TurnStatus { .. } => Self::TurnStatus,
            ChatEvidenceData::CheckpointReference { .. } => Self::CheckpointReference,
            ChatEvidenceData::HistoricalSnapshot { .. } => Self::HistoricalSnapshot,
        }
    }
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChatEvidenceSearchRequest {
    pub project_id: Uuid,
    pub query: String,
    pub conversation_id: Option<Uuid>,
    pub provider: Option<Provider>,
    pub kind: Option<ChatEvidenceKind>,
    pub limit: usize,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatEvidenceSearchHit {
    pub command_id: Uuid,
    pub event_id: Uuid,
    pub identity: ChatEvidenceIdentity,
    pub kind: ChatEvidenceKind,
    pub recorded_at: String,
    pub conversation_sequence: u64,
    pub preview: String,
    pub preview_truncated: bool,
    pub normalized_redacted: bool,
    pub raw: RawChatEvidence,
    pub omissions: Vec<String>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatEvidenceSearchResult {
    pub project_id: Uuid,
    pub lifecycle_generation: u64,
    pub matches: Vec<ChatEvidenceSearchHit>,
    pub has_more: bool,
    pub execution_available: bool,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChatEvidenceEventRequest {
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub command_id: Uuid,
    pub event_id: Uuid,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatEvidenceReadResult {
    pub project_id: Uuid,
    pub lifecycle_generation: u64,
    pub event: ChatEvidenceEvent,
    pub execution_available: bool,
}

impl CoordinatorService {
    /// All candidate scope filters precede FTS ranking and top-N selection.
    /// `has_more` discloses the bounded result; archive pages remain the full
    /// traversal interface. Unknown attribution is never a usable search hit.
    pub fn search_chat_evidence(
        &self,
        session: &CoreSession,
        request: &ChatEvidenceSearchRequest,
    ) -> Result<ChatEvidenceSearchResult> {
        if request.project_id.is_nil()
            || request.conversation_id.is_some_and(|id| id.is_nil())
            || !(1..=20).contains(&request.limit)
            || request.query.len() > 4096
        {
            return Err(invalid(
                "Choose a project and between one and 20 history matches.",
            ));
        }
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        let access = read_scope(self, session, request.project_id)?;
        let scope = EventSearchScope {
            conversation_id: request.conversation_id.map(|id| id.to_string()),
            provider: request.provider.as_ref().map(|provider| {
                match provider {
                    Provider::Codex => "codex",
                    Provider::Claude => "claude",
                }
                .into()
            }),
            data_kind: request.kind.map(|kind| kind.key().into()),
        };
        let rows = self
            .store
            .search_scoped_events(
                &request.project_id.to_string(),
                EVENT_KIND,
                &request.query,
                &scope,
                request.limit + 1,
            )
            .map_err(persist)?;
        let mut matches = Vec::new();
        for row in rows {
            let candidate: ChatEvidenceEvent =
                serde_json::from_value(row.payload.clone()).map_err(persist)?;
            let (sequence, event) = exact_event(
                self,
                request.project_id,
                candidate.identity.conversation_id,
                candidate.command_id,
                candidate.event_id,
            )?;
            if sequence != row.sequence
                || serde_json::to_value(&event).map_err(persist)? != row.payload
                || request
                    .conversation_id
                    .is_some_and(|id| id != event.identity.conversation_id)
                || request
                    .provider
                    .as_ref()
                    .is_some_and(|provider| provider != &event.identity.provider)
                || request
                    .kind
                    .is_some_and(|kind| kind != ChatEvidenceKind::of(&event.data))
            {
                return Err(invalid(
                    "History search evidence changed or escaped its requested scope.",
                ));
            }
            matches.push(hit(event));
        }
        let has_more = matches.len() > request.limit;
        matches.truncate(request.limit);
        revalidate_scope(self, session, request.project_id, &access)?;
        Ok(ChatEvidenceSearchResult {
            project_id: request.project_id,
            lifecycle_generation: access.lifecycle.generation,
            matches,
            has_more,
            execution_available: false,
        })
    }

    /// Full normalized event through its exact immutable source reference.
    /// Raw bytes remain a separate original-event-gated read API.
    pub fn read_chat_evidence_event(
        &self,
        session: &CoreSession,
        request: &ChatEvidenceEventRequest,
    ) -> Result<ChatEvidenceReadResult> {
        if [
            request.project_id,
            request.conversation_id,
            request.command_id,
            request.event_id,
        ]
        .iter()
        .any(Uuid::is_nil)
        {
            return Err(invalid("History event identities must be complete."));
        }
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        let access = read_scope(self, session, request.project_id)?;
        let (_, event) = exact_event(
            self,
            request.project_id,
            request.conversation_id,
            request.command_id,
            request.event_id,
        )?;
        revalidate_scope(self, session, request.project_id, &access)?;
        Ok(ChatEvidenceReadResult {
            project_id: request.project_id,
            lifecycle_generation: access.lifecycle.generation,
            event,
            execution_available: false,
        })
    }
}
// These are observation fences, not execution or lasting content authority.
// The caller retains dispatch across scope resolution, source reads and recheck.
struct ReadScope {
    core_revision: u64,
    catalog_revision: u64,
    project_revision: u64,
    lifecycle: crate::project_lifecycle::ActiveProjectFence,
}
fn read_scope(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
) -> Result<ReadScope> {
    let core_revision = working_copy::check_session(service, session)?;
    let catalog = service.project_catalog(session)?;
    if !catalog
        .projects
        .iter()
        .any(|saved| saved.id == project.to_string())
    {
        return Err(Error::Permission(
            "This project is no longer available.".into(),
        ));
    }
    Ok(ReadScope {
        core_revision,
        catalog_revision: catalog.revision,
        project_revision: catalog.project_revision,
        lifecycle: active_project_fence(&service.store, project)?,
    })
}
fn revalidate_scope(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
    prior: &ReadScope,
) -> Result<()> {
    let current = read_scope(service, session, project)?;
    if current.core_revision != prior.core_revision
        || current.catalog_revision != prior.catalog_revision
        || current.project_revision != prior.project_revision
        || current.lifecycle.generation != prior.lifecycle.generation
        || current.lifecycle.projection_guard != prior.lifecycle.projection_guard
    {
        return Err(Error::Permission(
            "Project history access changed during this read.".into(),
        ));
    }
    Ok(())
}
pub(crate) fn exact_event(
    service: &CoordinatorService,
    project: Uuid,
    conversation: Uuid,
    command: Uuid,
    event_id: Uuid,
) -> Result<(u64, ChatEvidenceEvent)> {
    let original = service
        .store
        .load_command_evidence(&head_key(conversation), &command_key(command))
        .map_err(persist)?
        .ok_or_else(|| invalid("Original history command is unavailable."))?;
    let sequences = original
        .events
        .iter()
        .map(|event| event.sequence)
        .collect::<Vec<_>>();
    let batch = decode_batch(&service.store, original, project, conversation)?;
    if batch.receipt.command_id != command {
        return Err(invalid("Original history command identity changed."));
    }
    let mut located = batch
        .events
        .into_iter()
        .enumerate()
        .filter(|(_, event)| event.event_id == event_id);
    let (offset, event) = located
        .next()
        .ok_or_else(|| invalid("Original history event is unavailable."))?;
    if located.next().is_some() {
        return Err(invalid("Original history event identity is ambiguous."));
    }
    let sequence = sequences[offset];
    Ok((sequence, event))
}
fn hit(event: ChatEvidenceEvent) -> ChatEvidenceSearchHit {
    let text = match &event.data {
        ChatEvidenceData::UserMessage { text }
        | ChatEvidenceData::AssistantMessage { text, .. }
        | ChatEvidenceData::HistoricalSnapshot { text, .. } => text.clone(),
        ChatEvidenceData::ProviderObservation { name, summary } => format!("{name}: {summary}"),
        ChatEvidenceData::ProviderCommandResult {
            command, output, ..
        } => format!("{command}\n{output}"),
        ChatEvidenceData::FileObservation { summary, paths } => {
            format!("{summary}\n{}", paths.join("\n"))
        }
        ChatEvidenceData::TurnStatus { phase, detail } => {
            format!("{phase}: {}", detail.as_deref().unwrap_or(""))
        }
        ChatEvidenceData::CheckpointReference { reference } => reference.clone(),
        ChatEvidenceData::NativeTransportBatch { observation } => format!("Native transport batch {}: {} stdout bytes and {} stderr bytes; raw bytes omitted; provider result unconfirmed.",observation.batch_sequence,observation.stdout.bytes,observation.stderr.bytes),
    };
    let mut end = text.len().min(2048);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let omissions = match &event.data {
        ChatEvidenceData::HistoricalSnapshot { source, .. } => source.omissions.clone(),
        _ => vec![],
    };
    ChatEvidenceSearchHit {
        command_id: event.command_id,
        event_id: event.event_id,
        identity: event.identity,
        kind: ChatEvidenceKind::of(&event.data),
        recorded_at: event.recorded_at,
        conversation_sequence: event.conversation_sequence,
        preview: text[..end].into(),
        preview_truncated: end < text.len(),
        normalized_redacted: event.normalized_redacted,
        raw: event.raw,
        omissions,
    }
}
fn invalid(message: &str) -> Error {
    Error::InvalidInput(message.into())
}
fn persist(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}

#[cfg(test)]
#[path = "chat_evidence_query_tests.rs"]
mod tests;
