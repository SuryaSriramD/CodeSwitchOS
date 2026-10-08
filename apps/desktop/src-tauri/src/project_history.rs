//! Native selected-history adapter. Explicit file content and native discovered
//! captures are screened/sealed by the core before this bounded cache retains them.
use super::DesktopState;
use codeswitch_orchestrator::{
    execution::CoreSession, project_history::*, service::CoordinatorService,
};
use codeswitch_storage::BlobStore;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use tauri::State;
use uuid::Uuid;

#[path = "project_history_save.rs"]
mod save;
const RAW_LIMIT: usize = 4 * 1024 * 1024;
const PREVIEW_LIMIT: usize = 4;
const FAILED: &str = "History could not be read or saved. Refresh its original project or check the saved outcome before retrying.";
const BUSY: &str = "Another history request is finishing. Wait before checking its saved outcome.";

struct Entry {
    preview: PreparedHistoryPreview,
    command: Option<Uuid>,
    evictable: bool,
}
#[derive(Default)]
struct Cache {
    entries: Vec<Entry>,
}
impl Cache {
    fn insert(&mut self, preview: PreparedHistoryPreview) -> Result<HistoryPreview, String> {
        let view = preview.view();
        if view.total_bytes > RAW_LIMIT / PREVIEW_LIMIT {
            return Err(FAILED.into());
        }
        while self.entries.len() >= PREVIEW_LIMIT
            || self
                .entries
                .iter()
                .map(|e| e.preview.view().total_bytes)
                .sum::<usize>()
                + view.total_bytes
                > RAW_LIMIT
        {
            let position=self.entries.iter().position(|e|e.command.is_none() || e.evictable).ok_or("Preview storage is full with unresolved imports. Check their saved outcomes before previewing another file.")?;
            self.entries.remove(position);
        }
        self.entries.push(Entry {
            preview,
            command: None,
            evictable: false,
        });
        Ok(view)
    }
    fn original(
        &mut self,
        request: &HistoryImportRequest,
    ) -> Result<Option<&PreparedHistoryPreview>, String> {
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.preview.view().preview_id == request.preview_id)
        else {
            return Ok(None);
        };
        let view = entry.preview.view();
        if view.project_id != request.expected_project_id
            || view.project_revision != request.expected_project_revision
            || view.preview_digest != request.preview_digest
            || entry.command.is_some_and(|id| id != request.command_id)
        {
            return Err(FAILED.into());
        }
        entry.command = Some(request.command_id);
        entry.evictable = false;
        Ok(Some(&entry.preview))
    }
    fn outcome(&mut self, request: &HistoryImportRequest, saved: bool) {
        let position = self.entries.iter().position(|entry| {
            entry.preview.view().preview_id == request.preview_id
                && entry.command == Some(request.command_id)
        });
        if let Some(index) = position {
            if saved {
                self.entries.remove(index);
            } else {
                self.entries[index].evictable = true;
            }
        }
    }
}
#[derive(Default)]
pub(crate) struct HistoryBroker {
    busy: Arc<AtomicBool>,
    save_busy: Arc<AtomicBool>,
    cache: Mutex<Cache>,
}
impl HistoryBroker {
    #[cfg(test)]
    pub(super) fn import_for_discovery_test(
        &self,
        service: &CoordinatorService,
        session: &CoreSession,
        blobs: &BlobStore,
        request: &HistoryImportRequest,
    ) -> Result<HistoryReceipt, String> {
        let mut cache = self.cache.lock().map_err(|_| FAILED)?;
        let prepared = cache.original(request)?;
        let receipt = core(service.import_project_history(session, request, prepared, blobs))?;
        cache.outcome(request, true);
        Ok(receipt)
    }

    pub(super) fn retain_discovered_preview(
        &self,
        preview: PreparedHistoryPreview,
    ) -> Result<HistoryPreview, String> {
        self.cache.lock().map_err(|_| FAILED)?.insert(preview)
    }
}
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
    operation: impl FnOnce(&Held, &HistoryBroker) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let broker = Arc::clone(&state.history);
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
    .map_err(|_| {
        "History request was interrupted. Check the original saved outcome before retrying."
            .to_string()
    })?
}
fn core<T>(result: codeswitch_orchestrator::Result<T>) -> Result<T, String> {
    result.map_err(|_| FAILED.into())
}

#[tauri::command]
pub async fn preview_project_history(
    state: State<'_, DesktopState>,
    request: HistoryPreviewRequest,
) -> Result<HistoryPreview, String> {
    if request.content.len() > RAW_LIMIT || request.file_name.len() > 256 {
        return Err("The selected file exceeds the history preview limits.".into());
    }
    run(state, move |held, broker| {
        let prepared = core(
            held.service
                .preview_project_history(&held.session, &request),
        )?;
        broker.cache.lock().map_err(|_| FAILED)?.insert(prepared)
    })
    .await
}
#[tauri::command]
pub async fn import_project_history(
    state: State<'_, DesktopState>,
    request: HistoryImportRequest,
) -> Result<HistoryReceipt, String> {
    if request.document_ids.len() > 64 || request.preview_digest.len() != 64 {
        return Err(FAILED.into());
    }
    run(state, move |held, broker| {
        let mut cache = broker.cache.lock().map_err(|_| FAILED)?;
        let prepared = cache.original(&request)?;
        let receipt = core(held.service.import_project_history(
            &held.session,
            &request,
            prepared,
            &held.blobs,
        ))?;
        cache.outcome(&request, true);
        Ok(receipt)
    })
    .await
}
#[tauri::command]
pub async fn get_project_history_receipt(
    state: State<'_, DesktopState>,
    request: HistoryReceiptRequest,
) -> Result<Option<HistoryReceipt>, String> {
    run(state, move |held, broker| {
        // The same busy lane proves the original synchronous commit attempt has
        // ended. A null read never cancels a live or retained asynchronous commit.
        let result = core(
            held.service
                .get_project_history_receipt(&held.session, &request),
        )?;
        if let HistoryMutationRequest::Import(original) = &request.mutation {
            broker
                .cache
                .lock()
                .map_err(|_| FAILED)?
                .outcome(original, result.is_some());
        }
        Ok(result)
    })
    .await
}
macro_rules! read_command {
    ($name:ident,$request:ty,$response:ty) => {
        #[tauri::command]
        pub async fn $name(
            state: State<'_, DesktopState>,
            request: $request,
        ) -> Result<$response, String> {
            run(state, move |held, _| {
                core(held.service.$name(&held.session, &request))
            })
            .await
        }
    };
    ($name:ident,$request:ty,$response:ty,blobs) => {
        #[tauri::command]
        pub async fn $name(
            state: State<'_, DesktopState>,
            request: $request,
        ) -> Result<$response, String> {
            run(state, move |held, _| {
                core(held.service.$name(&held.session, &request, &held.blobs))
            })
            .await
        }
    };
}
read_command!(get_project_history, HistoryListRequest, HistoryPage);
read_command!(
    read_project_history,
    HistoryReadRequest,
    HistoryReadView,
    blobs
);
read_command!(
    search_project_history,
    HistorySearchRequest,
    HistorySearchView
);
read_command!(
    select_project_history_context,
    HistorySelectionRequest,
    HistoryReceipt
);
read_command!(
    preview_project_history_context,
    HistoryContextRequest,
    HistoryContextView,
    blobs
);
read_command!(
    export_project_history,
    HistoryExportRequest,
    HistoryExportView,
    blobs
);

#[tauri::command]
pub async fn save_project_history_export(
    app: tauri::AppHandle,
    state: State<'_, DesktopState>,
    request: HistoryExportRequest,
) -> Result<save::HistoryExportSaveView, String> {
    let save_permit = Permit::acquire(&state.history.save_busy)?;
    // Build authenticated screened bytes while scoped, then release Store/runtime
    // and foreground history lane before the user sees the native save panel.
    let export = run(state, move |held, _| {
        core(
            held.service
                .export_project_history(&held.session, &request, &held.blobs),
        )
    })
    .await?;
    save::save_export(app, export, save_permit).await
}

#[cfg(test)]
#[path = "project_history_tests.rs"]
mod tests;
