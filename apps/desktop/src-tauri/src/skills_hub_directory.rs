//! Native chooser and original capture owner for explicit directory imports.
//! Paths and file bytes never arrive from the renderer. Capturing does not
//! install a skill; declared classes and metadata remain untrusted input.
use super::{core, run, Held, Permit, SkillsBroker, FAILED};
use crate::DesktopState;
use codeswitch_orchestrator::skills::{
    capture_skill_directory, CapturedSkillDirectory, SkillDirectoryClass, SkillFileView,
    SkillPreview, SkillScope, SkillSidecar,
};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Arc};
use tauri::State;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillDirectorySelection {
    project_id: Uuid,
    project_revision: u64,
    capture_id: Uuid,
    capture_digest: String,
    files: Vec<SkillFileView>,
    raw_bytes: usize,
    non_atomic: bool,
    effective_enabled: bool,
    execution_available: bool,
}

pub(super) struct Selection {
    capture: CapturedSkillDirectory,
    view: SkillDirectorySelection,
    core_instance: Uuid,
    core_generation: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChooseSkillDirectoryRequest {
    scope: SkillScope,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewSkillDirectoryRequest {
    scope: SkillScope,
    capture_id: Uuid,
    capture_digest: String,
    sidecar: SkillSidecar,
    classes: Vec<SkillDirectoryClass>,
}

fn replaceable(b: &SkillsBroker) -> Result<(), String> {
    let cache = b.cache.lock().map_err(|_| FAILED)?;
    if cache
        .entry
        .as_ref()
        .is_some_and(|e| e.original.is_some() && !e.evictable)
    {
        return Err("An original Skills import is unresolved. Check its saved outcome before choosing another directory.".into());
    }
    Ok(())
}

fn retain(
    h: &Held,
    b: &SkillsBroker,
    scope: &SkillScope,
    capture: CapturedSkillDirectory,
) -> Result<SkillDirectorySelection, String> {
    core(h.service.skills().validate_scope(&h.session, scope))?;
    replaceable(b)?;
    let view = SkillDirectorySelection {
        project_id: scope.expected_project_id,
        project_revision: scope.expected_project_revision,
        capture_id: Uuid::new_v4(),
        capture_digest: capture.capture_digest().to_string(),
        files: capture.files().to_vec(),
        raw_bytes: capture.raw_bytes(),
        non_atomic: true,
        effective_enabled: false,
        execution_available: false,
    };
    *b.directory.lock().map_err(|_| FAILED)? = Some(Selection {
        capture,
        view: view.clone(),
        core_instance: h.session.instance(),
        core_generation: h.session.generation(),
    });
    Ok(view)
}

fn preview(
    h: &Held,
    b: &SkillsBroker,
    request: PreviewSkillDirectoryRequest,
) -> Result<SkillPreview, String> {
    // Bound independently of serde's typed allocation. No path or byte payload
    // in these declarations can replace a file held by the original capture.
    if request.capture_digest.len() != 64
        || !request
            .capture_digest
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        || request.classes.is_empty()
        || request.classes.len() > 1024
        || request.classes.iter().any(|c| c.path.len() > 512)
        || serde_json::to_writer(DeclarationLimit(0), &request.sidecar).is_err()
    {
        return Err("The skill directory declarations are invalid or too large.".into());
    }
    core(
        h.service
            .skills()
            .validate_scope(&h.session, &request.scope),
    )?;
    replaceable(b)?;
    let directory = b.directory.lock().map_err(|_| FAILED)?;
    let selected = directory
        .as_ref()
        .ok_or("Choose the skill directory again before previewing it.")?;
    if selected.core_instance != h.session.instance()
        || selected.core_generation != h.session.generation()
        || selected.view.capture_id != request.capture_id
        || selected.view.capture_digest != request.capture_digest
        || selected.view.project_id != request.scope.expected_project_id
        || selected.view.project_revision != request.scope.expected_project_revision
    {
        return Err("The selected skill directory no longer belongs to this project selection. Choose it again.".into());
    }
    let bytes = core(
        selected
            .capture
            .portable_bytes(request.sidecar, request.classes),
    )?;
    let prepared = core(
        h.service
            .skills()
            .preview_import(&h.session, &request.scope, &bytes),
    )?;
    b.cache.lock().map_err(|_| FAILED)?.insert(prepared)
}

struct DeclarationLimit(usize);
impl std::io::Write for DeclarationLimit {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > 16 * 1024 - self.0 {
            return Err(std::io::Error::other("Skill declaration bound"));
        }
        self.0 += bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tauri::command]
pub async fn choose_skill_directory(
    app: tauri::AppHandle,
    state: State<'_, DesktopState>,
    request: ChooseSkillDirectoryRequest,
) -> Result<Option<SkillDirectorySelection>, String> {
    let broker = Arc::clone(&state.skills);
    let permit = Permit::acquire(&broker.busy)?;
    let runtime = state.startup.runtime()?;
    // The blocking owner retains both the lane and application lock through the
    // main-thread panel, capture and final project check, even if IPC is dropped.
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
        core(
            held.service
                .skills()
                .validate_scope(&held.session, &request.scope),
        )?;
        replaceable(&broker)?;
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        app.run_on_main_thread(move || {
            let _ = sender.send(choose());
        })
        .map_err(|_| "The skill directory chooser could not be opened.")?;
        let path = receiver
            .recv()
            .map_err(|_| "The skill directory chooser was interrupted.")??;
        finish_choice(&held, &broker, &request.scope, path)
    })
    .await
    .map_err(|_| {
        "The skill directory capture was interrupted. Choose it again before previewing."
            .to_string()
    })?
}

fn finish_choice(
    h: &Held,
    b: &SkillsBroker,
    scope: &SkillScope,
    path: Option<PathBuf>,
) -> Result<Option<SkillDirectorySelection>, String> {
    let Some(path) = path else {
        return Ok(None);
    };
    // Recheck after the dialog before touching the chosen directory. The core
    // repeats the check after capture, so navigation during either stage rejects.
    core(h.service.skills().validate_scope(&h.session, scope))?;
    replaceable(b)?;
    let capture = capture_skill_directory(&path).map_err(|_| {
        "The complete skill directory could not be captured. Check for links, unsupported files, changing contents, known secret patterns, or size limits.".to_string()
    })?;
    retain(h, b, scope, capture).map(Some)
}

#[tauri::command]
pub async fn preview_skill_directory(
    state: State<'_, DesktopState>,
    request: PreviewSkillDirectoryRequest,
) -> Result<SkillPreview, String> {
    run(state, move |h, b| preview(h, b, request)).await
}

#[cfg(target_os = "macos")]
fn choose() -> Result<Option<PathBuf>, String> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponseCancel, NSModalResponseOK, NSOpenPanel};
    use objc2_foundation::NSString;
    let mtm = MainThreadMarker::new().ok_or("The skill chooser must run on the main thread.")?;
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setTitle(Some(&NSString::from_str(
        "Choose a complete skill directory",
    )));
    panel.setMessage(Some(&NSString::from_str("Include the skill's instructions, scripts, references and assets. Review all captured files before importing.")));
    panel.setCanChooseDirectories(true);
    panel.setCanChooseFiles(false);
    panel.setAllowsMultipleSelection(false);
    panel.setCanCreateDirectories(false);
    panel.setResolvesAliases(false);
    let response = panel.runModal();
    if response == NSModalResponseCancel {
        return Ok(None);
    }
    if response != NSModalResponseOK {
        return Err("The skill chooser could not finish.".into());
    }
    let url = panel.URL().ok_or("No skill directory was selected.")?;
    if !url.isFileURL() {
        return Err("Choose a local skill directory.".into());
    }
    let path = url
        .path()
        .ok_or("The selected skill directory is unavailable.")?;
    Ok(Some(PathBuf::from(path.to_string())))
}

#[cfg(not(target_os = "macos"))]
fn choose() -> Result<Option<PathBuf>, String> {
    Err("Native skill directory import requires macOS.".into())
}

#[cfg(test)]
#[path = "skills_hub_directory_tests.rs"]
mod tests;
