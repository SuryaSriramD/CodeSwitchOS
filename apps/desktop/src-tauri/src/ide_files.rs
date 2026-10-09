//! Descriptor-relative Explorer mutations. No operation overwrites a destination.
use super::*;
use codeswitch_orchestrator::file_operations::{
    FileEntryChange as EntryChangeView, FileEntryOperation as EntryOperation, FileEntryOutcome,
    FileEntryPhase, FileEntryRecovery, FileEntryReply, FileEntryRequest,
};
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EntryChangeRequest {
    #[serde(flatten)]
    pub scope: Scope,
    pub command_id: Uuid,
    pub operation: EntryOperation,
}
#[derive(Serialize)]
#[serde(untagged)]
pub enum EntryChangeResponse {
    Completed(EntryChangeView),
    NotAdmitted {
        status: NonAdmissionStatus,
        request: FileEntryRequest,
        detail: String,
    },
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub enum NonAdmissionStatus {
    NotAdmitted,
}

pub(super) fn entry_version(meta: &libc::stat) -> String {
    version(&format!(
        "{}:{}:{}:{}:{}:{}:{}:{}",
        meta.st_dev,
        meta.st_ino,
        meta.st_mode,
        meta.st_size,
        meta.st_mtime,
        meta.st_mtime_nsec,
        meta.st_ctime,
        meta.st_ctime_nsec
    ))
}
fn metadata(dir: &Directory, name: &CStr) -> Result<libc::stat, String> {
    let mut value = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            dir.0.as_raw_fd(),
            name.as_ptr(),
            value.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(err(std::io::Error::last_os_error()));
    }
    Ok(unsafe { value.assume_init() })
}
fn checked(dir: &Directory, name: &CStr, expected: &str) -> Result<libc::stat, String> {
    let meta = metadata(dir, name)?;
    if ![libc::S_IFREG, libc::S_IFDIR].contains(&(meta.st_mode & libc::S_IFMT)) {
        return Err("Only regular files and folders can be changed.".into());
    }
    if entry_version(&meta) != expected {
        return Err("This entry changed on disk. Refresh the files before trying again.".into());
    }
    Ok(meta)
}
fn rename_exclusive(
    from: &Directory,
    name: &CStr,
    to: &Directory,
    destination: &CStr,
    changed: &mut bool,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let result = unsafe {
        libc::renameatx_np(
            from.0.as_raw_fd(),
            name.as_ptr(),
            to.0.as_raw_fd(),
            destination.as_ptr(),
            libc::RENAME_EXCL,
        )
    };
    #[cfg(not(target_os = "macos"))]
    let result = unsafe {
        libc::renameat2(
            from.0.as_raw_fd(),
            name.as_ptr(),
            to.0.as_raw_fd(),
            destination.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result != 0 {
        return Err(err(std::io::Error::last_os_error()));
    }
    *changed = true;
    from.0.sync_all().map_err(err)?;
    to.0.sync_all().map_err(err)?;
    Ok(())
}
#[cfg(target_os = "macos")]
fn trash_directory(root: &Path) -> Result<Directory, String> {
    use objc2_foundation::{
        NSFileManager, NSSearchPathDirectory, NSSearchPathDomainMask, NSString, NSURL,
    };
    let root_url = NSURL::fileURLWithPath(&NSString::from_str(&root.to_string_lossy()));
    let url = NSFileManager::defaultManager()
        .URLForDirectory_inDomain_appropriateForURL_create_error(
            NSSearchPathDirectory::TrashDirectory,
            NSSearchPathDomainMask::UserDomainMask,
            Some(&root_url),
            true,
        )
        .map_err(err)?;
    let path = url
        .path()
        .ok_or("The system Trash is unavailable for this volume.")?;
    let directory = Directory::root(
        &PathBuf::from(path.to_string())
            .canonicalize()
            .map_err(err)?,
    )?;
    if directory.0.metadata().map_err(err)?.uid() != unsafe { libc::geteuid() } {
        return Err("The system Trash is not owned by your account.".into());
    }
    Ok(directory)
}
#[cfg(not(target_os = "macos"))]
fn trash_directory(_root: &Path) -> Result<Directory, String> {
    Err("System Trash is currently supported on macOS.".into())
}
fn change_inner(
    root: &Path,
    project_id: Uuid,
    command_id: Uuid,
    operation: &EntryOperation,
    trash: impl FnOnce(&Path) -> Result<Directory, String>,
    changed: &mut bool,
) -> Result<EntryChangeView, String> {
    let path = match operation {
        EntryOperation::CreateFile { path }
        | EntryOperation::CreateDirectory { path }
        | EntryOperation::Rename { path, .. }
        | EntryOperation::Trash { path, .. } => path,
    };
    let (dir, name) = parent(root, path)?;
    let mut destination = None;
    match operation {
        EntryOperation::CreateFile { .. } => {
            let file = dir.open(&name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL, 0o644)?;
            *changed = true;
            file.sync_all().map_err(err)?;
            dir.0.sync_all().map_err(err)?;
        }
        EntryOperation::CreateDirectory { .. } => {
            if unsafe { libc::mkdirat(dir.0.as_raw_fd(), name.as_ptr(), 0o755) } != 0 {
                return Err(err(std::io::Error::last_os_error()));
            }
            *changed = true;
            dir.0.sync_all().map_err(err)?;
        }
        EntryOperation::Rename {
            destination: target,
            expected_version,
            ..
        } => {
            checked(&dir, &name, expected_version)?;
            if target == path || target.starts_with(&format!("{path}/")) {
                return Err("Choose a different destination outside this folder.".into());
            }
            let (to, target_name) = parent(root, target)?;
            // Case-only renames are allowed only within the same pinned parent,
            // and only when both names currently refer to the same inode.
            let source = checked(&dir, &name, expected_version)?;
            let same_parent = dir.0.metadata().map_err(err)?.ino()
                == to.0.metadata().map_err(err)?.ino()
                && dir.0.metadata().map_err(err)?.dev() == to.0.metadata().map_err(err)?.dev();
            let case_only = same_parent
                && path.to_lowercase() == target.to_lowercase()
                && metadata(&to, &target_name)
                    .is_ok_and(|m| m.st_dev == source.st_dev && m.st_ino == source.st_ino);
            if case_only {
                if unsafe {
                    libc::renameat(
                        dir.0.as_raw_fd(),
                        name.as_ptr(),
                        to.0.as_raw_fd(),
                        target_name.as_ptr(),
                    )
                } != 0
                {
                    return Err(err(std::io::Error::last_os_error()));
                }
                *changed = true;
                dir.0.sync_all().map_err(err)?;
            } else {
                rename_exclusive(&dir, &name, &to, &target_name, changed)?;
            }
            destination = Some(target.clone());
        }
        EntryOperation::Trash {
            expected_version, ..
        } => {
            let to = trash(root)?;
            checked(&dir, &name, expected_version)?;
            let target = CString::new(format!(
                "{}-{}",
                command_id,
                name.to_string_lossy().chars().take(48).collect::<String>()
            ))
            .map_err(err)?;
            rename_exclusive(&dir, &name, &to, &target, changed)?;
        }
    }
    Ok(EntryChangeView {
        project_id,
        command_id,
        path: path.clone(),
        destination,
    })
}
fn change(
    root: &Path,
    project_id: Uuid,
    command_id: Uuid,
    operation: &EntryOperation,
    trash: impl FnOnce(&Path) -> Result<Directory, String>,
) -> FileEntryOutcome {
    let mut changed = false;
    match change_inner(root, project_id, command_id, operation, trash, &mut changed) {
        Ok(result) => FileEntryOutcome::Completed(result),
        Err(detail) if changed => FileEntryOutcome::Uncertain(detail),
        Err(detail) => FileEntryOutcome::Rejected(detail),
    }
}
fn completed(view: FileEntryRecovery) -> Result<EntryChangeView, String> {
    if view.phase == FileEntryPhase::Completed && !view.write_fence_retained {
        return view
            .result
            .ok_or_else(|| "The saved file result is unavailable.".into());
    }
    Err(view.detail.unwrap_or_else(|| "The original file request needs inspection. Its outcome will not be replayed; the write fence remains retained until native reconciliation.".into()))
}
#[tauri::command]
pub async fn ide_change_entry(
    state: State<'_, DesktopState>,
    request: EntryChangeRequest,
) -> Result<EntryChangeResponse, String> {
    let request = FileEntryRequest {
        project_id: request.scope.expected_project_id,
        original_project_revision: request.scope.expected_project_revision,
        requested_binding: request.scope.working_copy,
        command_id: request.command_id,
        operation: request.operation,
    };
    let admission = workbench::admit(
        &state.native_activity,
        Family::FileEntry,
        request.command_id,
        request.project_id,
        &request,
    )?;
    let runtime = state.startup.runtime()?;
    match admission {
        workbench::Admission::Existing => {
            // Existing means read-only, including lost handoffs before any receipt.
            // Neither a missing original nor a changed payload can invoke `change`.
            tauri::async_runtime::spawn_blocking(move || {
                let backend = Backend::open(&runtime)?;
                existing_entry(&backend, &request)
            })
            .await
            .map_err(|_| "Original file inspection was interrupted".to_string())?
        }
        workbench::Admission::New(pending) => {
            let activity = pending.bind_runtime(&runtime)?;
            tauri::async_runtime::spawn_blocking(move || perform_entry(activity, request))
                .await.map_err(|_| "The file reply was interrupted. Inspect the original request before another change.".to_string())?
        }
    }
}
fn existing_entry(
    backend: &Backend,
    request: &FileEntryRequest,
) -> Result<EntryChangeResponse, String> {
    let view = backend
        .service
        .inspect_file_entry(&backend.session, request.project_id, request.command_id)
        .map_err(err)?
        .ok_or("Original file outcome is unavailable; it will not be replayed")?;
    if serde_json::to_value(&view.request).map_err(err)?
        != serde_json::to_value(request).map_err(err)?
    {
        return Err("File request input differs from the retained original".into());
    }
    completed(view).map(EntryChangeResponse::Completed)
}
/// Issued only after this exact synchronous adapter returned Completed and its
/// original durable result plus released writer were authenticated. No detached
/// callback/worker exists in `change`; this does not settle editor/PTY/Git work.
/// Private fields, no Clone/Serde or constructor outside this native module.
pub(crate) struct NativeFileCompletion {
    _no_git_launches: codeswitch_workspace::source_control::NoGitLaunches,
    original: Uuid,
    resources: Arc<crate::native_activity::resources::Resources>,
}
impl NativeFileCompletion {
    pub(crate) fn matches(
        &self,
        original: Uuid,
        resources: &Arc<crate::native_activity::resources::Resources>,
    ) -> bool {
        self.original == original && Arc::ptr_eq(&self.resources, resources)
    }
}
fn perform_entry(
    activity: workbench::Original,
    request: FileEntryRequest,
) -> Result<EntryChangeResponse, String> {
    let result = observe_entry(&activity, &request);

    match result {
        Ok((response, Some(proof))) => {
            activity.settle_file(proof)?;
            Ok(response)
        }
        Ok((response, None)) => {
            activity.returned()?;
            Ok(response)
        }
        Err(error) => {
            activity.returned()?;
            Err(error)
        }
    }
}

fn observe_entry(
    activity: &workbench::Original,
    request: &FileEntryRequest,
) -> Result<(EntryChangeResponse, Option<NativeFileCompletion>), String> {
    if activity.id() != request.command_id
        || !activity.matches_request(Family::FileEntry, request.project_id, request)?
    {
        return Err("Native file activity no longer matches its exact original input".into());
    }
    // Includes every synchronous working-copy/reservation/readback guard, not
    // just the filesystem callback. Git launch attempts cannot imply settlement.
    let launches = codeswitch_workspace::source_control::GitLaunchObservation::begin();
    let backend = Backend::from_activity(activity.resources())?;
    let mut native_result = None;
    let reply = backend
        .service
        .perform_file_entry_reply(&backend.session, request, |root| {
            let outcome = change(
                root,
                request.project_id,
                request.command_id,
                &request.operation,
                trash_directory,
            );
            if let FileEntryOutcome::Completed(value) = &outcome {
                native_result = Some(value.clone());
            }
            outcome
        })
        .map_err(err)?;
    match reply {
        FileEntryReply::Observed(view) => {
            // Exact original immutable command/inventory and writer-release
            // observation are reauthenticated after this adapter's callback.
            let exact_saved = if native_result.is_some() && view.phase == FileEntryPhase::Completed
            {
                let saved = backend
                    .service
                    .inspect_file_entry(&backend.session, request.project_id, request.command_id)
                    .map_err(err)?
                    .ok_or("Original completed file receipt is unavailable")?;
                serde_json::to_value(&saved).map_err(err)?
                    == serde_json::to_value(&view).map_err(err)?
            } else {
                false
            };
            let proof = if exact_saved
                && view.phase == FileEntryPhase::Completed
                && !view.write_fence_retained
                && view.original_core_matches
                && native_result.is_some()
                && view.result == native_result
                && activity.id() == request.command_id
                && serde_json::to_value(&view.request).map_err(err)?
                    == serde_json::to_value(request).map_err(err)?
            {
                launches
                    .finish()
                    .map(|no_git_launches| NativeFileCompletion {
                        _no_git_launches: no_git_launches,
                        original: request.command_id,
                        resources: Arc::clone(activity.resources()),
                    })
            } else {
                None
            };
            completed(view).map(|result| (EntryChangeResponse::Completed(result), proof))
        }
        FileEntryReply::NotAdmitted { request, detail } => Ok((
            EntryChangeResponse::NotAdmitted {
                status: NonAdmissionStatus::NotAdmitted,
                request,
                detail,
            },
            None,
        )),
    }
}
#[cfg(test)]
#[path = "ide_file_activity_tests.rs"]
mod activity_tests;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EntryInspectionRequest {
    pub project_id: Uuid,
    pub command_id: Uuid,
}
#[tauri::command]
pub async fn ide_inspect_entry_change(
    state: State<'_, DesktopState>,
    request: EntryInspectionRequest,
) -> Result<Option<FileEntryRecovery>, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let backend = Backend::open(&runtime)?;
        backend
            .service
            .inspect_file_entry(&backend.session, request.project_id, request.command_id)
            .map_err(err)
    })
    .await
    .map_err(|_| "File-request inspection was interrupted.".to_string())?
}
#[tauri::command]
pub async fn ide_entry_change_recovery(
    state: State<'_, DesktopState>,
    request: Scope,
) -> Result<Option<FileEntryRecovery>, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let backend = Backend::open(&runtime)?;
        let resolved = backend.resolve(&request)?;
        backend
            .service
            .latest_file_entry(&backend.session, &resolved.binding)
            .map_err(err)
    })
    .await
    .map_err(|_| "File recovery discovery was interrupted.".to_string())?
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn request_wire_accepts_scope_and_rejects_unrecognized_fields() {
        let value = serde_json::json!({"expectedProjectId":Uuid::new_v4(),"expectedProjectRevision":2,"commandId":Uuid::new_v4(),"operation":{"kind":"createFile","path":"new.ts"}});
        assert!(serde_json::from_value::<EntryChangeRequest>(value.clone()).is_ok());
        let mut invalid = value;
        invalid["rootPath"] = serde_json::json!("/unexpected");
        assert!(serde_json::from_value::<EntryChangeRequest>(invalid).is_err());
    }
    #[test]
    fn non_admission_wire_retains_exact_original_request() {
        let request = FileEntryRequest {
            project_id: Uuid::new_v4(),
            original_project_revision: 7,
            requested_binding: None,
            command_id: Uuid::new_v4(),
            operation: EntryOperation::CreateFile {
                path: "../invalid".into(),
            },
        };
        let expected = serde_json::to_value(&request).unwrap();
        let response = serde_json::to_value(EntryChangeResponse::NotAdmitted {
            status: NonAdmissionStatus::NotAdmitted,
            request,
            detail: "Invalid path".into(),
        })
        .unwrap();
        assert_eq!(
            response,
            serde_json::json!({"status":"notAdmitted","request":expected,"detail":"Invalid path"})
        );
    }
    fn request_version(root: &Path, path: &str) -> String {
        let (dir, name) = parent(root, path).unwrap();
        entry_version(&metadata(&dir, &name).unwrap())
    }
    #[test]
    fn creates_moves_and_trashes_without_overwriting_or_following_links() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let id = Uuid::new_v4();
        let run = |operation| {
            change_inner(
                &root,
                id,
                Uuid::new_v4(),
                &operation,
                |_| Directory::root(&root.join("trash")),
                &mut false,
            )
        };
        run(EntryOperation::CreateDirectory { path: "src".into() }).unwrap();
        run(EntryOperation::CreateDirectory {
            path: "trash".into(),
        })
        .unwrap();
        run(EntryOperation::CreateFile {
            path: "src/α.ts".into(),
        })
        .unwrap();
        assert!(run(EntryOperation::CreateFile {
            path: "src/α.ts".into()
        })
        .is_err());
        std::fs::write(root.join("destination"), "keep").unwrap();
        assert!(run(EntryOperation::Rename {
            path: "src/α.ts".into(),
            destination: "destination".into(),
            expected_version: request_version(&root, "src/α.ts")
        })
        .is_err());
        run(EntryOperation::Rename {
            path: "src/α.ts".into(),
            destination: "α.ts".into(),
            expected_version: request_version(&root, "src/α.ts"),
        })
        .unwrap();
        let stale = request_version(&root, "α.ts");
        std::fs::write(root.join("α.ts"), "changed").unwrap();
        assert!(run(EntryOperation::Trash {
            path: "α.ts".into(),
            expected_version: stale
        })
        .is_err());
        run(EntryOperation::Trash {
            path: "α.ts".into(),
            expected_version: request_version(&root, "α.ts"),
        })
        .unwrap();
        assert!(!root.join("α.ts").exists());
        assert_eq!(std::fs::read_dir(root.join("trash")).unwrap().count(), 1);
        assert!(run(EntryOperation::CreateFile {
            path: "../escape".into()
        })
        .is_err());
        std::os::unix::fs::symlink(temp.path(), root.join("link")).unwrap();
        assert!(run(EntryOperation::CreateFile {
            path: "link/escape".into()
        })
        .is_err());
        assert_eq!(
            std::fs::read_to_string(root.join("destination")).unwrap(),
            "keep"
        );
    }
}
