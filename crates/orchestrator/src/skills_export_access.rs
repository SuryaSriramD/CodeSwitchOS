//! Exact original content access retained across a native destination chooser.
//! This owner has no serialized constructor or inference/installation authority.
use super::*;
use std::sync::Arc;
#[path = "skills_export_save.rs"]
mod durable;
pub use durable::{
    OriginalSkillSave, SkillSaveFileResult, SkillSaveHistoryCursor, SkillSaveHistoryEntry,
    SkillSaveHistoryPage, SkillSaveHistoryRequest, SkillSavePreparation, SkillSaveRequest,
    SkillSaveStage, SkillSaveStatus,
};

pub struct PreparedSkillExport {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    blobs: Arc<BlobStore>,
    scope: SkillScope,
    captured: Captured,
}
pub(super) struct Captured {
    pub(super) view: SkillExport,
    record: StoredVersion,
    source: SkillSource,
    lifecycle: crate::project_lifecycle::ActiveProjectFence,
}
impl CoordinatorService {
    /// Retain the actual native owners before a chooser or another asynchronous
    /// boundary. The view is only data; writing consumes this original owner.
    pub fn prepare_skill_export(
        self: &Arc<Self>,
        session: &Arc<CoreSession>,
        scope: &SkillScope,
        expected_registry_revision: u64,
        reference: &SkillVersionRef,
        blobs: &Arc<BlobStore>,
    ) -> Result<PreparedSkillExport> {
        let captured = capture(self, session, scope, reference, blobs)?;
        if captured.source.revision != expected_registry_revision {
            return Err(invalid());
        }
        Ok(PreparedSkillExport {
            service: Arc::clone(self),
            session: Arc::clone(session),
            blobs: Arc::clone(blobs),
            scope: scope.clone(),
            captured,
        })
    }
}
impl PreparedSkillExport {
    pub fn view(&self) -> &SkillExport {
        &self.captured.view
    }
    /// Consume once, even if the final write fails or its response is lost.
    /// The trusted native callback must not call back into Store/Coordinator:
    /// original dispatch is held through its existing bounded local writer.
    pub fn consume<T>(self, writer: impl FnOnce(&SkillExport) -> Result<T>) -> Result<T> {
        let _gate = self.service.store.dispatch_guard().map_err(persist)?;
        recheck(&self.service, &self.session, &self.scope, &self.captured)?;
        let raw = body(&self.blobs, &self.captured.record)?;
        if raw != self.captured.view.content.as_bytes() {
            return Err(invalid());
        }
        writer(&self.captured.view)
    }
}
fn body(blobs: &BlobStore, record: &StoredVersion) -> Result<Vec<u8>> {
    if record.blob.size == 0 || record.blob.size > 24 * 1024 * 1024 {
        return Err(limit());
    }
    blobs.get(&record.blob).map_err(persist)
}
fn recheck(
    service: &CoordinatorService,
    session: &CoreSession,
    scope: &SkillScope,
    captured: &Captured,
) -> Result<()> {
    let (_, lifecycle) = active_selected(service, session, scope)?;
    same_lifecycle(&captured.lifecycle, &lifecycle)?;
    let current = read_head(&service.store, scope.expected_project_id)?.ok_or_else(invalid)?;
    if current.source != captured.source
        || exact(&current.head, &captured.record.reference)? != &captured.record
    {
        return Err(invalid());
    }
    version_receipt(&service.store, &current.head, &captured.record)?;
    Ok(())
}
pub(super) fn capture(
    service: &CoordinatorService,
    session: &CoreSession,
    scope: &SkillScope,
    reference: &SkillVersionRef,
    blobs: &BlobStore,
) -> Result<Captured> {
    let (record, source, lifecycle) = {
        let _gate = service.store.dispatch_guard().map_err(persist)?;
        let (_, lifecycle) = active_selected(service, session, scope)?;
        let saved = read_head(&service.store, scope.expected_project_id)?.ok_or_else(invalid)?;
        let record = exact(&saved.head, reference)?;
        version_receipt(&service.store, &saved.head, record)?;
        (record.clone(), saved.source, lifecycle)
    };
    let mut captured = Captured {
        view: SkillExport {
            reference: reference.clone(),
            content_hash: record.blob.hash.clone(),
            content: String::new(),
            file_count: record.file_count,
            raw_bytes: record.raw_bytes,
            effective_enabled: false,
            execution_available: false,
        },
        record,
        source,
        lifecycle,
    };
    #[cfg(test)]
    tests::access::before_body(service, scope)?;
    {
        let _gate = service.store.dispatch_guard().map_err(persist)?;
        recheck(service, session, scope, &captured)?;
        // No lifecycle mutation can begin between exact access revalidation and
        // this bounded body read. Missing content never becomes an empty export.
        let raw = body(blobs, &captured.record)?;
        let decoded = bundle::decode(&raw)?;
        let record = &captured.record;
        if decoded.reference != record.reference
            || decoded.canonical != raw
            || decoded.bundle.sidecar != record.sidecar
            || decoded.files.len() != record.file_count
            || decoded.raw_bytes != record.raw_bytes
            || decoded
                .files
                .iter()
                .map(|f| f.class)
                .collect::<BTreeSet<_>>()
                != record.classes
            || decoded
                .files
                .iter()
                .any(|f| bundle::path_portability_unverified(&f.path))
                != record.unverified_path_portability
        {
            return Err(invalid());
        }
        captured.view.content = String::from_utf8(raw).map_err(|_| invalid())?;
    }
    #[cfg(test)]
    tests::after_byte_work(service, session)?;
    let _gate = service.store.dispatch_guard().map_err(persist)?;
    recheck(service, session, scope, &captured)?;
    Ok(captured)
}
