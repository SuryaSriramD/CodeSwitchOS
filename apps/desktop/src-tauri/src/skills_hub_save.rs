use super::{core, Held, Permit};
use codeswitch_orchestrator::skills::{
    PreparedSkillExport, SkillExport, SkillScope, SkillVersionRef,
};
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
pub(super) struct RetainedSkillSave {
    held: Held,
    prepared: PreparedSkillExport,
}
impl RetainedSkillSave {
    pub(super) fn prepare(
        held: &Held,
        scope: &SkillScope,
        revision: u64,
        reference: &SkillVersionRef,
    ) -> Result<Self, String> {
        let retained = Held {
            service: std::sync::Arc::clone(&held.service),
            session: std::sync::Arc::clone(&held.session),
            blobs: std::sync::Arc::clone(&held.blobs),
            _app_lock: held._app_lock.try_clone().map_err(|_| super::FAILED)?,
        };
        let prepared = core(retained.service.prepare_skill_export(
            &retained.session,
            scope,
            revision,
            reference,
            &retained.blobs,
        ))?;
        validate(prepared.view())?;
        Ok(Self {
            held: retained,
            prepared,
        })
    }
    /// This actual save consumer owns the original native resources and lease.
    /// A DTO or receipt cannot be substituted, and the owner is consumed even
    /// when the writer returns an error or unwinds after creating a partial file.
    fn write(self, path: &std::path::Path) -> Result<String, String> {
        let Self { held, prepared } = self;
        let result = core(prepared.consume(|export| {
            crate::native_export_save::write_new_file(path, &export.content, &export.content_hash)
                .map_err(codeswitch_orchestrator::Error::Persistence)
        }));
        drop(held);
        result
    }
}
pub(super) async fn save(
    app: tauri::AppHandle,
    scope: SkillScope,
    revision: u64,
    original: RetainedSkillSave,
    permit: Permit,
) -> Result<SkillSaveView, String> {
    let export = original.prepared.view();
    validate(export)?;
    let reference = export.reference.clone();
    let content_hash = export.content_hash.clone();
    let file_count = export.file_count;
    let raw_bytes = export.raw_bytes;
    let default_name = "skill.codeswitchos.json".to_string();
    let count = export.content.len();
    let name = crate::native_export_save::save_with_writer(
        app,
        "Save complete skill bundle",
        default_name.clone(),
        permit,
        move |path| original.write(path),
    )
    .await?;
    Ok(SkillSaveView {
        status: if name.is_some() { "saved" } else { "cancelled" },
        project_id: scope.expected_project_id,
        project_revision: scope.expected_project_revision,
        registry_revision: revision,
        reference,
        file_name: name.clone().unwrap_or(default_name),
        content_hash,
        file_count,
        raw_bytes,
        written_bytes: if name.is_some() { count } else { 0 },
        effective_enabled: false,
        execution_available: false,
    })
}

#[cfg(test)]
#[path = "skills_hub_save_access_tests.rs"]
mod access_tests;
