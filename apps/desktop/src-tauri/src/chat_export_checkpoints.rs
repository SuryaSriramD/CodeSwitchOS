//! Selected checkpoint preview enters the existing durable export owner and
//! preview worker. Save/chooser/status remain the same original export flow.
use super::*;

#[tauri::command]
pub(crate) async fn preview_checkpoint_export(
    state: State<'_, DesktopState>,
    request: ArchiveExportCheckpointRequest,
) -> Result<ArchiveExportOperation> {
    crate::native_activity::chat_export::begin(
        &state.native_activity,
        state.chat_exports.clone(),
        activity::Request::Checkpoints(request),
        || state.startup.runtime(),
        None,
    )
    .await
}

pub(super) fn prepare(
    c: &Context,
    request: &ArchiveExportCheckpointRequest,
) -> Result<ArchiveExportPrepared> {
    c.service
        .prepare_checkpoint_export_preview(
            &c.session,
            &c.blobs,
            request,
            |selected, header| {
                crate::direct_chat::checkpoint_evidence::export::locator(
                    request.project_id,
                    selected,
                    header,
                )
                .map_err(codeswitch_orchestrator::Error::Persistence)
            },
            |selected, header, handoff| {
                crate::direct_chat::checkpoint_evidence::export::projection(
                    request.project_id,
                    selected,
                    header,
                    handoff,
                )
                .map_err(codeswitch_orchestrator::Error::Persistence)
            },
        )
        .map_err(failure)
}
