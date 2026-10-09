//! Explicit desktop adapter for the inert complete-bundle registry.
//! One retained preview; neither navigation nor a dropped IPC future can evict an
//! unresolved original import. No native skill invocation or context injection.
use crate::DesktopState;
use codeswitch_orchestrator::{execution::CoreSession, service::CoordinatorService, skills::*};
use codeswitch_storage::BlobStore;
use serde::Deserialize;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use tauri::State;
use uuid::Uuid;
#[path = "skills_hub_directory.rs"]
pub(crate) mod directory;
#[path = "skills_hub_save.rs"]
mod save;
const PORTABLE_MAX: usize = 24 * 1024 * 1024;
const FAILED: &str = "Skills request could not finish. Refresh the original project or check its original command receipt before retrying.";
const BUSY: &str = "Another Skills request is finishing. Wait before checking its saved outcome.";

struct Entry {
    prepared: PreparedSkillImport,
    original: Option<SkillImportRequest>,
    evictable: bool,
}
#[derive(Default)]
struct Cache {
    entry: Option<Entry>,
}
impl Cache {
    fn insert(&mut self, prepared: PreparedSkillImport) -> Result<SkillPreview, String> {
        if self
            .entry
            .as_ref()
            .is_some_and(|e| e.original.is_some() && !e.evictable)
        {
            return Err("An original Skills import is unresolved. Check its saved outcome before previewing another bundle.".into());
        }
        let view = prepared.view();
        self.entry = Some(Entry {
            prepared,
            original: None,
            evictable: false,
        });
        Ok(view)
    }
    fn original(
        &mut self,
        request: &SkillImportRequest,
    ) -> Result<Option<&PreparedSkillImport>, String> {
        let Some(entry) = self
            .entry
            .as_mut()
            .filter(|e| e.prepared.view().preview_id == request.preview_id)
        else {
            return Ok(None);
        };
        let v = entry.prepared.view();
        if v.project_id != request.scope.expected_project_id
            || v.project_revision != request.scope.expected_project_revision
            || v.input_hash != request.input_hash
            || v.reference != request.reference
            || entry.original.as_ref().is_some_and(|r| r != request)
        {
            return Err(FAILED.into());
        }
        entry.original = Some(request.clone());
        entry.evictable = false;
        Ok(Some(&entry.prepared))
    }
    fn outcome(&mut self, request: &SkillImportRequest, saved: bool) {
        if self
            .entry
            .as_ref()
            .is_some_and(|e| e.original.as_ref() == Some(request))
        {
            if saved {
                self.entry = None;
            } else if let Some(e) = &mut self.entry {
                e.evictable = true;
            }
        }
    }
}
#[cfg_attr(test, derive(Default))]
pub(crate) struct SkillsBroker {
    pub(crate) learning: Arc<crate::learning_hub::LearningBroker>,
    busy: Arc<AtomicBool>,
    save_busy: Arc<AtomicBool>,
    saves: Arc<save::original::Registry>,
    cache: Mutex<Cache>,
    directory: Mutex<Option<directory::Selection>>,
}
impl SkillsBroker {
    pub(crate) fn with_activity(activity: &Arc<crate::native_activity::NativeActivity>) -> Self {
        Self {
            learning: Arc::default(),
            busy: Arc::default(),
            save_busy: Arc::default(),
            saves: Arc::new(save::original::Registry::with_activity(activity)),
            cache: Mutex::default(),
            directory: Mutex::default(),
        }
    }
}
pub(crate) use save::original::{
    Entry as SkillSaveEntry, EntryView as SkillSaveEntryView, RunningOriginal as RunningSkillSave,
    View as SkillSaveView,
};
struct Permit(Arc<AtomicBool>);
impl Permit {
    fn acquire(busy: &Arc<AtomicBool>) -> Result<Self, String> {
        busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| BUSY.to_string())?;
        Ok(Self(Arc::clone(busy)))
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
struct Held {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    blobs: Arc<BlobStore>,
    _app_lock: crate::application_lock::ApplicationLockLease,
}
async fn run<T: Send + 'static>(
    state: State<'_, DesktopState>,
    operation: impl FnOnce(&Held, &SkillsBroker) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let broker = Arc::clone(&state.skills);
    let permit = Permit::acquire(&broker.busy)?;
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        let held = {
            let runtime = runtime.lock().map_err(|_| FAILED)?;
            Held {
                service: Arc::clone(&runtime.service),
                session: Arc::clone(&runtime.execution_session),
                blobs: Arc::clone(&runtime.blobs),
                _app_lock: runtime._application_lock.try_clone().map_err(|_| FAILED)?,
            }
        };
        operation(&held, &broker)
    })
    .await
    .map_err(|_| FAILED.to_string())?
}
fn core<T>(r: codeswitch_orchestrator::Result<T>) -> Result<T, String> {
    r.map_err(|_| FAILED.into())
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkillPreviewRequest {
    scope: SkillScope,
    content: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkillListRequest {
    scope: SkillScope,
    expected_registry_revision: Option<u64>,
    after: usize,
    limit: usize,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkillInspectionRequest {
    scope: SkillScope,
    reference: SkillVersionRef,
    target: SkillTarget,
    expected_registry_revision: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkillReceiptRequest {
    project_id: Uuid,
    command_id: Uuid,
    mutation: SkillMutation,
}
// serde's typed IPC input already exists. Measure its serialized metadata with
// no second payload buffer; stop immediately at the fixed escaped-byte bound.
#[derive(Default)]
struct MetadataLimit {
    written: usize,
}
impl std::io::Write for MetadataLimit {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > 4096 - self.written {
            return Err(std::io::Error::other("Skills metadata bound"));
        }
        self.written += bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn bounded<T: serde::Serialize>(v: &T) -> Result<(), String> {
    serde_json::to_writer(MetadataLimit::default(), v).map_err(|_| FAILED.into())
}
fn mutation_identity(m: &SkillMutation) -> (Uuid, Uuid) {
    match m {
        SkillMutation::Import(r) => (r.scope.expected_project_id, r.command_id),
        SkillMutation::ScopeApproval(r) => (r.scope.expected_project_id, r.command_id),
    }
}
fn checked_receipt(
    request: &SkillReceiptRequest,
    receipt: Option<SkillReceipt>,
) -> Result<Option<SkillReceipt>, String> {
    if mutation_identity(&request.mutation) != (request.project_id, request.command_id)
        || receipt.as_ref().is_some_and(|r| {
            r.project_id != request.project_id
                || r.command_id != request.command_id
                || r.mutation != request.mutation
        })
    {
        return Err(FAILED.into());
    }
    Ok(receipt)
}
#[tauri::command]
pub async fn preview_skill_bundle(
    state: State<'_, DesktopState>,
    request: SkillPreviewRequest,
) -> Result<SkillPreview, String> {
    if request.content.is_empty() || request.content.len() > PORTABLE_MAX {
        return Err("A portable Skills bundle must be at most 24 MiB.".into());
    }
    run(state, move |h, b| {
        let mut cache = b.cache.lock().map_err(|_| FAILED)?;
        if cache
            .entry
            .as_ref()
            .is_some_and(|e| e.original.is_some() && !e.evictable)
        {
            return Err(
                "An original Skills import is unresolved. Check its saved outcome first.".into(),
            );
        }
        let p = core(h.service.skills().preview_import(
            &h.session,
            &request.scope,
            request.content.as_bytes(),
        ))?;
        cache.insert(p)
    })
    .await
}
#[tauri::command]
pub async fn import_skill_bundle(
    state: State<'_, DesktopState>,
    request: SkillImportRequest,
) -> Result<SkillReceipt, String> {
    bounded(&request)?;
    run(state, move |h, b| {
        let mut cache = b.cache.lock().map_err(|_| FAILED)?;
        let p = cache.original(&request)?;
        let receipt = core(
            h.service
                .skills()
                .commit_import(&h.session, &request, p, &h.blobs),
        )?;
        cache.outcome(&request, true);
        Ok(receipt)
    })
    .await
}
#[tauri::command]
pub async fn get_skills(
    state: State<'_, DesktopState>,
    request: SkillListRequest,
) -> Result<SkillRegistryPage, String> {
    run(state, move |h, _| {
        core(h.service.skills().list(
            &h.session,
            &request.scope,
            request.expected_registry_revision,
            request.after,
            request.limit,
        ))
    })
    .await
}
#[tauri::command]
pub async fn inspect_skill(
    state: State<'_, DesktopState>,
    request: SkillInspectionRequest,
) -> Result<SkillInspection, String> {
    bounded(&request.reference)?;
    run(state, move |h, _| {
        let v = core(h.service.skills().inspect(
            &h.session,
            &request.scope,
            &request.reference,
            &request.target,
        ))?;
        if v.registry_revision != request.expected_registry_revision {
            return Err(FAILED.into());
        }
        Ok(v)
    })
    .await
}
#[tauri::command]
pub async fn change_skill_scope(
    state: State<'_, DesktopState>,
    request: SkillScopeRequest,
) -> Result<SkillReceipt, String> {
    bounded(&request)?;
    run(state, move |h, _| {
        core(h.service.skills().change_scope(&h.session, &request))
    })
    .await
}
#[tauri::command]
pub async fn get_skill_receipt(
    state: State<'_, DesktopState>,
    request: SkillReceiptRequest,
) -> Result<Option<SkillReceipt>, String> {
    bounded(&request.mutation)?;
    if mutation_identity(&request.mutation) != (request.project_id, request.command_id) {
        return Err(FAILED.into());
    }
    run(state, move |h, b| {
        // This shared lane only admits the receipt read after the original
        // synchronous attempt ended. A dropped renderer never cancels its commit.
        let receipt = checked_receipt(
            &request,
            core(
                h.service
                    .skills()
                    .receipt(&h.session, request.project_id, request.command_id),
            )?,
        )?;
        if let SkillMutation::Import(original) = &request.mutation {
            b.cache
                .lock()
                .map_err(|_| FAILED)?
                .outcome(original, receipt.is_some());
        }
        Ok(receipt)
    })
    .await
}
#[tauri::command]
pub async fn save_skill_bundle(
    app: tauri::AppHandle,
    state: State<'_, DesktopState>,
    request: SkillSaveRequest,
) -> Result<save::original::View, String> {
    bounded(&request)?;
    let begin = run(state, move |h, b| b.saves.begin(h, &request, &b.save_busy)).await?;
    match begin {
        save::original::Begin::Observe(view) => Ok(*view),
        save::original::Begin::Original(original) => original.choose(app).await,
    }
}
#[tauri::command]
pub async fn inspect_skill_bundle_save(
    state: State<'_, DesktopState>,
    request: SkillSaveRequest,
) -> Result<save::original::View, String> {
    bounded(&request)?;
    run(state, move |h, b| b.saves.inspect(h, &request)).await
}
#[cfg(test)]
#[path = "skills_hub_tests.rs"]
mod tests;

#[tauri::command]
pub async fn get_skill_save_history(
    state: State<'_, DesktopState>,
    request: SkillSaveHistoryRequest,
) -> Result<SkillSaveHistoryPage, String> {
    bounded(&request)?;
    run(state, move |h, _| {
        core(h.service.skill_save_history(&h.session, &request))
    })
    .await
}
#[tauri::command]
pub async fn inspect_skill_save_history(
    state: State<'_, DesktopState>,
    request: SkillSaveRequest,
) -> Result<Option<SkillSaveStatus>, String> {
    bounded(&request)?;
    run(state, move |h, _| {
        core(h.service.inspect_skill_save_history(&h.session, &request))
    })
    .await
}
