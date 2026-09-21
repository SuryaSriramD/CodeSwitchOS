use super::Permit;
use codeswitch_orchestrator::skills::{SkillExport, SkillScope, SkillVersionRef};
use serde::Serialize;
use sha2::{Digest, Sha256};
use uuid::Uuid;
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillSaveView {
    status: &'static str,
    project_id: Uuid,
    project_revision: u64,
    registry_revision: u64,
    reference: SkillVersionRef,
    file_name: String,
    content_hash: String,
    file_count: usize,
    raw_bytes: usize,
    written_bytes: usize,
    effective_enabled: bool,
    execution_available: bool,
}
fn validate(export: &SkillExport) -> Result<(), String> {
    if export.effective_enabled
        || export.execution_available
        || export.content.is_empty()
        || export.content.len() > 24 * 1024 * 1024
        || export.file_count == 0
        || export.file_count > 1024
        || export.raw_bytes > 16 * 1024 * 1024
        || export.content_hash != format!("{:x}", Sha256::digest(export.content.as_bytes()))
    {
        return Err("The authenticated Skills export is invalid. Nothing was saved.".into());
    }
    Ok(())
}
pub(super) async fn save(
    app: tauri::AppHandle,
    scope: SkillScope,
    revision: u64,
    export: SkillExport,
    permit: Permit,
) -> Result<SkillSaveView, String> {
    validate(&export)?;
    let default_name = "skill.codeswitchos.json".to_string();
    let count = export.content.len();
    let name = crate::native_export_save::save_bytes(
        app,
        "Save complete skill bundle",
        default_name.clone(),
        export.content,
        export.content_hash.clone(),
        permit,
    )
    .await?;
    Ok(SkillSaveView {
        status: if name.is_some() { "saved" } else { "cancelled" },
        project_id: scope.expected_project_id,
        project_revision: scope.expected_project_revision,
        registry_revision: revision,
        reference: export.reference,
        file_name: name.clone().unwrap_or(default_name),
        content_hash: export.content_hash,
        file_count: export.file_count,
        raw_bytes: export.raw_bytes,
        written_bytes: if name.is_some() { count } else { 0 },
        effective_enabled: false,
        execution_available: false,
    })
}
