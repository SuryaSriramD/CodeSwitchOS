//! Renderer observations from an already authorized native archive projection.
//! None of these serializable values is a dispatch or writer-release capability.
use super::{projection::*, *};
#[cfg(test)]
#[path = "direct_chat_archive_wire_tests.rs"]
mod tests;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchivedOperationView {
    version: u8,
    project_id: String,
    conversation_id: String,
    provider: Option<ChatProvider>,
    active: ActiveView,
    #[serde(skip_serializing_if = "Option::is_none")]
    original_control: Option<OriginalControlView>,
    latest: LatestView,
    requested: Option<ExactView>,
    history: HistoryView,
}
/// Literal negative-only capability observation. These IDs never reconstruct
/// the native control, and provider reply permission remains unavailable.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct OriginalControlView {
    command_id: String,
    turn_id: String,
    stop_requested: bool,
    can_request_stop: bool,
    can_reply: bool,
}
impl OriginalControlView {
    fn observed(original: &controls::ControlObservation) -> Self {
        Self {
            command_id: original.identity.request_id.to_string(),
            turn_id: original.identity.turn_id.to_string(),
            stop_requested: original.requested,
            can_request_stop: true,
            can_reply: false,
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
enum Recovery {
    Unavailable,
    InvalidContent,
    InconsistentObservation,
    ResponseBudgetExceeded,
}
impl From<ProjectionRecovery> for Recovery {
    fn from(value: ProjectionRecovery) -> Self {
        match value {
            ProjectionRecovery::Archive(_) | ProjectionRecovery::ReadUnavailable => {
                Self::Unavailable
            }
            ProjectionRecovery::InvalidContent => Self::InvalidContent,
            ProjectionRecovery::InconsistentObservation => Self::InconsistentObservation,
            ProjectionRecovery::ResponseBudgetExceeded => Self::ResponseBudgetExceeded,
        }
    }
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ExactView {
    command_id: String,
    turn_id: Option<String>,
    #[serde(flatten)]
    content: ExactContent,
}
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
enum ExactContent {
    Available { turn: Box<Turn> },
    Redacted,
    RecoveryRequired { reason: Recovery },
}
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
enum ActiveView {
    Empty,
    Held { request: ExactView },
    RecoveryRequired { reason: Recovery },
}
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
enum LatestView {
    Available { turn: Option<Box<Turn>> },
    RecoveryRequired { reason: Recovery },
}
#[derive(Clone, Debug, Serialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum HistoryView {
    Available {
        through_ordinal: u64,
        next_cursor: Option<String>,
        identity: super::super::history_page::HistoryIdentity,
        page_size: usize,
    },
    RecoveryRequired {
        reason: Recovery,
    },
}
fn exact(value: RequestObservation) -> ExactView {
    ExactView {
        command_id: value.request_id.to_string(),
        turn_id: value.identity.map(|identity| identity.turn_id.to_string()),
        content: match value.content {
            Observation::Available(RequestContent::Turn(turn)) => ExactContent::Available { turn },
            Observation::Available(RequestContent::Redacted) => ExactContent::Redacted,
            Observation::RecoveryRequired(reason) => ExactContent::RecoveryRequired {
                reason: reason.into(),
            },
        },
    }
}
fn active(value: Observation<ActiveObservation>) -> ActiveView {
    match value {
        Observation::RecoveryRequired(reason) => ActiveView::RecoveryRequired {
            reason: reason.into(),
        },
        Observation::Available(value) => match value.identity {
            None => ActiveView::Empty,
            Some(identity) => ActiveView::Held {
                request: value.request.map(exact).unwrap_or_else(|| ExactView {
                    command_id: identity.request_id.to_string(),
                    turn_id: Some(identity.turn_id.to_string()),
                    content: ExactContent::RecoveryRequired {
                        reason: Recovery::InconsistentObservation,
                    },
                }),
            },
        },
    }
}

/// Caller supplies runtime inspection for the actual observed provider, never
/// a different renderer-selected provider. Returned transcript is one page only.
pub(super) fn into_status(
    mut status: Status,
    projection: NativeArchiveProjection,
) -> Result<Status> {
    checked(!projection.project_id.is_nil() && !projection.conversation_id.is_nil())?;
    let (conversation, provider, latest, history) = match projection.history {
        Observation::Available(window) => {
            let history_identity =
                super::super::history_page::HistoryIdentity::from_history(&window)?;
            checked(window.header.provider == status.provider)?;
            checked(
                window.header.project_id == projection.project_id.to_string()
                    && window.header.id == projection.conversation_id.to_string(),
            )?;
            let provider = window.header.provider;
            let mut conversation = window.header;
            checked(conversation.turns.is_empty())?;
            conversation.turns = window.closed_turns.into_iter().rev().collect();
            (
                Some(conversation),
                Some(provider),
                LatestView::Available {
                    turn: window.latest_turn.map(Box::new),
                },
                HistoryView::Available {
                    through_ordinal: window.through_ordinal,
                    next_cursor: window.next_cursor,
                    identity: history_identity,
                    page_size: window.page_size,
                },
            )
        }
        Observation::RecoveryRequired(reason) => {
            let reason = Recovery::from(reason);
            status.runtime_available = false;
            status.signed_in = false;
            status.error = Some("Conversation history requires recovery. Refresh to inspect the original operation.".into());
            (
                None,
                None,
                LatestView::RecoveryRequired { reason },
                HistoryView::RecoveryRequired { reason },
            )
        }
    };
    status.conversation = conversation;
    status.view_state = Some(super::super::ConversationViewState::Archived(Box::new(
        ArchivedOperationView {
            version: 2,
            project_id: projection.project_id.to_string(),
            conversation_id: projection.conversation_id.to_string(),
            provider,
            active: active(projection.active),
            original_control: None,
            latest,
            requested: projection.requested.map(exact),
            history,
        },
    )));
    Ok(status)
}

/// Add controls only after an independently authorized status read, with exact
/// enclosing scope and held request identity. Historical views default absent.
pub(in crate::direct_chat) fn annotate_controls(
    status: &mut Status,
    registry: &controls::ArchiveControls,
) -> Result<()> {
    let Some(ConversationViewState::Archived(view)) = &mut status.view_state else {
        return Ok(());
    };
    view.original_control = None;
    let ActiveView::Held { request } = &view.active else {
        return Ok(());
    };
    let Some(turn) = &request.turn_id else {
        return Ok(());
    };
    if let Some(original) = registry.observe(
        uuid(&view.project_id)?,
        uuid(&view.conversation_id)?,
        uuid(turn)?,
        uuid(&request.command_id)?,
    )? {
        checked(
            view.provider
                .is_none_or(|provider| provider == original.provider),
        )?;
        view.provider = Some(original.provider);
        status.provider = original.provider;
        view.original_control = Some(OriginalControlView::observed(&original));
    }
    Ok(())
}
/// A retained live original acknowledgment before its body publication. It
/// asserts neither persisted content, input delivery nor writer settlement.
pub(in crate::direct_chat) fn send_retained(
    identity: &RequestIdentity,
    provider: ChatProvider,
    message: &str,
) -> Result<Status> {
    identity.validate().map_err(|_| INVALID)?;
    Ok(Status {
        provider,
        error: Some(message.into()),
        view_state: Some(ConversationViewState::Archived(Box::new(
            ArchivedOperationView {
                version: 2,
                project_id: identity.project_id.to_string(),
                conversation_id: identity.conversation_id.to_string(),
                provider: Some(provider),
                active: ActiveView::Held {
                    request: ExactView {
                        command_id: identity.request_id.to_string(),
                        turn_id: Some(identity.turn_id.to_string()),
                        content: ExactContent::RecoveryRequired {
                            reason: Recovery::Unavailable,
                        },
                    },
                },
                original_control: None,
                latest: LatestView::RecoveryRequired {
                    reason: Recovery::Unavailable,
                },
                requested: None,
                history: HistoryView::RecoveryRequired {
                    reason: Recovery::Unavailable,
                },
            },
        ))),
        ..Status::default()
    })
}
/// Requested-only ACK built from the retained native negative control. It makes
/// no Store/body/status call and never reports settlement or a stopped phase.
pub(in crate::direct_chat) fn stop_requested(
    original: controls::ControlObservation,
) -> Result<Status> {
    original.identity.validate().map_err(|e| e.to_string())?;
    checked(original.requested)?;
    native_stop_requested(crate::direct_chat::original_controls::RequestedStop {
        scope: crate::direct_chat::original_controls::OriginalScope {
            project: original.identity.project_id,
            conversation: original.identity.conversation_id,
            turn: original.identity.turn_id,
            request: original.identity.request_id,
            provider: original.provider,
        },
    })
}
/// The same requested-only view can represent a live original legacy control.
/// No RequestIdentity, archive body or history provenance is manufactured.
/// The caller has already signalled its privately retained native allocation.
pub(in crate::direct_chat) fn native_stop_requested(
    original: crate::direct_chat::original_controls::RequestedStop,
) -> Result<Status> {
    let original = original.scope;
    checked(
        ![
            original.project,
            original.conversation,
            original.turn,
            original.request,
        ]
        .into_iter()
        .any(|id| id.is_nil()),
    )?;
    let request = ExactView {
        command_id: original.request.to_string(),
        turn_id: Some(original.turn.to_string()),
        content: ExactContent::RecoveryRequired {
            reason: Recovery::Unavailable,
        },
    };
    Ok(Status {
        provider: original.provider,
        error: Some(
            "Stop requested. Original ownership remains held until native settlement is confirmed."
                .into(),
        ),
        view_state: Some(ConversationViewState::Archived(Box::new(
            ArchivedOperationView {
                version: 2,
                project_id: original.project.to_string(),
                conversation_id: original.conversation.to_string(),
                provider: Some(original.provider),
                active: ActiveView::Held { request },
                original_control: Some(OriginalControlView {
                    command_id: original.request.to_string(),
                    turn_id: original.turn.to_string(),
                    stop_requested: true,
                    can_request_stop: true,
                    can_reply: false,
                }),
                latest: LatestView::RecoveryRequired {
                    reason: Recovery::Unavailable,
                },
                requested: None,
                history: HistoryView::RecoveryRequired {
                    reason: Recovery::Unavailable,
                },
            },
        ))),
        ..Status::default()
    })
}

/// Exact historical reply acknowledgment. Unobserved active/latest/page state
/// remains unknown; a saved answer never grants another provider transmission.
pub(super) fn recovered_reply(
    identity: &RequestIdentity,
    provider: ChatProvider,
    turn: Turn,
) -> Result<Status> {
    identity.validate().map_err(|_| INVALID)?;
    checked(
        turn.id == identity.turn_id.to_string()
            && turn.command_id == identity.request_id.to_string(),
    )?;
    let status = Status {
        provider,
        capabilities: provider::Capabilities::for_provider(provider),
        error: Some("The original reply is recorded in saved history. No provider reply was sent; live ownership requires recovery.".into()),
        view_state: Some(ConversationViewState::Archived(Box::new(ArchivedOperationView {
            version: 2,
            project_id: identity.project_id.to_string(),
            conversation_id: identity.conversation_id.to_string(),
            provider: Some(provider),
            active: ActiveView::RecoveryRequired { reason: Recovery::Unavailable },
            original_control: None,
            latest: LatestView::RecoveryRequired { reason: Recovery::Unavailable },
            requested: Some(ExactView {
                command_id: identity.request_id.to_string(),
                turn_id: Some(identity.turn_id.to_string()),
                content: ExactContent::Available { turn: Box::new(turn) },
            }),
            history: HistoryView::RecoveryRequired { reason: Recovery::Unavailable },
        }))),
        ..Status::default()
    };
    checked(serde_json::to_vec(&status).map_err(|_| INVALID)?.len() <= MAX_BODY_BYTES)?;
    Ok(status)
}

/// Exact live consent selector; no historical request or provider reply right.
pub(in crate::direct_chat) fn profile_consent_target(
    status: &Status,
) -> Option<(&str, &str, &str, &str)> {
    let ConversationViewState::Archived(view) = status.view_state.as_ref()? else {
        return None;
    };
    let ActiveView::Held { request } = &view.active else {
        return None;
    };
    Some((
        &view.project_id,
        &view.conversation_id,
        &request.command_id,
        request.turn_id.as_deref()?,
    ))
}
