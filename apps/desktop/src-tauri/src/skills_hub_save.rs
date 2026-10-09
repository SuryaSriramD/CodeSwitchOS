#[path = "skills_hub_save_original.rs"]
pub(super) mod original;
#[cfg(test)]
use super::{core, Held};
#[cfg(test)]
use codeswitch_orchestrator::skills::{
    PreparedSkillExport, SkillExport, SkillScope, SkillVersionRef,
};
#[cfg(test)]
use sha2::{Digest, Sha256};
#[cfg(test)]
use uuid::Uuid;
#[cfg(test)]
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
#[cfg(test)]
pub(super) struct RetainedSkillSave {
    held: Held,
    prepared: PreparedSkillExport,
}
#[cfg(test)]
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
#[cfg(test)]
#[path = "skills_hub_save_access_tests.rs"]
mod access_tests;
