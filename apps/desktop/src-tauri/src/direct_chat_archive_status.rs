//! Read-only activated-history routing before the legacy ChatService can open.
//! A restored/frozen archive must never run legacy startup recovery writes.
use super::*;
use codeswitch_orchestrator::ordinary_history::{OrdinaryHistoryMode, OrdinaryHistoryRequest};
use codeswitch_storage::ordinary_archive::{
    ArchiveCatalogQuery, ArchiveProvider, ArchiveRecordRead, ExactRequestRead,
};

const FROZEN: &str = "Conversation storage needs upgrade recovery before sending. Its original records remain retained.";
const READ_ONLY: &str = "Sending from archived conversations is not available in this build. Saved history remains readable.";

pub(in crate::direct_chat) fn require_legacy_startup(mode: OrdinaryHistoryMode) -> Result<()> {
    match mode {
        OrdinaryHistoryMode::Legacy => Ok(()),
        OrdinaryHistoryMode::Frozen { .. } => Err(FROZEN.into()),
        OrdinaryHistoryMode::Activated { .. } => Err(READ_ONLY.into()),
    }
}
fn chat_provider(value: ArchiveProvider) -> ChatProvider {
    match value {
        ArchiveProvider::Codex => ChatProvider::Codex,
        ArchiveProvider::Claude => ChatProvider::Claude,
    }
}
fn original_conversation(
    value: ExactRequestRead,
    project: Uuid,
    request: Uuid,
    selected: Option<Uuid>,
) -> Result<Option<Uuid>> {
    let original = match value {
        ExactRequestRead::Present { request, .. } | ExactRequestRead::Redacted { request, .. } => {
            request
        }
        ExactRequestRead::RecoveryRequired { .. } => return Ok(None),
    };
    original.validate().map_err(|error| error.to_string())?;
    checked(
        original.identity.project_id == project
            && original.identity.request_id == request
            && selected.is_none_or(|id| id == original.identity.conversation_id),
    )?;
    Ok(Some(original.identity.conversation_id))
}
pub(in crate::direct_chat) fn route(
    runtime: &Arc<Mutex<DesktopRuntime>>,
    request: &StatusRequest,
) -> Result<Option<Status>> {
    let backend = Backend::from_runtime(runtime)?;
    match backend
        .service
        .ordinary_history_mode(&backend.session)
        .map_err(|e| e.to_string())?
    {
        OrdinaryHistoryMode::Legacy => return Ok(None),
        OrdinaryHistoryMode::Frozen { .. } => return Err(FROZEN.into()),
        OrdinaryHistoryMode::Activated { .. } => {}
    }
    read(&backend, request).map(Some)
}
pub(super) fn read(backend: &Backend, request: &StatusRequest) -> Result<Status> {
    let project = uuid(&request.project_id)?;
    let selected = request.conversation_id.as_deref().map(uuid).transpose()?;
    let original = request.command_id.as_deref().map(uuid).transpose()?;
    // Resolve an original identity exactly before any catalog/default selection.
    // A missing original must not silently become the latest conversation.
    let exact = match original {
        Some(id) => match backend.service.ordinary_history_request(
            &backend.session,
            &backend.blobs,
            project,
            id,
        ) {
            Ok(value) => original_conversation(value, project, id, selected)?,
            // An explicitly selected conversation can still expose its own
            // independently authenticated owner. Its requested message remains
            // recovery-only in the composite view and never becomes latest.
            Err(_) if selected.is_some() => None,
            Err(error) => return Err(error.to_string()),
        },
        None => None,
    };
    if original.is_some() && exact.is_none() && selected.is_none() {
        return Err("The original message needs recovery. Select its original conversation to inspect independent ownership; it cannot be submitted again.".into());
    }
    let catalog = backend.service.ordinary_history_catalog(
        &backend.session,
        &ArchiveCatalogQuery {
            project_ids: vec![project],
            query: String::new(),
            provider: None,
            conversation_id: None,
            limit: 50,
            cursor: None,
        },
    );
    let entries =
        match catalog {
            Ok(ArchiveRecordRead::Present(page)) => page.entries,
            _ if exact.is_some() || selected.is_some() => {
                vec![]
            }
            _ => return Err(
                "The conversation catalogue needs recovery; no original conversation was selected."
                    .into(),
            ),
        };
    let conversation = exact.or(selected).or_else(|| {
        entries
            .iter()
            .find(|entry| chat_provider(entry.record.catalog.provider) == request.provider)
            .map(|entry| entry.record.conversation_id)
    });
    let summaries = entries
        .into_iter()
        .map(|entry| Summary {
            id: entry.record.conversation_id.to_string(),
            title: entry.record.catalog.title,
            updated_at: entry.record.catalog.updated_at,
            provider: chat_provider(entry.record.catalog.provider),
        })
        .collect();
    let mut status = Status {
        provider: request.provider,
        conversations: summaries,
        error: Some(READ_ONLY.into()),
        ..Status::default()
    };
    let Some(conversation) = conversation else {
        return Ok(status);
    };
    let query = OrdinaryHistoryRequest {
        project_id: project,
        conversation_id: conversation,
        original_request_id: original,
        limit: 32,
        cursor: None,
    };
    let observed = backend
        .service
        .ordinary_history_view(&backend.session, &backend.blobs, &query)
        .map_err(|e| e.to_string())?;
    let projection = projection::project(&query, observed)?;
    if let projection::Observation::Available(window) = &projection.history {
        status.provider = window.header.provider;
    }
    status.capabilities = provider::Capabilities::for_provider(status.provider);
    wire::into_status(status, projection)
}

#[cfg(test)]
mod tests {
    use super::*;
    use codeswitch_storage::ordinary_archive::{
        ProtectedRequestRecord, RecoveryReason, RedactionReason, RedactionTombstone,
        RequestIdentity, RequestProvenance,
    };

    fn original() -> ProtectedRequestRecord {
        ProtectedRequestRecord {
            format: 1,
            identity: RequestIdentity {
                project_id: Uuid::new_v4(),
                conversation_id: Uuid::new_v4(),
                request_id: Uuid::new_v4(),
                turn_id: Uuid::new_v4(),
                descriptor_digest: "a".repeat(64),
            },
            provenance: RequestProvenance::Live,
            publication_digest: None,
        }
    }
    fn redacted(request: ProtectedRequestRecord) -> ExactRequestRead {
        ExactRequestRead::Redacted {
            tombstone: RedactionTombstone {
                format: 1,
                identity: request.identity.clone(),
                lifecycle_generation: 1,
                lifecycle_revision: 1,
                lifecycle_command_id: Uuid::new_v4().to_string(),
                reason: RedactionReason::ProjectDeletion,
            },
            request,
        }
    }
    #[test]
    fn frozen_and_activated_storage_never_enter_legacy_startup() {
        require_legacy_startup(OrdinaryHistoryMode::Legacy).unwrap();
        assert_eq!(
            require_legacy_startup(OrdinaryHistoryMode::Frozen {
                epoch: Uuid::new_v4(),
                manifest_digest: "a".repeat(64),
            }),
            Err(FROZEN.into())
        );
        assert_eq!(
            require_legacy_startup(OrdinaryHistoryMode::Activated {
                epoch: Uuid::new_v4(),
                activation_id: Uuid::new_v4(),
            }),
            Err(READ_ONLY.into())
        );
    }
    #[test]
    fn redaction_keeps_the_original_conversation_selector() {
        let value = original();
        let id = value.identity.clone();
        assert_eq!(
            original_conversation(redacted(value), id.project_id, id.request_id, None).unwrap(),
            Some(id.conversation_id)
        );
    }
    #[test]
    fn known_originals_cannot_change_project_request_or_selected_conversation() {
        for mismatch in 0..3 {
            let value = original();
            let id = &value.identity;
            let project = if mismatch == 0 {
                Uuid::new_v4()
            } else {
                id.project_id
            };
            let request = if mismatch == 1 {
                Uuid::new_v4()
            } else {
                id.request_id
            };
            let selected = Some(if mismatch == 2 {
                Uuid::new_v4()
            } else {
                id.conversation_id
            });
            assert!(original_conversation(redacted(value), project, request, selected).is_err());
        }
    }
    #[test]
    fn missing_original_does_not_invent_a_conversation_selector() {
        for selected in [None, Some(Uuid::new_v4())] {
            assert_eq!(
                original_conversation(
                    ExactRequestRead::RecoveryRequired {
                        reason: RecoveryReason::AuthenticationUnavailable,
                    },
                    Uuid::new_v4(),
                    Uuid::new_v4(),
                    selected,
                )
                .unwrap(),
                None
            );
        }
    }
}
