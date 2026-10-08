//! Read-only closed-history paging. Returned pages never replace active controls.
use super::*;
use archive_codec::projection::{self, Observation};
use codeswitch_orchestrator::ordinary_history::OrdinaryHistoryRequest;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HistoryPageRequest {
    project_id: Uuid,
    conversation_id: Uuid,
    cursor: String,
    limit: usize,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HistoryIdentity {
    pub epoch: Uuid,
    pub lifecycle_revision: u64,
    pub redaction_generation: u64,
}
impl HistoryIdentity {
    pub(super) fn from_history(history: &projection::HistoryWindow) -> Result<Self> {
        if history.epoch.is_nil()
            || history.lifecycle_revision > 9_007_199_254_740_991
            || history.redaction_generation == 0
            || history.redaction_generation > 9_007_199_254_740_991
            || history.through_ordinal > 9_007_199_254_740_991
            || !(1..=100).contains(&history.page_size)
        {
            return Err("Conversation history identity is unavailable.".into());
        }
        Ok(Self {
            epoch: history.epoch,
            lifecycle_revision: history.lifecycle_revision,
            redaction_generation: history.redaction_generation,
        })
    }
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPage {
    project_id: Uuid,
    conversation_id: Uuid,
    provider: ChatProvider,
    identity: HistoryIdentity,
    through_ordinal: u64,
    next_cursor: Option<String>,
    turns: Vec<Turn>,
}
fn read(
    service: &codeswitch_orchestrator::service::CoordinatorService,
    session: &CoreSession,
    blobs: &codeswitch_storage::BlobStore,
    request: HistoryPageRequest,
) -> Result<HistoryPage> {
    if request.project_id.is_nil()
        || request.conversation_id.is_nil()
        || request.cursor.is_empty()
        || request.cursor.len() > 8192
        || !(1..=100).contains(&request.limit)
    {
        return Err("Choose an exact conversation history cursor.".into());
    }
    let query = OrdinaryHistoryRequest {
        project_id: request.project_id,
        conversation_id: request.conversation_id,
        original_request_id: None,
        limit: request.limit,
        cursor: Some(request.cursor),
    };
    let source = service
        .ordinary_history_view(session, blobs, &query)
        .map_err(|e| e.to_string())?;
    let projection = projection::project(&query, source)?;
    into_page(projection)
}
fn into_page(projection: projection::NativeArchiveProjection) -> Result<HistoryPage> {
    let Observation::Available(history) = projection.history else {
        return Err("Conversation history requires recovery. Refresh its original status.".into());
    };
    Ok(HistoryPage {
        project_id: projection.project_id,
        conversation_id: projection.conversation_id,
        provider: history.header.provider,
        identity: HistoryIdentity::from_history(&history)?,
        through_ordinal: history.through_ordinal,
        next_cursor: history.next_cursor,
        turns: history.closed_turns.into_iter().rev().collect(),
    })
}
#[tauri::command]
pub async fn read_direct_chat_history_page(
    state: State<'_, DesktopState>,
    request: HistoryPageRequest,
) -> Result<HistoryPage> {
    let runtime = state.startup.runtime()?;
    let (service, session, blobs) = {
        let runtime = runtime
            .lock()
            .map_err(|_| "Conversation history is unavailable.")?;
        (
            Arc::clone(&runtime.service),
            Arc::clone(&runtime.execution_session),
            Arc::clone(&runtime.blobs),
        )
    };
    tauri::async_runtime::spawn_blocking(move || read(&service, &session, &blobs, request))
        .await
        .map_err(|_| "History reading was interrupted. Refresh the conversation.".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use projection::{HistoryWindow, NativeArchiveProjection, ProjectionRecovery};
    fn fixture() -> NativeArchiveProjection {
        let project_id = Uuid::new_v4();
        let conversation_id = Uuid::new_v4();
        let turn = |prompt: &str| {
            serde_json::from_value::<Turn>(serde_json::json!({
            "id":Uuid::new_v4(), "commandId":Uuid::new_v4(), "prompt":prompt,
            "phase":"completed","events":[],"usage":null,"error":null}))
            .unwrap()
        };
        NativeArchiveProjection {
            project_id,
            conversation_id,
            active: Observation::RecoveryRequired(ProjectionRecovery::ReadUnavailable),
            requested: None,
            history: Observation::Available(HistoryWindow {
                header: serde_json::from_value(
                    serde_json::json!({"id":conversation_id,"projectId":project_id,
                    "title":"Paged history","provider":"claude","updatedAt":1,"turns":[]}),
                )
                .unwrap(),
                latest_turn: None,
                closed_turns: vec![turn("Newer"), turn("Older")],
                through_ordinal: 80,
                next_cursor: Some("original-cursor".into()),
                epoch: Uuid::new_v4(),
                lifecycle_revision: 2,
                conversation_revision: 5,
                redaction_generation: 3,
                page_size: 32,
            }),
        }
    }
    #[test]
    fn history_page_is_chronological_and_contains_no_operation_control() {
        let value = serde_json::to_value(into_page(fixture()).unwrap()).unwrap();
        assert_eq!(value["turns"][0]["prompt"], "Older");
        assert_eq!(value["turns"][1]["prompt"], "Newer");
        assert_eq!(value["identity"]["redactionGeneration"], 3);
        assert_eq!(value["identity"]["lifecycleRevision"], 2);
        assert_eq!(value["throughOrdinal"], 80);
        assert!(value.get("active").is_none());
        assert!(value.get("viewState").is_none());
    }
    #[test]
    fn page_failure_is_not_an_empty_history_or_an_operation_settlement() {
        let mut value = fixture();
        value.history = Observation::RecoveryRequired(ProjectionRecovery::InvalidContent);
        assert!(into_page(value).is_err());
    }
    #[test]
    fn history_identity_cannot_lose_precision_or_omit_redaction_generation() {
        for (life, redaction) in [(9_007_199_254_740_992, 1), (0, 0)] {
            let mut value = fixture();
            let Observation::Available(history) = &mut value.history else {
                unreachable!()
            };
            history.lifecycle_revision = life;
            history.redaction_generation = redaction;
            assert!(into_page(value).is_err());
        }
    }
}
