//! Asynchronous evidence-only export owners. IPC selects exact durable requests,
//! never filesystem paths, provider grants, or a restored output capability.
use crate::DesktopState;
#[path = "chat_export_checkpoints.rs"]
pub(crate) mod checkpoints;
use codeswitch_orchestrator::{
    chat_export::*, execution::CoreSession, service::CoordinatorService,
};
use codeswitch_storage::BlobStore;
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex, MutexGuard},
};
use tauri::State;
use uuid::Uuid;
#[cfg(test)]
mod tests;
#[cfg(unix)]
mod writer;

type Result<T> = std::result::Result<T, String>;
#[derive(Clone, Default)]
pub(crate) struct ChatExportBroker {
    active: Arc<Mutex<BTreeSet<Uuid>>>,
}
struct ExportOwner {
    broker: ChatExportBroker,
    id: Uuid,
}
impl Drop for ExportOwner {
    fn drop(&mut self) {
        if let Ok(mut active) = self.broker.active.lock() {
            active.remove(&self.id);
        }
    }
}
// Registry → Store is the only nested lock order. Creation retains this guard
// from before its durable intent until reservation; readers retain it from before
// the Store snapshot until observation. Workers never hold it while choosing,
// reading evidence, or writing files, and release their Store gate before Drop.
struct ExportRegistry<'a> {
    broker: &'a ChatExportBroker,
    active: MutexGuard<'a, BTreeSet<Uuid>>,
}
struct PreparedExport {
    operation: ArchiveExportOperation,
    worker: Option<(ArchiveExportWork, ExportOwner)>,
}
impl ChatExportBroker {
    fn registry(&self) -> Result<ExportRegistry<'_>> {
        Ok(ExportRegistry {
            broker: self,
            active: self
                .active
                .lock()
                .map_err(|_| "The export workers are unavailable.")?,
        })
    }
    fn prepare(
        &self,
        c: &Context,
        prepare: impl FnOnce() -> Result<ArchiveExportPrepared>,
    ) -> Result<PreparedExport> {
        let mut registry = self.registry()?;
        let prepared = prepare()?;
        let Some(work) = prepared.work else {
            return Ok(PreparedExport {
                operation: registry.observe(prepared.operation),
                worker: None,
            });
        };
        match registry.reserve(work.operation_id()) {
            Ok(owner) => Ok(PreparedExport {
                operation: prepared.operation,
                worker: Some((work, owner)),
            }),
            Err(reason) => Ok(PreparedExport {
                operation: c
                    .service
                    .finish_chat_export_work(
                        &c.session,
                        &work,
                        ArchiveExportEnd::Failed(reason),
                        false,
                        ArchiveExportWriteProgress::default(),
                    )
                    .map_err(failure)?,
                worker: None,
            }),
        }
    }
    fn inspect(
        &self,
        read: impl FnOnce() -> Result<Option<ArchiveExportOperation>>,
    ) -> Result<Option<ArchiveExportOperation>> {
        let registry = self.registry()?;
        Ok(read()?.map(|operation| registry.observe(operation)))
    }
    fn list(&self, read: impl FnOnce() -> Result<ArchiveExportList>) -> Result<ArchiveExportList> {
        let registry = self.registry()?;
        let mut page = read()?;
        page.operations = page
            .operations
            .into_iter()
            .map(|operation| registry.observe(operation))
            .collect();
        Ok(page)
    }
    fn cancel(
        &self,
        cancel: impl FnOnce() -> Result<ArchiveExportOperation>,
    ) -> Result<ArchiveExportOperation> {
        let registry = self.registry()?;
        Ok(registry.observe(cancel()?))
    }
}
impl ExportRegistry<'_> {
    fn reserve(&mut self, id: Uuid) -> Result<ExportOwner> {
        if self.active.len() >= 4 || !self.active.insert(id) {
            return Err("Four export workers are already active. Inspect or stop their original operations before starting another.".into());
        }
        Ok(ExportOwner {
            broker: self.broker.clone(),
            id,
        })
    }
    fn observe(&self, mut operation: ArchiveExportOperation) -> ArchiveExportOperation {
        if !self.active.contains(&operation.operation_id)
            && matches!(
                operation.state,
                ArchiveExportPhase::Preparing
                    | ArchiveExportPhase::ChoosingDestination
                    | ArchiveExportPhase::Writing
                    | ArchiveExportPhase::CancelRequested
            )
        {
            operation.state=ArchiveExportPhase::Interrupted{reason:"The original export worker is unavailable. No chooser or file output was replayed. Inspect retained partial output before explicitly starting another export.".into(),partial:operation.file_name.is_some()};
        }
        operation
    }
}
#[derive(Clone)]
struct Context {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    blobs: Arc<BlobStore>,
}
fn context(state: &DesktopState) -> Result<Context> {
    let runtime = state.startup.runtime()?;
    let runtime = runtime
        .lock()
        .map_err(|_| "The conversation export is unavailable.")?;
    Ok(Context {
        service: Arc::clone(&runtime.service),
        session: Arc::clone(&runtime.execution_session),
        blobs: Arc::clone(&runtime.blobs),
    })
}
fn failure(error: impl std::fmt::Display) -> String {
    error.to_string()
}
fn joined(_: impl std::fmt::Display) -> String {
    "The export reply is unavailable. Inspect the original request ID; do not resubmit or reopen the chooser automatically.".into()
}

#[tauri::command]
pub async fn get_chat_export_context(
    state: State<'_, DesktopState>,
    request: ArchiveExportContextRequest,
) -> Result<ArchiveExportContext> {
    let c = context(&state)?;
    tauri::async_runtime::spawn_blocking(move || {
        c.service
            .chat_export_context(&c.session, &request)
            .map_err(failure)
    })
    .await
    .map_err(joined)?
}
#[tauri::command]
pub async fn list_chat_export_operations(
    state: State<'_, DesktopState>,
    request: ArchiveExportListRequest,
) -> Result<ArchiveExportList> {
    let c = context(&state)?;
    let broker = state.chat_exports.clone();
    tauri::async_runtime::spawn_blocking(move || {
        broker.list(|| {
            c.service
                .list_chat_exports(&c.session, &request)
                .map_err(failure)
        })
    })
    .await
    .map_err(joined)?
}
#[tauri::command]
pub async fn inspect_chat_export(
    state: State<'_, DesktopState>,
    request: ArchiveExportInspectRequest,
) -> Result<Option<ArchiveExportOperation>> {
    let c = context(&state)?;
    let broker = state.chat_exports.clone();
    tauri::async_runtime::spawn_blocking(move || {
        broker.inspect(|| {
            c.service
                .inspect_chat_export(&c.session, &request)
                .map_err(failure)
        })
    })
    .await
    .map_err(joined)?
}
#[tauri::command]
pub async fn cancel_chat_export(
    state: State<'_, DesktopState>,
    request: ArchiveExportCancelRequest,
) -> Result<ArchiveExportOperation> {
    let c = context(&state)?;
    let broker = state.chat_exports.clone();
    tauri::async_runtime::spawn_blocking(move || {
        broker.cancel(|| {
            c.service
                .cancel_chat_export(&c.session, &request)
                .map_err(failure)
        })
    })
    .await
    .map_err(joined)?
}
#[tauri::command]
pub async fn preview_chat_export(
    state: State<'_, DesktopState>,
    request: ArchiveExportPreviewRequest,
) -> Result<ArchiveExportOperation> {
    let c = context(&state)?;
    let broker = state.chat_exports.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let prepared = broker.prepare(&c, || {
            c.service
                .prepare_chat_export_preview(&c.session, &request)
                .map_err(failure)
        })?;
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
fn run_preview(c: &Context, work: &ArchiveExportWork) -> Result<()> {
    loop {
        let chunk = c
            .service
            .read_chat_export_chunk(&c.session, &c.blobs, work)
            .map_err(failure)?;
        let done = chunk.final_chunk;
        c.service
            .acknowledge_chat_export_chunk(
                &c.session,
                work,
                chunk,
                ArchiveExportWriteProgress::default(),
            )
            .map_err(failure)?;
        if done {
            return Ok(());
        }
    }
}
#[tauri::command]
pub async fn save_chat_export(
    app: tauri::AppHandle,
    state: State<'_, DesktopState>,
    request: ArchiveExportSaveRequest,
) -> Result<ArchiveExportOperation> {
    let c = context(&state)?;
    let broker = state.chat_exports.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // This durable intent is completed before the background worker can
        // enqueue a chooser, inspect a destination, or write a single byte.
        let prepared = broker.prepare(&c, || {
            c.service
                .prepare_chat_export_save(&c.session, &request)
                .map_err(failure)
        })?;
        if let Some((work, owner)) = prepared.worker {
            tauri::async_runtime::spawn_blocking(move || {
                let _owner = owner;
                run_save(app, &c, &work);
            });
        }
        Ok(prepared.operation)
    })
    .await
    .map_err(joined)?
}
#[cfg(unix)]
fn run_save(app: tauri::AppHandle, c: &Context, work: &ArchiveExportWork) {
    let mut output: Option<writer::BundleWriter> = None;
    let mut selected = false;
    let result = (|| -> Result<()> {
        let selection = c
            .service
            .chat_export_selection(&c.session, work)
            .map_err(failure)?;
        let Some(path) = choose_destination(
            app,
            format!(
                "ordinary-history-{}.codeswitch-history.tar",
                work.operation_id()
            ),
        )?
        else {
            c.service
                .finish_chat_export_work(
                    &c.session,
                    work,
                    ArchiveExportEnd::Cancelled,
                    false,
                    ArchiveExportWriteProgress::default(),
                )
                .map_err(failure)?;
            return Ok(());
        };
        let destination = writer::Destination::open(&path)?;
        c.service
            .select_chat_export_destination(
                &c.session,
                work,
                destination.name(),
                destination.audit(),
            )
            .map_err(failure)?;
        selected = true;
        let mut fence = |effect: &mut dyn FnMut() -> Result<()>| -> Result<()> {
            let _guard = c
                .service
                .lock_chat_export_effect(&c.session, work)
                .map_err(failure)?;
            effect()
        };
        output = Some(writer::BundleWriter::create(destination, &mut fence)?);
        let output = output
            .as_mut()
            .ok_or("The export output owner is unavailable.")?;
        loop {
            let chunk = c
                .service
                .read_chat_export_chunk(&c.session, &c.blobs, work)
                .map_err(failure)?;
            let done = chunk.final_chunk;
            output.write_chunk(&chunk, &mut fence)?;
            c.service
                .acknowledge_chat_export_chunk(&c.session, work, chunk, output.progress())
                .map_err(failure)?;
            if done {
                break;
            }
        }
        let manifest = output.prepare_manifest(work.operation_id(), &selection, &mut fence)?;
        c.service
            .seal_chat_export(&c.session, work, manifest.seal.clone(), || {
                output
                    .write_final_manifest(&manifest)
                    .map_err(codeswitch_orchestrator::Error::Persistence)
            })
            .map_err(failure)?;
        Ok(())
    })();
    if let Err(reason) = result {
        let stats = output
            .as_ref()
            .map_or_else(ArchiveExportWriteProgress::default, |writer| {
                writer.progress()
            });
        // Metadata-only outcome remains permitted when a project deletion fence
        // stopped the worker. No canonical source or path grant is rehydrated.
        let _ = c.service.finish_chat_export_work(
            &c.session,
            work,
            ArchiveExportEnd::Failed(reason),
            selected,
            stats,
        );
    }
}
#[cfg(not(unix))]
fn run_save(_app: tauri::AppHandle, c: &Context, work: &ArchiveExportWork) {
    let _ = c.service.finish_chat_export_work(
        &c.session,
        work,
        ArchiveExportEnd::Failed(
            "Native history export requires a supported local filesystem.".into(),
        ),
        false,
        ArchiveExportWriteProgress::default(),
    );
}
#[cfg(target_os = "macos")]
fn choose_destination(app: tauri::AppHandle, name: String) -> Result<Option<std::path::PathBuf>> {
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        let _ = sender.send(choose_on_main_thread(&name));
    })
    .map_err(|_| "The native export chooser could not open.")?;
    receiver
        .recv()
        .map_err(|_| "The native export chooser was interrupted.")?
}
#[cfg(target_os = "macos")]
fn choose_on_main_thread(name: &str) -> Result<Option<std::path::PathBuf>> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponseCancel, NSModalResponseOK, NSSavePanel};
    use objc2_foundation::NSString;
    let marker = MainThreadMarker::new().ok_or("The export chooser requires the main thread.")?;
    let panel = NSSavePanel::savePanel(marker);
    panel.setTitle(Some(&NSString::from_str(
        "Save ordinary conversation history",
    )));
    panel.setMessage(Some(&NSString::from_str("Choose a new .tar file name. The export contains JSONL parts, retained raw evidence and a final manifest. Existing files and folders are not overwritten. Partial files remain available if saving stops.")));
    panel.setNameFieldStringValue(&NSString::from_str(name));
    panel.setCanCreateDirectories(false);
    panel.setExtensionHidden(false);
    let response = panel.runModal();
    if response == NSModalResponseCancel {
        return Ok(None);
    }
    if response != NSModalResponseOK {
        return Err("The export chooser did not finish.".into());
    }
    let url = panel
        .URL()
        .ok_or("The export chooser returned no destination.")?;
    if !url.isFileURL() {
        return Err("Choose a local export destination.".into());
    }
    let path = url
        .path()
        .ok_or("The chosen local export destination is unavailable.")?;
    Ok(Some(std::path::PathBuf::from(path.to_string())))
}
#[cfg(not(target_os = "macos"))]
fn choose_destination(_app: tauri::AppHandle, _name: String) -> Result<Option<std::path::PathBuf>> {
    Err("Native export destination selection currently requires macOS.".into())
}
