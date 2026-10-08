//! Read-only evaluation observations. A historical/cloned grant selects exact
//! metadata; it cannot authorize evidence capture, settlement or a new run.
use super::*;
use codeswitch_orchestrator::{
    learning_evaluation::EvaluationRunGrant,
    ordinary_history::{OrdinaryHistoryOriginalView, OrdinaryHistoryRequest},
};
use codeswitch_storage::ordinary_archive::{
    ArchiveRecordRead, ExactRequestRead, RequestProvenance,
};

const READ_ONLY: &str = "Archived evaluation history is read-only. Its original native execution and capture require reconciliation before evaluation results can change.";
const RECOVERY: &str = "The exact original evaluation content or immutable input binding requires recovery. Its original operation remains retained.";

pub(crate) struct ArchivedEvaluationObservation {
    pub(super) status: Status,
    original_conversation: Option<String>,
}
impl ArchivedEvaluationObservation {
    pub(in crate::direct_chat) fn conversation_id(&self) -> Option<&str> {
        self.original_conversation.as_deref()
    }
    pub(in crate::direct_chat) fn recovery_reason(&self) -> &str {
        self.status.error.as_deref().unwrap_or(READ_ONLY)
    }
}
fn provider(grant: &EvaluationRunGrant) -> ChatProvider {
    match grant.provider() {
        codeswitch_orchestrator::Provider::Codex => ChatProvider::Codex,
        codeswitch_orchestrator::Provider::Claude => ChatProvider::Claude,
    }
}
fn exact_original(
    value: &OrdinaryHistoryOriginalView,
    identity: &RequestIdentity,
    grant: &EvaluationRunGrant,
) -> Result<()> {
    checked(
        identity.project_id == grant.project_id()
            && identity.request_id == grant.command_id()
            && identity.turn_id == grant.run_id()
            && value.conversation.record.first_turn.as_ref() == Some(identity)
            && value.conversation.record.last_turn_ordinal == 1,
    )?;
    let decoded = decode_conversation(&value.conversation)?;
    let header = decoded.decoded().conversation_without_turns();
    checked(
        header.provider == provider(grant)
            && header.working_copy.as_ref() == Some(grant.working_copy())
            && header.settings == ModelSettings::default()
            && header.project_id == identity.project_id.to_string()
            && header.id == identity.conversation_id.to_string(),
    )?;
    let ExactRequestRead::Present {
        request,
        turn,
        body,
    } = &value.original
    else {
        return Err(RECOVERY.into());
    };
    request.validate().map_err(|_| RECOVERY)?;
    turn.validate().map_err(|_| RECOVERY)?;
    checked(
        request.identity == *identity
            && turn.identity == *identity
            && !matches!(request.provenance, RequestProvenance::RetainedInput { .. })
            && turn.body.size == body.len() as u64
            && turn.body.hash == format!("{:x}", Sha256::digest(body)),
    )?;
    // The exact original reader returns a TurnRecord without index ordinals.
    // The authenticated header's full first identity and last ordinal == 1
    // above establish this is its sole turn; no cached-row count is consulted.
    let decoded = exact_turn_body(body, identity)?;
    let turn = decoded.decoded();
    checked(
        turn.prompt == grant.objective()
            && turn.working_copy_id.as_deref()
                == Some(grant.working_copy().working_copy_id.as_str())
            && turn.requested_settings == ModelSettings::default()
            && !turn.parallel_enabled
            && turn.selected_skill.is_none(),
    )
}

pub(in crate::direct_chat) fn read(
    backend: &Backend,
    grant: &EvaluationRunGrant,
) -> Result<ArchivedEvaluationObservation> {
    let identity = backend
        .service
        .ordinary_history_request_identity(&backend.session, grant.project_id(), grant.command_id())
        .map_err(|e| e.to_string())?;
    let mut status = Status {
        provider: provider(grant),
        capabilities: provider::Capabilities::for_provider(provider(grant)),
        error: Some(RECOVERY.into()),
        ..Status::default()
    };
    let ArchiveRecordRead::Present(identity) = identity else {
        return Ok(ArchivedEvaluationObservation {
            status,
            original_conversation: None,
        });
    };
    checked(
        identity.project_id == grant.project_id() && identity.request_id == grant.command_id(),
    )?;
    let original_conversation = Some(identity.conversation_id.to_string());
    let original = backend.service.ordinary_history_original_view(
        &backend.session,
        &backend.blobs,
        identity.project_id,
        identity.conversation_id,
        identity.request_id,
    );
    let exact = match &original {
        Ok(ArchiveRecordRead::Present(value))
            if exact_original(value, &identity, grant).is_ok() =>
        {
            Some(value)
        }
        _ => None,
    };
    let query = OrdinaryHistoryRequest {
        project_id: identity.project_id,
        conversation_id: identity.conversation_id,
        original_request_id: Some(identity.request_id),
        limit: 1,
        cursor: None,
    };
    let view = backend
        .service
        .ordinary_history_view(&backend.session, &backend.blobs, &query)
        .map_err(|e| e.to_string())?;
    let mut projected = projection::project(&query, view)?;
    // Separate reads may fail independently. A newer/mixed header must not be
    // treated as the exact one-turn original inspected above. Native owner
    // identity remains independently visible even when content is unavailable.
    let consistent = exact.is_some_and(|value| {
        let active_matches = match &projected.active {
            projection::Observation::Available(active) => {
                active.epoch == value.conversation.epoch
                    && active.lifecycle_revision == value.conversation.lifecycle_revision
            }
            projection::Observation::RecoveryRequired(_) => true,
        };
        let header_matches = match &projected.history {
            projection::Observation::Available(window) => {
                window.epoch == value.conversation.epoch
                    && window.lifecycle_revision == value.conversation.lifecycle_revision
                    && window.conversation_revision == value.conversation.revision
                    && matches!(
                        (serde_json::to_value(&window.header), decode_conversation(&value.conversation)
                            .and_then(|d| serde_json::to_value(d.decoded().conversation_without_turns()).map_err(|e| e.to_string()))),
                        (Ok(current), Ok(original)) if current == original
                    )
            }
            projection::Observation::RecoveryRequired(_) => true,
        };
        active_matches && header_matches
    });
    if !consistent {
        projected.history = projection::Observation::RecoveryRequired(
            projection::ProjectionRecovery::InconsistentObservation,
        );
    }
    // Provider is the authenticated history provider when available; a mismatched
    // grant above discards that content while preserving independent ownership.
    status = wire::into_status(status, projected)?;
    status.error = Some(if consistent { READ_ONLY } else { RECOVERY }.into());
    // Recheck current access/occupied identity after all separate body reads.
    match backend
        .service
        .ordinary_history_request_identity(&backend.session, grant.project_id(), grant.command_id())
        .map_err(|e| e.to_string())?
    {
        ArchiveRecordRead::Present(current) if current == identity => {}
        _ => return Err(RECOVERY.into()),
    }
    Ok(ArchivedEvaluationObservation {
        status,
        original_conversation,
    })
}

#[cfg(test)]
#[path = "direct_chat_archive_evaluation_tests.rs"]
mod tests;
