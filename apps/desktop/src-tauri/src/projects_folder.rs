//! A scoped, read-only folder choice. Project registration remains a separate command.
use super::DesktopState;
use codeswitch_orchestrator::{execution::CoreSession, service::CoordinatorService};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
use tauri::State;
use uuid::Uuid;

static CHOOSER_BUSY: AtomicBool = AtomicBool::new(false);
const CHANGED: &str = "The open project changed while choosing a folder. Open the chooser again.";
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChooseLocalProjectFolderRequest {
    pub expected_project_id: Option<Uuid>,
    pub expected_project_revision: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalProjectFolderSelection {
    pub name: String,
    pub root_path: String,
}
struct Permit<'a>(&'a AtomicBool);
impl<'a> Permit<'a> {
    fn acquire(busy: &'a AtomicBool) -> Result<Self, String> {
        busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "A project folder chooser is already open.".to_string())?;
        Ok(Self(busy))
    }
}
impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
struct Owner {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    _application_lock: crate::application_lock::ApplicationLockLease,
}
#[tauri::command]
pub async fn choose_local_project_folder(
    app: tauri::AppHandle,
    state: State<'_, DesktopState>,
    request: ChooseLocalProjectFolderRequest,
) -> Result<Option<LocalProjectFolderSelection>, String> {
    let permit = Permit::acquire(&CHOOSER_BUSY)?;
    let runtime = state.startup.runtime()?;
    // The worker owns the permit and application descriptor even if IPC is abandoned.
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        let owner = {
            let runtime = runtime
                .lock()
                .map_err(|_| "Project folder selection is unavailable.")?;
            Owner {
                service: Arc::clone(&runtime.service),
                session: Arc::clone(&runtime.execution_session),
                _application_lock: runtime
                    ._application_lock
                    .try_clone()
                    .map_err(|_| "Application ownership could not be retained.")?,
            }
        };
        choose_bound(&owner, &request, || {
            let (send, receive) = std::sync::mpsc::sync_channel(1);
            app.run_on_main_thread(move || {
                let _ = send.send(choose_native());
            })
            .map_err(|_| "The project folder chooser could not be opened.".to_string())?;
            receive
                .recv()
                .map_err(|_| "The project folder chooser was interrupted.".to_string())?
        })
    })
    .await
    .map_err(|_| "Project folder selection was interrupted. Choose the folder again.".to_string())?
}
fn validate_scope(owner: &Owner, request: &ChooseLocalProjectFolderRequest) -> Result<(), String> {
    if request.expected_project_id.is_some_and(|id| id.is_nil()) {
        return Err(CHANGED.into());
    }
    let catalog = owner
        .service
        .project_catalog(&owner.session)
        .map_err(|_| CHANGED.to_string())?;
    if catalog.selected_project_id != request.expected_project_id
        || catalog.project_revision != request.expected_project_revision
    {
        return Err(CHANGED.into());
    }
    Ok(())
}
fn choose_bound(
    owner: &Owner,
    request: &ChooseLocalProjectFolderRequest,
    choose: impl FnOnce() -> Result<Option<PathBuf>, String>,
) -> Result<Option<LocalProjectFolderSelection>, String> {
    validate_scope(owner, request)?;
    let chosen = choose()?;
    validate_scope(owner, request)?;
    let selected = chosen.map(|path| selection(&path)).transpose()?;
    validate_scope(owner, request)?;
    Ok(selected)
}
fn selection(path: &Path) -> Result<LocalProjectFolderSelection, String> {
    if !path.is_absolute() {
        return Err("Choose an existing local project folder.".into());
    }
    path.to_str()
        .ok_or("The folder path must be valid UTF-8.")?;
    let canonical = path
        .canonicalize()
        .map_err(|_| "The chosen folder is no longer available.".to_string())?;
    if !canonical.is_dir() {
        return Err("Choose a folder, not a file.".into());
    }
    let root_path = canonical
        .to_str()
        .filter(|value| value.len() <= 4096 && !value.chars().any(char::is_control))
        .ok_or(concat!(
            "The folder path must be valid UTF-8 without control characters ",
            "and fit the supported path length."
        ))?
        .to_owned();
    let basename = canonical
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("Choose a project folder with a name.")?
        .trim();
    if basename.is_empty() || basename.chars().any(char::is_control) {
        return Err("The selected folder needs a readable project name.".into());
    }
    // Project labels have a 200-byte limit; shortening this label never changes the path.
    let mut name = String::new();
    for character in basename.chars() {
        if name.len() + character.len_utf8() > 200 {
            break;
        }
        name.push(character);
    }
    Ok(LocalProjectFolderSelection { name, root_path })
}
#[cfg(target_os = "macos")]
fn choose_native() -> Result<Option<PathBuf>, String> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponseCancel, NSModalResponseOK, NSOpenPanel};
    use objc2_foundation::NSString;
    let marker =
        MainThreadMarker::new().ok_or("The project chooser must run on the main thread.")?;
    let panel = NSOpenPanel::openPanel(marker);
    panel.setTitle(Some(&NSString::from_str("Open Project")));
    panel.setPrompt(Some(&NSString::from_str("Open")));
    panel.setCanChooseDirectories(true);
    panel.setCanChooseFiles(false);
    panel.setAllowsMultipleSelection(false);
    panel.setCanCreateDirectories(false);
    panel.setResolvesAliases(true);
    let response = panel.runModal();
    if response == NSModalResponseCancel {
        return Ok(None);
    }
    if response != NSModalResponseOK {
        return Err("The project chooser could not finish.".into());
    }
    let url = panel.URL().ok_or("No project folder was selected.")?;
    if !url.isFileURL() {
        return Err("Choose a local project folder.".into());
    }
    let path = url
        .path()
        .ok_or("The chosen project folder is unavailable.")?;
    Ok(Some(PathBuf::from(path.to_string())))
}
#[cfg(not(target_os = "macos"))]
fn choose_native() -> Result<Option<PathBuf>, String> {
    Err("The native project folder chooser requires macOS.".into())
}

#[cfg(test)]
#[path = "projects_folder_tests.rs"]
mod tests;
