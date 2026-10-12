//! Explicit memory evidence uses the same original preview/output worker.
use super::*;
#[tauri::command]
pub(crate) async fn preview_memory_export(
    state: State<'_, DesktopState>,
    request: ArchiveExportMemoryRequest,
) -> Result<ArchiveExportOperation> {
    crate::native_activity::chat_export::begin(
        &state.native_activity,
        state.chat_exports.clone(),
        activity::Request::Memory(request),
        || state.startup.runtime(),
        None,
    )
    .await
}
