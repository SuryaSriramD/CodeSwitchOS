//! Shared exact historical-question verification. Borrowing this backend never
//! opens a ChatService, inspects a provider, or constructs an execution owner.
use super::*;

pub(super) fn verify_owner(
    backend: &Backend,
    owner: &QuestionOwner,
    item_id: &str,
    reread: impl FnOnce(&QuestionOwner) -> Result<QuestionOwner>,
) -> Result<()> {
    let current = reread(owner)?;
    if current.source != owner.source
        || owner.target_digest(item_id)? != current.target_digest(item_id)?
    {
        return Err("The original message changed. Refresh its question evidence.".into());
    }
    let root = backend
        .service
        .verify_working_copy(&backend.session, &owner.working_copy)
        .map_err(|e| e.to_string())?;
    owner
        .native_session
        .validate(ChatProvider::Codex, &root, &owner.native_session.account)
}

pub(super) fn read(
    backend: &Backend,
    owner: &QuestionOwner,
    request: &QuestionReadRequest,
    reread: impl FnOnce(&QuestionOwner) -> Result<QuestionOwner>,
) -> Result<Option<QuestionGroup>> {
    if request.project_id != owner.project_id
        || request.conversation_id != owner.conversation_id
        || request.turn_id != owner.turn_id
    {
        return Err("Question evidence belongs to another original message.".into());
    }
    let project = uuid(&owner.project_id)?;
    let conversation = uuid(&owner.conversation_id)?;
    for reference in [&request.raw_evidence, &request.assistant_evidence] {
        if reference.project_id != project || reference.conversation_id != conversation {
            return Err("Question evidence belongs to another conversation.".into());
        }
    }
    let pair = backend
        .service
        .read_ordered_chat_observations(
            &backend.session,
            &request.raw_evidence.request(),
            &request.assistant_evidence.request(),
        )
        .map_err(|e| e.to_string())?;
    if pair.first.identity.turn_id != uuid(&owner.turn_id)?
        || pair.first.identity.originating_request_id != uuid(&owner.command_id)?
        || pair.first.identity.native_session_id.as_deref()
            != Some(owner.native_session.id.as_str())
    {
        return Err("Question evidence belongs to another native turn.".into());
    }
    let raw = backend
        .service
        .read_chat_raw_evidence(
            &backend.session,
            &backend.blobs,
            project,
            conversation,
            request.raw_evidence.command_id,
            request.raw_evidence.event_id,
        )
        .map_err(|e| e.to_string())?;
    let Some(parsed) = super::super::question_parse::parse_question(&pair, &raw)? else {
        return Ok(None);
    };
    let (message_sequence, text) = owner
        .messages
        .get(&parsed.item_id)
        .ok_or("The original displayed message is no longer retained.")?;
    if text != &parsed.text {
        return Err("The original displayed message is truncated or changed.".into());
    }
    verify_owner(backend, owner, &parsed.item_id, reread)?;
    // A second exact read rechecks lifecycle after the separate raw read.
    let current = backend
        .service
        .read_chat_evidence_event(&backend.session, &request.assistant_evidence.request())
        .map_err(|e| e.to_string())?;
    if current.lifecycle_generation != pair.lifecycle_generation
        || digest(&current.event)? != digest(&pair.second)?
    {
        return Err("The original question evidence changed.".into());
    }
    let identity = digest(&(
        1_u32,
        owner.target_digest(&parsed.item_id)?,
        &request.raw_evidence,
        &request.assistant_evidence,
        pair.first_stage_revision,
        pair.lifecycle_generation,
        &parsed,
    ))?;
    if request
        .expected_identity
        .as_ref()
        .is_some_and(|expected| expected != &identity)
    {
        return Err("The selected question changed. Refresh before answering.".into());
    }
    Ok(Some(QuestionGroup {
        identity,
        project_id: owner.project_id.clone(),
        conversation_id: owner.conversation_id.clone(),
        turn_id: owner.turn_id.clone(),
        originating_request_id: owner.command_id.clone(),
        run_id: pair
            .second
            .identity
            .run_id
            .ok_or("The original native run is unavailable")?,
        native_thread_id: parsed.native_thread_id,
        native_turn_id: parsed.native_turn_id,
        item_id: parsed.item_id,
        message_sequence: *message_sequence,
        recorded_at: pair.second.recorded_at,
        working_copy: owner.working_copy.clone(),
        lifecycle_generation: pair.lifecycle_generation,
        raw_evidence: request.raw_evidence.clone(),
        assistant_evidence: request.assistant_evidence.clone(),
        questions: parsed.questions,
        execution_available: false,
    }))
}
