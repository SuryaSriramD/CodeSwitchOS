//! Selected checkpoint preview enters the existing durable export owner and
//! preview worker. Save/chooser/status remain the same original export flow.
use super::*;

#[tauri::command]
pub(crate) async fn preview_checkpoint_export(
    state: State<'_, DesktopState>,
    request: ArchiveExportCheckpointRequest,
) -> Result<ArchiveExportOperation> {
    let c = context(&state)?;
    let broker = state.chat_exports.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let prepared = broker.prepare(&c, || prepare(&c, &request))?;
        if let Some((work, owner)) = prepared.worker {
            tauri::async_runtime::spawn_blocking(move || {
                let _owner = owner;
                if let Err(reason) = run_preview(&c, &work) {
                    let _ = c.service.finish_chat_export_work(
                        &c.session,
                        &work,
                        ArchiveExportEnd::Failed(reason),
                        false,
                        ArchiveExportWriteProgress::default(),
                    );
                }
            });
        }
        Ok(prepared.operation)
    })
    .await
    .map_err(joined)?
}
fn prepare(c: &Context, request: &ArchiveExportCheckpointRequest) -> Result<ArchiveExportPrepared> {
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
