//! Descriptor-relative Explorer mutations. No operation overwrites a destination.
use super::*;
use std::sync::OnceLock;

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum EntryOperation {
    CreateFile {
        path: String,
    },
    CreateDirectory {
        path: String,
    },
    Rename {
        path: String,
        destination: String,
        #[serde(rename = "expectedVersion")]
        expected_version: String,
    },
    Trash {
        path: String,
        #[serde(rename = "expectedVersion")]
        expected_version: String,
    },
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EntryChangeRequest {
    #[serde(flatten)]
    pub scope: Scope,
    pub command_id: Uuid,
    pub operation: EntryOperation,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryChangeView {
    pub project_id: Uuid,
    pub command_id: Uuid,
    pub path: String,
    pub destination: Option<String>,
}
type EntryReceipt = (String, Result<EntryChangeView, String>);
static RECEIPTS: OnceLock<Mutex<BTreeMap<Uuid, EntryReceipt>>> = OnceLock::new();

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
fn change(
    root: &Path,
    project_id: Uuid,
    command_id: Uuid,
    operation: &EntryOperation,
    trash: impl FnOnce(&Path) -> Result<Directory, String>,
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
            file.sync_all().map_err(err)?;
            dir.0.sync_all().map_err(err)?;
        }
        EntryOperation::CreateDirectory { .. } => {
            if unsafe { libc::mkdirat(dir.0.as_raw_fd(), name.as_ptr(), 0o755) } != 0 {
                return Err(err(std::io::Error::last_os_error()));
            }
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
                dir.0.sync_all().map_err(err)?;
            } else {
                rename_exclusive(&dir, &name, &to, &target_name)?;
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
            rename_exclusive(&dir, &name, &to, &target)?;
        }
    }
    Ok(EntryChangeView {
        project_id,
        command_id,
        path: path.clone(),
        destination,
    })
}
#[tauri::command]
pub async fn ide_change_entry(
    state: State<'_, DesktopState>,
    request: EntryChangeRequest,
) -> Result<EntryChangeView, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move||{
        if request.command_id.is_nil(){return Err("Invalid file request identity.".into());}
        let digest=version(&serde_json::to_string(&(request.scope.clone(),&request.operation)).map_err(err)?);
        let mut receipts=RECEIPTS.get_or_init(Default::default).lock().map_err(|_|"File operations are unavailable")?;
        if let Some((prior,result))=receipts.get(&request.command_id){return if prior==&digest{result.clone()}else{Err("File request identity was reused.".into())};}
        if receipts.len()>=4096{return Err("Reopen the app before making more file changes.".into());}
        let backend=Backend::open(&runtime)?;
        let result=backend.write(&request.scope,|root|change(root,request.scope.expected_project_id,request.command_id,&request.operation,trash_directory).map_err(codeswitch_orchestrator::Error::InvalidState));
        receipts.insert(request.command_id,(digest,result.clone())); result
    }).await.map_err(|_|"File operation reply was interrupted. Refresh files and inspect the outcome before another change.".to_string())?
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
            change(&root, id, Uuid::new_v4(), &operation, |_| {
                Directory::root(&root.join("trash"))
            })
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
