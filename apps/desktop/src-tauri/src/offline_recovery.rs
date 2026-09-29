//! Secure native-only recovery-key prompts. IPC contains identities/status only.
use crate::{startup::StartupPhase, DesktopState};
use codeswitch_storage::{inspect_backup, unwrap_recovery_key, BackupOptions, OfflineBackupAccess};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};
use tauri::{Manager, State};
use uuid::Uuid;
use zeroize::Zeroizing;
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecoveryRequest {
    session_id: Uuid,
    request_id: Uuid,
    operation: RecoveryOperation,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RecoveryOperation {
    ExportKey,
    ImportKey,
    ActivateRestored,
    InspectRestored,
    TrashRestored,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryStatus {
    request_id: Uuid,
    operation: RecoveryOperation,
    phase: String,
    message: Option<String>,
    inspection: Option<codeswitch_storage::RestoredGeneration>,
}
static REQUESTS: LazyLock<Mutex<BTreeMap<Uuid, (RecoveryRequest, RecoveryStatus)>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RestoredReadRequest {
    session_id: Uuid,
    request_id: Uuid,
    kind: codeswitch_storage::ManagedRootKind,
    relative_path: String,
    #[serde(default)]
    cursor: Option<codeswitch_storage::RestoredDirectoryCursor>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoredPageResponse {
    session_id: Uuid,
    request_id: Uuid,
    generation_id: Uuid,
    page: codeswitch_storage::RestoredDirectoryPage,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoredFileResponse {
    session_id: Uuid,
    request_id: Uuid,
    generation_id: Uuid,
    kind: codeswitch_storage::ManagedRootKind,
    relative_path: String,
    content: Option<String>,
    bytes: usize,
    binary: bool,
}
fn inspected_id(request: &RestoredReadRequest) -> Result<Uuid, String> {
    let held = REQUESTS
        .lock()
        .map_err(|_| "Recovery inspection unavailable")?;
    let (original, status) = held
        .get(&request.request_id)
        .ok_or("Inspect a restored generation first")?;
    if original.session_id != request.session_id
        || original.operation != RecoveryOperation::InspectRestored
        || status.phase != "succeeded"
    {
        return Err("This request has no completed restored-data inspection".into());
    }
    let generation = status
        .inspection
        .as_ref()
        .ok_or("Inspect a restored generation first")?;
    if !generation
        .root_mappings
        .iter()
        .any(|mapping| mapping.kind == request.kind)
    {
        return Err("This managed folder is absent from the inspected generation".into());
    }
    Ok(generation.id)
}
#[tauri::command]
pub async fn list_restored_directory(
    app: tauri::AppHandle,
    state: State<'_, DesktopState>,
    request: RestoredReadRequest,
) -> Result<RestoredPageResponse, String> {
    require(&state, request.session_id)?;
    let id = inspected_id(&request)?;
    let guard = state
        .startup
        .acquire_maintenance_operation(request.session_id)?;
    let root = app
        .path()
        .app_data_dir()
        .map_err(|_| "Application directory unavailable")?;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        let owner = open_owner(&root)?;
        let page = owner
            .list_restored_root_directory(
                id,
                request.kind,
                &request.relative_path,
                request.cursor.as_ref(),
            )
            .map_err(|_| {
                "The recovered directory changed or could not be authenticated. Refresh the folder."
            })?;
        Ok(RestoredPageResponse {
            session_id: request.session_id,
            request_id: request.request_id,
            generation_id: id,
            page,
        })
    })
    .await
    .map_err(|_| "Recovered directory inspection was interrupted")?
}
#[tauri::command]
pub async fn read_restored_file(
    app: tauri::AppHandle,
    state: State<'_, DesktopState>,
    request: RestoredReadRequest,
) -> Result<RestoredFileResponse, String> {
    require(&state, request.session_id)?;
    if request.cursor.is_some() {
        return Err("A file preview does not accept a directory cursor".into());
    }
    let id = inspected_id(&request)?;
    let guard = state
        .startup
        .acquire_maintenance_operation(request.session_id)?;
    let root = app
        .path()
        .app_data_dir()
        .map_err(|_| "Application directory unavailable")?;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        let owner = open_owner(&root)?;
        let bytes = owner.read_restored_root_file(id, request.kind, &request.relative_path).map_err(|_| "Choose an unchanged ordinary file under 32 KiB. Links and external paths are not opened.")?;
        let content = std::str::from_utf8(&bytes).ok().filter(|text| !text.contains('\0')).map(str::to_owned);
        Ok(RestoredFileResponse { session_id: request.session_id, request_id: request.request_id, generation_id: id, kind: request.kind, relative_path: request.relative_path, binary: content.is_none(), content, bytes: bytes.len() })
    }).await.map_err(|_| "Recovered file inspection was interrupted")?
}
#[tauri::command]
pub async fn get_offline_recovery_status(
    state: State<'_, DesktopState>,
    request: RecoveryRequest,
) -> Result<RecoveryStatus, String> {
    require(&state, request.session_id)?;
    let held = REQUESTS
        .lock()
        .map_err(|_| "Recovery-key status unavailable")?;
    let (saved, status) = held
        .get(&request.request_id)
        .ok_or("The original key operation is unavailable")?;
    if *saved != request {
        return Err("The original key operation identity changed".into());
    }
    Ok(status.clone())
}
fn require(state: &DesktopState, id: Uuid) -> Result<(), String> {
    if crate::application_profile::name()?.is_some() {
        return Err("Recovery keys are unavailable in verification profiles".into());
    }
    let status = state.startup.status()?;
    if status.phase != StartupPhase::Maintenance || status.maintenance_id != Some(id) {
        return Err("Open offline backup and recovery before managing recovery keys".into());
    }
    Ok(())
}
#[tauri::command]
pub async fn start_offline_recovery_operation(
    app: tauri::AppHandle,
    state: State<'_, DesktopState>,
    request: RecoveryRequest,
) -> Result<RecoveryStatus, String> {
    require(&state, request.session_id)?;
    if request.request_id.is_nil() {
        return Err("Invalid recovery-key request identity".into());
    }
    let mut held = REQUESTS
        .lock()
        .map_err(|_| "Recovery-key status unavailable")?;
    if let Some((saved, status)) = held.get(&request.request_id) {
        if *saved != request {
            return Err("The original key request cannot be changed".into());
        }
        return Ok(status.clone());
    }
    if held.len() >= 64 {
        return Err("Restart before managing more recovery keys".into());
    }
    let guard = state
        .startup
        .acquire_maintenance_operation(request.session_id)?;
    let root = app
        .path()
        .app_data_dir()
        .map_err(|_| "Application directory unavailable")?;
    let status = RecoveryStatus {
        request_id: request.request_id,
        operation: request.operation,
        phase: "running".into(),
        message: None,
        inspection: None,
    };
    held.insert(request.request_id, (request.clone(), status.clone()));
    drop(held);
    let original_id = request.request_id;
    let launched=std::thread::Builder::new().name("codeswitch-recovery-key".into()).spawn(move||{
  let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||run(&app,&root,request.operation,request.request_id))).unwrap_or_else(|_|Err("Key operation was interrupted; inspect the selected file before starting another export".into()));
  drop(guard);if let Ok(mut held)=REQUESTS.lock(){if let Some((_,status))=held.get_mut(&request.request_id){match result{Ok(message)=>{status.phase=if message.is_some(){"succeeded"}else{"cancelled"}.into();status.message=message},Err(message)=>{status.phase="failed".into();status.message=Some(message)}}}}
 });
    if launched.is_err() {
        let mut held = REQUESTS.lock().map_err(|_| "Recovery status unavailable")?;
        if let Some((_, status)) = held.get_mut(&original_id) {
            status.phase = "failed".into();
            status.message = Some("Recovery worker could not start".into());
            return Ok(status.clone());
        }
    }
    Ok(status)
}
fn prompt<T: Send + 'static>(
    app: &tauri::AppHandle,
    work: impl FnOnce() -> Result<Option<T>, String> + Send + 'static,
) -> Result<Option<T>, String> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        let _ = tx.send(work());
    })
    .map_err(|_| "The secure native dialog could not open")?;
    rx.recv()
        .map_err(|_| "The secure native dialog was interrupted")?
}
fn run(
    app: &tauri::AppHandle,
    root: &Path,
    operation: RecoveryOperation,
    request_id: Uuid,
) -> Result<Option<String>, String> {
    if matches!(
        operation,
        RecoveryOperation::InspectRestored | RecoveryOperation::TrashRestored
    ) {
        return review_restored(app, root, operation, request_id);
    }
    if operation == RecoveryOperation::ActivateRestored {
        let Some(path) = prompt(app, || {
            choose_directory("Choose a verified restored data folder")
        })?
        else {
            return Ok(None);
        };
        let owner = OfflineBackupAccess::open_existing_key(root, BackupOptions::default(), || {
            codeswitch_storage::app_key("dev.codeswitchos.desktop", "database-v1", false)
                .map(Zeroizing::new)
                .map_err(Into::into)
        })
        .map_err(|_| {
            "Close other app instances and unlock the existing application key before activation"
        })?;
        owner.activate_restored(&path,request_id).map_err(|_|"Restored data activation was not acknowledged. Original data remains retained. Check the original request before retrying; incomplete or changed data is never activated.")?;
        return Ok(Some("Restored data selected. Return to startup and open the workspace to start a fresh application session. Previous stores remain retained; saved runs will not resume automatically.".into()));
    }

    let Some(passphrase) = prompt(app, move || secure_passphrase(operation))? else {
        return Ok(None);
    };
    match operation {
        RecoveryOperation::ExportKey => {
            let Some(path) = prompt(app, || choose_key(true))? else {
                return Ok(None);
            };
            let owner =
                OfflineBackupAccess::open_existing_key(root, BackupOptions::default(), || {
                    codeswitch_storage::app_key("dev.codeswitchos.desktop", "database-v1", false)
                        .map(Zeroizing::new)
                        .map_err(Into::into)
                })
                .map_err(|_| {
                    "Close other app instances and unlock the existing key before exporting"
                })?;
            let bytes = owner
                .export_recovery_key(passphrase.as_bytes())
                .map_err(|_| {
                    "The application key could not be wrapped with this recovery passphrase"
                })?;
            write_new_key(&path, &bytes)?;
            Ok(Some("Encrypted recovery key exported. Keep its passphrase separately; no provider credentials were included.".into()))
        }
        RecoveryOperation::ImportKey => {
            let Some(path) = prompt(app, || choose_key(false))? else {
                return Ok(None);
            };
            let bytes = read_key(&path)?;
            let key = unwrap_recovery_key(&bytes, passphrase.as_bytes())
                .map_err(|_| "The recovery file or passphrase could not be authenticated")?;
            let Some(package) = prompt(app, choose_backup)? else {
                return Ok(None);
            };
            inspect_backup(&package, &key, BackupOptions::default()).map_err(|_| {
                "The selected encrypted backup does not authenticate with this recovery key"
            })?;
            ensure_import_root(root)?;
            let _owner =
                OfflineBackupAccess::open_existing_key(root, BackupOptions::default(), || {
                    Ok(Zeroizing::new(*key))
                })
                .map_err(|_| "Close other app instances before importing the application key")?;
            codeswitch_storage::install_recovered_app_key("dev.codeswitchos.desktop","database-v1",&key).map_err(|_|"The recovered key could not be installed. A different existing application key is never replaced.")?;
            Ok(Some("Recovered application key authenticated against the selected backup and saved in Keychain.".into()))
        }
        RecoveryOperation::ActivateRestored
        | RecoveryOperation::InspectRestored
        | RecoveryOperation::TrashRestored => unreachable!(),
    }
}
fn read_key(path: &Path) -> Result<Vec<u8>, String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
        .map_err(|_| "Recovery-key file unavailable")?;
    let meta = file
        .metadata()
        .map_err(|_| "Recovery-key file unavailable")?;
    if !meta.is_file() || meta.len() != 84 || meta.nlink() != 1 {
        return Err("Invalid recovery-key file".into());
    }
    let mut bytes = Vec::new();
    file.take(85)
        .read_to_end(&mut bytes)
        .map_err(|_| "Recovery-key file could not be read")?;
    if bytes.len() != 84 {
        return Err("Recovery-key file changed".into());
    }
    Ok(bytes)
}
fn write_new_key(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().ok_or("Choose a local recovery-key file")?;
    if parent
        .canonicalize()
        .map_err(|_| "Selected folder unavailable")?
        != parent
    {
        return Err("Choose a direct local folder".into());
    }
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(parent)
        .map_err(|_| "Selected folder unavailable")?;
    let meta = dir.metadata().map_err(|_| "Selected folder unavailable")?;
    if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o022 != 0 {
        return Err("Choose a private user-owned folder".into());
    }
    let leaf = std::ffi::CString::new(
        path.file_name()
            .and_then(|v| v.to_str())
            .ok_or("Invalid file name")?,
    )
    .map_err(|_| "Invalid file name")?;
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            leaf.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )
    };
    if fd < 0 {
        return Err(
            "The recovery-key file already exists or cannot be created; it was not overwritten"
                .into(),
        );
    }
    let mut file = unsafe { File::from_raw_fd(fd) };
    file.write_all(bytes).and_then(|_|file.sync_all()).and_then(|_|dir.sync_all()).map_err(|_|"The export may be present but its write was not confirmed; inspect it before another export")?;
    let now = std::fs::symlink_metadata(parent).map_err(|_| "Selected folder changed")?;
    if now.dev() != meta.dev() || now.ino() != meta.ino() {
        return Err(
            "The selected folder changed during export; inspect the original destination".into(),
        );
    }
    Ok(())
}
#[cfg(target_os = "macos")]
fn secure_passphrase(operation: RecoveryOperation) -> Result<Option<Zeroizing<String>>, String> {
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{NSAlert, NSSecureTextField};
    use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
    let mtm = MainThreadMarker::new().ok_or("Secure prompt must run on the main thread")?;
    let ask = |title: &str| {
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str(title));
        alert.setInformativeText(&NSString::from_str("Use at least 12 characters. This passphrase stays in the native app and protects only the application recovery key."));
        alert.addButtonWithTitle(&NSString::from_str("Continue"));
        alert.addButtonWithTitle(&NSString::from_str("Cancel"));
        let input = NSSecureTextField::initWithFrame(
            NSSecureTextField::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(360.0, 28.0)),
        );
        alert.setAccessoryView(Some(&input));
        let response = alert.runModal();
        let secret = Zeroizing::new(input.stringValue().to_string());
        input.setStringValue(&NSString::from_str(""));
        if response != 1000 {
            None
        } else {
            Some(secret)
        }
    };
    let Some(secret) = ask(if operation == RecoveryOperation::ExportKey {
        "Protect the recovery key"
    } else {
        "Unlock the recovery key"
    }) else {
        return Ok(None);
    };
    if !(12..=1024).contains(&secret.len()) {
        return Err("Use a passphrase of 12–1024 bytes".into());
    }
    if operation == RecoveryOperation::ExportKey {
        let Some(confirm) = ask("Confirm the recovery passphrase") else {
            return Ok(None);
        };
        if *confirm != *secret {
            return Err("Recovery passphrases did not match".into());
        }
    }
    Ok(Some(secret))
}
#[cfg(target_os = "macos")]
fn choose_key(export: bool) -> Result<Option<PathBuf>, String> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponseCancel, NSModalResponseOK, NSOpenPanel, NSSavePanel};
    use objc2_foundation::NSString;
    let mtm = MainThreadMarker::new().ok_or("Dialog requires the main thread")?;
    let url = if export {
        let panel = NSSavePanel::savePanel(mtm);
        panel.setTitle(Some(&NSString::from_str("Export encrypted recovery key")));
        panel.setNameFieldStringValue(&NSString::from_str("CodeSwitchOS.codeswitch-key"));
        panel.setCanCreateDirectories(false);
        let result = panel.runModal();
        if result == NSModalResponseCancel {
            return Ok(None);
        }
        if result != NSModalResponseOK {
            return Err("Recovery-key chooser interrupted".into());
        }
        panel.URL()
    } else {
        let panel = NSOpenPanel::openPanel(mtm);
        panel.setTitle(Some(&NSString::from_str("Import encrypted recovery key")));
        panel.setCanChooseFiles(true);
        panel.setCanChooseDirectories(false);
        panel.setAllowsMultipleSelection(false);
        if panel.runModal() != NSModalResponseOK {
            return Ok(None);
        }
        panel.URL()
    };
    let url = url.ok_or("No recovery-key file selected")?;
    if !url.isFileURL() {
        return Err("Choose a local recovery-key file".into());
    }
    Ok(Some(PathBuf::from(
        url.path().ok_or("Invalid selected file")?.to_string(),
    )))
}
#[cfg(target_os = "macos")]
fn choose_backup() -> Result<Option<PathBuf>, String> {
    choose_directory("Choose a backup to authenticate the recovered key")
}
#[cfg(target_os = "macos")]
fn choose_directory(title: &str) -> Result<Option<PathBuf>, String> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponseOK, NSOpenPanel};
    use objc2_foundation::NSString;
    let mtm = MainThreadMarker::new().ok_or("Dialog requires the main thread")?;
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setTitle(Some(&NSString::from_str(title)));
    panel.setCanChooseFiles(false);
    panel.setCanChooseDirectories(true);
    panel.setAllowsMultipleSelection(false);
    if panel.runModal() != NSModalResponseOK {
        return Ok(None);
    }
    let url = panel.URL().ok_or("No folder selected")?;
    if !url.isFileURL() {
        return Err("Choose a local folder".into());
    }
    Ok(Some(PathBuf::from(
        url.path().ok_or("Invalid selected folder")?.to_string(),
    )))
}
#[cfg(not(target_os = "macos"))]
fn secure_passphrase(_: RecoveryOperation) -> Result<Option<Zeroizing<String>>, String> {
    Err("Recovery dialogs require macOS".into())
}
#[cfg(not(target_os = "macos"))]
fn choose_key(_: bool) -> Result<Option<PathBuf>, String> {
    Err("Recovery dialogs require macOS".into())
}
#[cfg(not(target_os = "macos"))]
fn choose_backup() -> Result<Option<PathBuf>, String> {
    Err("Recovery dialogs require macOS".into())
}
#[cfg(not(target_os = "macos"))]
fn choose_directory(_: &str) -> Result<Option<PathBuf>, String> {
    Err("Recovery dialogs require macOS".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};
    #[test]
    fn encrypted_key_file_export_is_exclusive_private_and_does_not_follow_links() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = root.join("recovery.key");
        let bytes = vec![41; 84];
        write_new_key(&path, &bytes).unwrap();
        assert_eq!(read_key(&path).unwrap(), bytes);
        assert_eq!(std::fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert!(write_new_key(&path, &vec![99; 84]).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        symlink(&path, root.join("link")).unwrap();
        assert!(read_key(&root.join("link")).is_err());
        assert!(write_new_key(&root.join("link"), &bytes).is_err());
    }
    #[test]
    fn recovery_import_can_prepare_a_fresh_private_root_without_replacing_existing_data() {
        let temporary = tempfile::tempdir().unwrap();
        let parent = temporary.path().canonicalize().unwrap();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
        let root = parent.join("fresh-application");
        ensure_import_root(&root).unwrap();
        assert_eq!(std::fs::metadata(&root).unwrap().mode() & 0o777, 0o700);
        std::fs::write(root.join("preserve"), b"retained").unwrap();
        ensure_import_root(&root).unwrap();
        assert_eq!(std::fs::read(root.join("preserve")).unwrap(), b"retained");
        let link = parent.join("linked-root");
        symlink(&root, &link).unwrap();
        ensure_import_root(&link).unwrap();
        assert!(OfflineBackupAccess::open_existing_key(
            &link,
            BackupOptions::default(),
            || panic!("link cannot acquire key")
        )
        .is_err());
    }
    #[test]
    fn renderer_requests_cannot_contain_keys_passwords_or_filesystem_destinations() {
        let request = serde_json::json!({"sessionId":Uuid::new_v4(),"requestId":Uuid::new_v4(),"operation":"exportKey"});
        assert!(serde_json::from_value::<RecoveryRequest>(request.clone()).is_ok());
        for key in ["passphrase", "key", "path"] {
            let mut value = request.clone();
            value[key] = serde_json::json!("not allowed");
            assert!(serde_json::from_value::<RecoveryRequest>(value).is_err());
        }
    }
}

fn open_owner(root: &Path) -> Result<OfflineBackupAccess, String> {
    OfflineBackupAccess::open_existing_key(root, BackupOptions::default(), || {
        codeswitch_storage::app_key("dev.codeswitchos.desktop", "database-v1", false)
            .map(Zeroizing::new)
            .map_err(Into::into)
    })
    .map_err(|_| {
        "Close other app instances and unlock the existing application key before recovery".into()
    })
}
fn review_restored(
    app: &tauri::AppHandle,
    root: &Path,
    operation: RecoveryOperation,
    request: Uuid,
) -> Result<Option<String>, String> {
    let initial = root.join("restored-stores");
    let Some(path) = prompt(app, move || {
        choose_at("Choose a restored data generation", &initial, true)
    })?
    else {
        return Ok(None);
    };
    let owner = open_owner(root)?;
    let base = root
        .canonicalize()
        .map_err(|_| "Application folder unavailable")?;
    let id = path
        .file_name()
        .and_then(|v| v.to_str())
        .and_then(|v| Uuid::parse_str(v).ok())
        .ok_or("Choose a restored generation with its original UUID name")?;
    if path != base.join("restored-stores").join(id.to_string()) {
        return Err("Choose a generation inside this application's restored-stores folder".into());
    }
    let generation = owner
        .inspect_restored_generation(id)
        .map_err(|_| "The selected restored generation could not be authenticated")?;
    if operation == RecoveryOperation::TrashRestored {
        if generation.active {
            return Err("The active data generation is always retained".into());
        }
        let message=format!("Move restored generation {id} to the system Trash?\n\n{}\n\nOriginal data and the active generation remain retained. Any unfinished or uncertain work will block this action.",generation.directory.display());
        if prompt(app, move || {
            confirm_native(
                "Move inactive restored data to Trash?",
                &message,
                "Move to Trash",
            )
        })? != Some(true)
        {
            return Ok(None);
        }
        let trash = system_trash(root)?;
        owner.trash_restored_generation(id,request,&trash,|store|codeswitch_orchestrator::project_activity::storage_retention_is_quiescent(&store).map_err(|_|codeswitch_storage::BackupError::InvalidPackage)).map_err(|_|"This generation was retained because its ownership is unfinished, uncertain, active, or changed. Reconcile the original work before trying again.")?;
        return Ok(Some(format!("Inactive restored generation {id} moved to system Trash. Original and active data remain retained.")));
    }
    let mut held = REQUESTS
        .lock()
        .map_err(|_| "Recovery inspection unavailable")?;
    let (_, status) = held
        .get_mut(&request)
        .ok_or("Original inspection request unavailable")?;
    status.inspection = Some(generation);
    Ok(Some("Restored files verified. Browse the recovered folders below; saved execution remains inactive.".into()))
}
fn ensure_import_root(root: &Path) -> Result<(), String> {
    let parent = root
        .parent()
        .ok_or("Application directory unavailable")?
        .canonicalize()
        .map_err(|_| "Application parent directory unavailable")?;
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&parent)
        .map_err(|_| "Application parent directory unavailable")?;
    let meta = directory
        .metadata()
        .map_err(|_| "Application parent directory unavailable")?;
    if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o022 != 0 {
        return Err("Application parent directory is not private to this user".into());
    }
    let leaf = std::ffi::CString::new(
        root.file_name()
            .and_then(|v| v.to_str())
            .ok_or("Invalid application directory")?,
    )
    .map_err(|_| "Invalid application directory")?;
    if unsafe { libc::mkdirat(directory.as_raw_fd(), leaf.as_ptr(), 0o700) } != 0
        && std::io::Error::last_os_error().kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err("Application recovery directory could not be created".into());
    }
    directory
        .sync_all()
        .map_err(|_| "Application recovery directory could not be saved")?;
    let now = std::fs::symlink_metadata(&parent).map_err(|_| "Application parent changed")?;
    if now.dev() != meta.dev() || now.ino() != meta.ino() {
        return Err("Application parent changed".into());
    }
    // OfflineBackupAccess performs the final no-follow/private-root validation.
    Ok(())
}
#[cfg(target_os = "macos")]
fn choose_at(title: &str, initial: &Path, directory: bool) -> Result<Option<PathBuf>, String> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponseOK, NSOpenPanel};
    use objc2_foundation::{NSString, NSURL};
    let mtm = MainThreadMarker::new().ok_or("Dialog requires the main thread")?;
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setTitle(Some(&NSString::from_str(title)));
    panel.setCanChooseFiles(!directory);
    panel.setCanChooseDirectories(directory);
    panel.setAllowsMultipleSelection(false);
    panel.setResolvesAliases(false);
    panel.setDirectoryURL(Some(&NSURL::fileURLWithPath(&NSString::from_str(
        &initial.to_string_lossy(),
    ))));
    if panel.runModal() != NSModalResponseOK {
        return Ok(None);
    }
    let url = panel.URL().ok_or("No file selected")?;
    if !url.isFileURL() {
        return Err("Choose a local path".into());
    }
    Ok(Some(PathBuf::from(
        url.path().ok_or("Invalid selection")?.to_string(),
    )))
}
#[cfg(target_os = "macos")]
fn confirm_native(title: &str, body: &str, action: &str) -> Result<Option<bool>, String> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSAlert;
    use objc2_foundation::NSString;
    let mtm = MainThreadMarker::new().ok_or("Dialog requires the main thread")?;
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(body));
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    alert.addButtonWithTitle(&NSString::from_str(action));
    Ok(Some(alert.runModal() == 1001))
}
#[cfg(target_os = "macos")]
fn system_trash(root: &Path) -> Result<PathBuf, String> {
    use objc2_foundation::{
        NSFileManager, NSSearchPathDirectory, NSSearchPathDomainMask, NSString, NSURL,
    };
    let url = NSURL::fileURLWithPath(&NSString::from_str(&root.to_string_lossy()));
    let trash = NSFileManager::defaultManager()
        .URLForDirectory_inDomain_appropriateForURL_create_error(
            NSSearchPathDirectory::TrashDirectory,
            NSSearchPathDomainMask::UserDomainMask,
            Some(&url),
            true,
        )
        .map_err(|_| "System Trash is unavailable")?;
    PathBuf::from(
        trash
            .path()
            .ok_or("System Trash is unavailable")?
            .to_string(),
    )
    .canonicalize()
    .map_err(|_| "System Trash is unavailable".into())
}
#[cfg(not(target_os = "macos"))]
fn choose_at(_: &str, _: &Path, _: bool) -> Result<Option<PathBuf>, String> {
    Err("Recovery dialogs require macOS".into())
}
#[cfg(not(target_os = "macos"))]
fn confirm_native(_: &str, _: &str, _: &str) -> Result<Option<bool>, String> {
    Err("Recovery dialogs require macOS".into())
}
#[cfg(not(target_os = "macos"))]
fn system_trash(_: &Path) -> Result<PathBuf, String> {
    Err("System Trash requires macOS".into())
}

#[cfg(test)]
#[path = "offline_recovery_tests.rs"]
mod inspection_tests;
