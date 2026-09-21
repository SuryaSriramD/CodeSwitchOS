//! One explicit native save dialog over a previously authenticated export.
//! Renderer input cannot provide destination paths or output bytes.
use super::Permit;
use codeswitch_orchestrator::project_history::HistoryExportView;
use serde::Serialize;
use sha2::{Digest, Sha256};
#[cfg(test)]
use std::{
    io::{self, Write},
    path::Path,
};
use uuid::Uuid;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryExportSaveView {
    status: &'static str,
    project_id: Uuid,
    project_revision: u64,
    history_revision: u64,
    file_name: String,
    content_hash: String,
    document_count: usize,
    raw_bytes: usize,
    written_bytes: usize,
    execution_available: bool,
}
fn validate(export: &HistoryExportView) -> Result<(), String> {
    if export.execution_available
        || export.project_id.is_nil()
        || export.content.len() > 4 * 1024 * 1024
        || export.content.is_empty()
        || export.raw_bytes > 1024 * 1024
        || export.document_count == 0
        || export.document_count > 64
        || export.format != "codeswitchos.history.v1"
        || export.file_name.is_empty()
        || export.file_name.len() > 256
        || export
            .file_name
            .chars()
            .any(|c| c.is_control() || c == '/' || c == '\\')
        || export.content_hash != format!("{:x}", Sha256::digest(export.content.as_bytes()))
    {
        return Err("The authenticated history export is invalid. Nothing was saved.".into());
    }
    Ok(())
}
fn result(export: HistoryExportView, saved_name: Option<String>) -> HistoryExportSaveView {
    let saved = saved_name.is_some();
    HistoryExportSaveView {
        status: if saved { "saved" } else { "cancelled" },
        project_id: export.project_id,
        project_revision: export.project_revision,
        history_revision: export.history_revision,
        file_name: saved_name.unwrap_or(export.file_name),
        content_hash: export.content_hash,
        document_count: export.document_count,
        raw_bytes: export.raw_bytes,
        written_bytes: if saved { export.content.len() } else { 0 },
        execution_available: false,
    }
}

pub(super) async fn save_export(
    app: tauri::AppHandle,
    mut export: HistoryExportView,
    permit: Permit,
) -> Result<HistoryExportSaveView, String> {
    validate(&export)?;
    let content = std::mem::take(&mut export.content);
    let count = content.len();
    let name = crate::native_export_save::save_bytes(
        app,
        "Save selected history",
        export.file_name.clone(),
        content,
        export.content_hash.clone(),
        permit,
    )
    .await?;
    let saved = name.is_some();
    let mut view = result(export, name);
    view.written_bytes = if saved { count } else { 0 };
    Ok(view)
}
#[cfg(test)]
fn write_new_file(path: &Path, export: &HistoryExportView) -> Result<String, String> {
    validate(export)?;
    crate::native_export_save::write_new_file(path, &export.content, &export.content_hash)
}
#[cfg(test)]
fn verify_written(file: &mut std::fs::File, export: &HistoryExportView) -> Result<(), String> {
    crate::native_export_save::verify_written(file, &export.content, &export.content_hash)
}
#[cfg(test)]
use crate::native_export_save::write_bytes;
#[cfg(test)]
#[path = "project_history_save_tests.rs"]
mod tests;
