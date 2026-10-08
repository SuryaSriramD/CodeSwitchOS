//! Explicit archived historical-question readers. The native activated-mode
//! caller selects these methods; missing legacy cache rows never select them.
//! Evidence supplies the exact original request. No full turn enumeration,
//! inferred active owner or question-answer dispatch is introduced here.
#![allow(dead_code)]
use super::*;
use codeswitch_orchestrator::ordinary_history::OrdinaryHistoryOriginalView;
use codeswitch_storage::ordinary_archive::{
    ArchiveCatalogQuery, ArchiveRecordRead, ExactRequestRead, RequestProvenance,
};

const UNAVAILABLE: &str = "The exact original question message requires archive recovery.";
fn require(value: bool) -> Result<()> {
    if value {
        Ok(())
    } else {
        Err(UNAVAILABLE.into())
    }
}
fn original_selector(
    event: &ChatEvidenceEvent,
    project: Uuid,
    conversation: Uuid,
    turn: Uuid,
) -> Result<Uuid> {
    require(
        !project.is_nil()
            && !conversation.is_nil()
            && !turn.is_nil()
            && event.identity.project_id == project
            && event.identity.conversation_id == conversation
            && event.identity.turn_id == turn
            && !event.identity.originating_request_id.is_nil()
            && event.identity.provider == codeswitch_orchestrator::Provider::Codex
            && matches!(
                event.data,
                ChatEvidenceData::AssistantMessage { complete: true, .. }
            ),
    )?;
    Ok(event.identity.originating_request_id)
}
fn owner_from_original(
    view: OrdinaryHistoryOriginalView,
    project: Uuid,
    conversation: Uuid,
    turn_id: Uuid,
    original_request: Uuid,
) -> Result<QuestionOwner> {
    let decoded = archive_codec::decode_conversation(&view.conversation)?;
    let header = decoded.decoded().conversation_without_turns();
    require(
        header.provider == ChatProvider::Codex
            && uuid(&header.project_id)? == project
            && uuid(&header.id)? == conversation,
    )?;
    let ExactRequestRead::Present {
        request,
        turn,
        body,
    } = view.original
    else {
        return Err(UNAVAILABLE.into());
    };
    request.validate().map_err(|_| UNAVAILABLE)?;
    turn.validate().map_err(|_| UNAVAILABLE)?;
    require(
        request.identity.project_id == project
            && request.identity.conversation_id == conversation
            && request.identity.turn_id == turn_id
            && request.identity.request_id == original_request
            && request.identity == turn.identity
            && !matches!(request.provenance, RequestProvenance::RetainedInput { .. })
            && turn.body.size == body.len() as u64
            && turn.body.hash == format!("{:x}", Sha256::digest(&body)),
    )?;
    let decoded = archive_codec::exact_turn_body(&body, &request.identity)?;
    let turn = decoded.decoded();
    let native_session = header.native_session.clone().ok_or(UNAVAILABLE)?;
    let working_copy = header.working_copy.clone().ok_or(UNAVAILABLE)?;
    require(
        working_copy.project_id == project
            && turn
                .working_copy_id
                .as_ref()
                .is_none_or(|id| id == &working_copy.working_copy_id),
    )?;
    let mut messages = BTreeMap::new();
    for (item, sequence) in &turn.message_events {
        let mut matching = turn
            .events
            .iter()
            .filter(|event| event.sequence == *sequence && event.kind == DemoEventKind::Message);
        if let Some(event) = matching.next() {
            require(matching.next().is_none())?;
            messages.insert(item.clone(), (*sequence, event.text.clone()));
        }
    }
    Ok(QuestionOwner {
        source: QuestionOwnerSource::Archive {
            originating_request: original_request,
        },
        project_id: project.to_string(),
        conversation_id: conversation.to_string(),
        turn_id: turn_id.to_string(),
        command_id: original_request.to_string(),
        native_session,
        working_copy,
        messages,
    })
}
impl ChatService {
    pub(super) fn archive_question_owner(
        &self,
        project: Uuid,
        conversation: Uuid,
        turn: Uuid,
        original_request: Uuid,
    ) -> Result<QuestionOwner> {
        let value = self
            .backend
            .service
            .ordinary_history_original_view(
                &self.backend.session,
                &self.backend.blobs,
                project,
                conversation,
                original_request,
            )
            .map_err(|error| error.to_string())?;
        match value {
            ArchiveRecordRead::Present(value) => {
                owner_from_original(value, project, conversation, turn, original_request)
            }
            ArchiveRecordRead::RecoveryRequired { .. } => Err(UNAVAILABLE.into()),
        }
    }
    /// Scope-only bounded catalog read, never a completeness or absence proof.
    /// It rechecks Core/catalog/lifecycle even when the evidence page is empty.
    fn archive_question_scope(&self, project: Uuid, conversation: Uuid) -> Result<()> {
        match self
            .backend
            .service
            .ordinary_history_catalog(
                &self.backend.session,
                &ArchiveCatalogQuery {
                    project_ids: vec![project],
                    query: String::new(),
                    provider: None,
                    conversation_id: Some(conversation),
                    limit: 1,
                    cursor: None,
                },
            )
            .map_err(|error| error.to_string())?
        {
            ArchiveRecordRead::Present(_) => Ok(()),
            ArchiveRecordRead::RecoveryRequired { .. } => Err(UNAVAILABLE.into()),
        }
    }
    pub(crate) fn read_archive_async_question(
        &self,
        request: QuestionReadRequest,
    ) -> Result<QuestionGroup> {
        if request
            .expected_identity
            .as_ref()
            .is_none_or(|id| id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err("Select the original question evidence before answering.".into());
        }
        let project = uuid(&request.project_id)?;
        let conversation = uuid(&request.conversation_id)?;
        let turn = uuid(&request.turn_id)?;
        for reference in [&request.raw_evidence, &request.assistant_evidence] {
            require(reference.project_id == project && reference.conversation_id == conversation)?;
        }
        self.archive_question_scope(project, conversation)?;
        let event = self
            .backend
            .service
            .read_chat_evidence_event(&self.backend.session, &request.assistant_evidence.request())
            .map_err(|error| error.to_string())?;
        let original = original_selector(&event.event, project, conversation, turn)?;
        let owner = self.archive_question_owner(project, conversation, turn, original)?;
        // Shared parser and verifier re-read exact ordered/raw evidence and now
        // re-open this same archived original, never the legacy Journal.
        let result = self
            .read_question_with_owner(&owner, &request)?
            .ok_or("The original message has no structured question.")?;
        require(result.lifecycle_generation == event.lifecycle_generation)?;
        self.archive_question_scope(project, conversation)?;
        Ok(result)
    }
    pub(crate) fn archive_async_question_page(
        &self,
        request: QuestionPageRequest,
    ) -> Result<QuestionPage> {
        if !(1..=16).contains(&request.limit) {
            return Err("Choose one to 16 evidence batches.".into());
        }
        let project = uuid(&request.project_id)?;
        let conversation = uuid(&request.conversation_id)?;
        self.archive_question_scope(project, conversation)?;
        let service = &self.backend.service;
        let session = &self.backend.session;
        let page = service
            .read_chat_evidence(
                session,
                project,
                conversation,
                request.after_revision,
                request.through_revision,
                request.limit,
            )
            .map_err(|error| error.to_string())?;
        let mut previous =
            if let Some(after) = request.after_revision.filter(|revision| *revision > 0) {
                service
                    .read_chat_evidence(
                        session,
                        project,
                        conversation,
                        (after > 1).then_some(after - 1),
                        Some(after),
                        1,
                    )
                    .map_err(|error| error.to_string())?
                    .batches
                    .into_iter()
                    .last()
                    .and_then(|batch| batch.events.into_iter().last())
            } else {
                None
            };
        let mut groups = Vec::new();
        let mut unavailable_count = 0;
        for event in page.batches.into_iter().flat_map(|batch| batch.events) {
            if matches!(
                event.data,
                ChatEvidenceData::AssistantMessage { complete: true, .. }
            ) {
                if let Some(raw) = previous.as_ref().filter(|raw|matches!(&raw.data,ChatEvidenceData::ProviderObservation { name,summary } if name=="providerProtocol" && summary=="item/completed")) {
                    let candidate = (|| {
                        let original = original_selector(&event,project,conversation,event.identity.turn_id)?;
                        let owner = self.archive_question_owner(project,conversation,event.identity.turn_id,original)?;
                        let request = QuestionReadRequest {
                            project_id:project.to_string(),conversation_id:conversation.to_string(),turn_id:event.identity.turn_id.to_string(),
                            raw_evidence:QuestionReference::from_event(raw),assistant_evidence:QuestionReference::from_event(&event),expected_identity:None,
                        };
                        self.read_question_with_owner(&owner,&request)
                    })();
                    match candidate {
                        Ok(Some(group)) if groups.len()<8 => groups.push(group),
                        Ok(None) => {},
                        _ => unavailable_count += 1,
                    }
                }
            }
            previous = Some(event);
        }
        self.archive_question_scope(project, conversation)?;
        Ok(QuestionPage {
            project_id: request.project_id,
            conversation_id: request.conversation_id,
            groups,
            next_revision: page.next_revision,
            through_revision: page.through_revision,
            has_more: page.has_more,
            unavailable_count,
            coverage: "exactDeliveredHistoricalQuestions",
            execution_available: false,
        })
    }
}

#[cfg(test)]
#[path = "direct_chat_archive_questions_tests.rs"]
mod tests;
