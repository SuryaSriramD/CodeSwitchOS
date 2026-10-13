//! Shared mechanics only: explicit main-thread chooser and original-FD exclusive save.
//! Each domain supplies already authenticated bytes and retains its own provenance.
use sha2::{Digest, Sha256};
use std::{
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
};
pub(crate) fn write_bytes(
    writer: &mut impl Write,
    bytes: &[u8],
) -> Result<usize, (usize, io::Error)> {
    let mut written = 0;
    while written < bytes.len() {
        match writer.write(&bytes[written..]) {
            Ok(0) => {
                return Err((
                    written,
                    io::Error::new(io::ErrorKind::WriteZero, "export write stopped"),
                ))
            }
            Ok(n) => written += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err((written, e)),
        }
    }
    Ok(written)
}
#[cfg(unix)]
pub(crate) fn write_new_file(
    path: &Path,
    content: &str,
    content_hash: &str,
) -> Result<String, String> {
    use std::{
        ffi::CString,
        fs::{File, OpenOptions},
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::{
                ffi::OsStrExt,
                fs::{MetadataExt, OpenOptionsExt},
            },
        },
    };
    if content.is_empty()
        || content.len() > 24 * 1024 * 1024
        || content_hash != format!("{:x}", Sha256::digest(content.as_bytes()))
    {
        return Err("The authenticated export bytes are invalid. Nothing was saved.".into());
    }
    if !path.is_absolute() || path.as_os_str().as_bytes().len() > 4096 {
        return Err("The selected save destination is invalid. Nothing was saved.".into());
    }
    let parent_path = path
        .parent()
        .ok_or("The selected destination has no parent directory.")?;
    let name = path
        .file_name()
        .ok_or("Choose a new file name for the export.")?;
    let saved_name = name
        .to_str()
        .filter(|name| {
            !name.is_empty()
                && name.len() <= 256
                && !name.contains(['/', '\\'])
                && !name.chars().any(char::is_control)
        })
        .ok_or("The chosen file name cannot be represented safely. Nothing was saved.")?
        .to_owned();
    let name = CString::new(name.as_bytes()).map_err(|_| "The selected file name is invalid.")?;
    let canonical = parent_path
        .canonicalize()
        .map_err(|_| "The chosen output directory is unavailable. Nothing was saved.")?;
    if canonical != parent_path {
        return Err(
            "Choose a destination in a direct directory, not a directory alias. Nothing was saved."
                .into(),
        );
    }
    let parent = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(parent_path)
        .map_err(|_| "The chosen output directory is unavailable. Nothing was saved.")?;
    let before = parent
        .metadata()
        .map_err(|_| "The output directory could not be verified.")?;
    let visible = std::fs::symlink_metadata(parent_path)
        .map_err(|_| "The output directory changed. Nothing was saved.")?;
    if !visible.is_dir() || visible.dev() != before.dev() || visible.ino() != before.ino() {
        return Err("The output directory changed. Nothing was saved.".into());
    }
    // SAFETY: held parent descriptor and a single non-NUL basename. O_EXCL plus
    // O_NOFOLLOW prevents replacement/truncation or following an existing link.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )
    };
    if fd < 0 {
        let error = io::Error::last_os_error();
        return Err(if error.kind()==io::ErrorKind::AlreadyExists {"That file already exists. Choose a new output name; existing files are not overwritten."}else{"The new output file could not be created. Nothing was saved."}.into());
    }
    // SAFETY: openat returned a new owned descriptor, consumed exactly once.
    let mut file = unsafe { File::from_raw_fd(fd) };
    let written=write_bytes(&mut file,content.as_bytes()).map_err(|(count,_)|format!("Export stopped after {count} bytes. A partial file remains at the chosen destination; it was not removed. Choose a new name if you explicitly save again."))?;
    file.sync_all().map_err(|_|format!("All {written} bytes were written, but durable save could not be confirmed. The chosen file remains; do not assume it is complete."))?;
    verify_written(&mut file, content, content_hash)?;
    let after=std::fs::symlink_metadata(parent_path).map_err(|_|"The output directory changed after writing. A file remains under the originally chosen directory, but its current path is uncertain.")?;
    if !after.is_dir() || after.dev() != before.dev() || after.ino() != before.ino() {
        return Err("The output directory changed after writing. A file remains under the original directory, but its current path is uncertain.".into());
    }
    let current = std::fs::symlink_metadata(path).map_err(|_| {
        "Export bytes were written, but the chosen file is no longer present at that path."
    })?;
    let original = file
        .metadata()
        .map_err(|_| "Export bytes were written, but final file identity is unavailable.")?;
    if !current.is_file()
        || current.dev() != original.dev()
        || current.ino() != original.ino()
        || original.nlink() != 1
        || original.len() != content.len() as u64
    {
        return Err("Export bytes were written, but the chosen file changed before verification. The file was retained.".into());
    }
    parent.sync_all().map_err(|_|"Export bytes were written, but the directory save could not be confirmed. The file was retained.".to_string())?;
    Ok(saved_name)
}
#[cfg(unix)]
pub(crate) fn verify_written(
    file: &mut std::fs::File,
    content: &str,
    content_hash: &str,
) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let fail="Export bytes were written, but exact content verification failed. The chosen file remains; do not treat it as a verified export.";
    let before = file.metadata().map_err(|_| fail)?;
    if before.len() != content.len() as u64 || before.nlink() != 1 {
        return Err(fail.into());
    }
    file.seek(SeekFrom::Start(0)).map_err(|_| fail)?;
    let mut hasher = Sha256::new();
    let mut total = 0usize;
    let mut chunk = [0u8; 16384];
    loop {
        let count = file.read(&mut chunk).map_err(|_| fail)?;
        if count == 0 {
            break;
        }
        total = total.checked_add(count).ok_or(fail)?;
        if total > content.len() {
            return Err(fail.into());
        }
        hasher.update(&chunk[..count]);
    }
    let after = file.metadata().map_err(|_| fail)?;
    if total != content.len()
        || format!("{:x}", hasher.finalize()) != content_hash
        || before.dev() != after.dev()
        || before.ino() != after.ino()
        || before.len() != after.len()
        || before.mtime() != after.mtime()
        || before.mtime_nsec() != after.mtime_nsec()
        || before.ctime() != after.ctime()
        || before.ctime_nsec() != after.ctime_nsec()
        || after.nlink() != 1
    {
        return Err(fail.into());
    }
    Ok(())
}
#[cfg(target_os = "macos")]
fn choose_destination(title: &str, name: &str) -> Result<Option<std::path::PathBuf>, String> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponseCancel, NSModalResponseOK, NSSavePanel};
    use objc2_foundation::NSString;
    let mtm = MainThreadMarker::new().ok_or("The save dialog must run on the main thread.")?;
    let panel = NSSavePanel::savePanel(mtm);
    panel.setTitle(Some(&NSString::from_str(title)));
    panel.setMessage(Some(&NSString::from_str(
        "Choose a new file. CodeSwitchOS does not overwrite existing files.",
    )));
    panel.setNameFieldStringValue(&NSString::from_str(name));
    panel.setCanCreateDirectories(false);
    panel.setExtensionHidden(false);
    let response = panel.runModal();
    if response == NSModalResponseCancel {
        return Ok(None);
    }
    if response != NSModalResponseOK {
        return Err("The save dialog could not finish. Nothing was saved.".into());
    }
    let url = panel
        .URL()
        .ok_or("The save dialog returned no destination.")?;
    if !url.isFileURL() {
        return Err("The chosen destination is not a local file.".into());
    }
    let path = url
        .path()
        .ok_or("The chosen local destination is unavailable.")?;
    Ok(Some(std::path::PathBuf::from(path.to_string())))
}

/// Preserve the existing chooser and writer for callers with no additional
/// native source owner. Domain callers can retain their exact owner in the
/// one-use writer callback below without deriving access from a rendered DTO.
pub(crate) async fn save_bytes<T: Send + 'static>(
    app: tauri::AppHandle,
    title: &'static str,
    name: String,
    content: String,
    content_hash: String,
    permit: T,
) -> Result<Option<String>, String> {
    save_with_writer(app, title, name, permit, move |path| {
        write_new_file(path, &content, &content_hash)
    })
    .await
}
#[cfg(target_os = "macos")]
pub(crate) async fn save_with_writer<T, F>(
    app: tauri::AppHandle,
    title: &'static str,
    name: String,
    permit: T,
    writer: F,
) -> Result<Option<String>, String>
where
    T: Send + 'static,
    F: FnOnce(&std::path::Path) -> Result<String, String> + Send + 'static,
{
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        let _ = sender.send(choose_destination(title, &name));
    })
    .map_err(|_| "The native save dialog could not be opened.")?;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        let destination = receiver
            .recv()
            .map_err(|_| "The save dialog was interrupted. Nothing was saved.")??;
        destination.map(|path| writer(&path)).transpose()
    })
    .await
    .map_err(|_| {
        "The export save was interrupted. Inspect the chosen destination before saving again."
            .to_string()
    })?
}
#[cfg(not(target_os = "macos"))]
pub(crate) async fn save_with_writer<T, F>(
    _app: tauri::AppHandle,
    _title: &'static str,
    _name: String,
    _permit: T,
    _writer: F,
) -> Result<Option<String>, String>
where
    T: Send + 'static,
    F: FnOnce(&std::path::Path) -> Result<String, String> + Send + 'static,
{
    Err("Native export saving currently requires macOS.".into())
}

#[cfg(unix)]
#[path = "native_export_retained_file.rs"]
mod retained;
#[cfg(unix)]
pub(crate) use retained::RetainedExportFile;

/// The actual Skills worker already has a retained JoinHandle before this
/// callback queues a native chooser. Its receiver and original permit remain
/// on that worker even if the IPC receiver disappears.
#[cfg(target_os = "macos")]
pub(crate) fn choose_skill_destination(
    app: tauri::AppHandle,
) -> Result<Option<std::path::PathBuf>, String> {
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        let _ = sender.send(choose_destination(
            "Save complete skill bundle",
            "skill.codeswitchos.json",
        ));
    })
    .map_err(|_| "The original save dialog could not be opened.")?;
    // The managed application owns the activity ledger. Do not keep that
    // backlink on the retained worker while the main-thread dialog is open.
    drop(app);
    receiver
        .recv()
        .unwrap_or_else(|_| Err("The original save dialog was interrupted.".into()))
}
#[cfg(not(target_os = "macos"))]
pub(crate) fn choose_skill_destination(
    _app: tauri::AppHandle,
) -> Result<Option<std::path::PathBuf>, String> {
    Err("Native save is unavailable on this platform.".into())
}

/// The fixed support worker retains its native handle before this one chooser.
#[cfg(target_os = "macos")]
pub(crate) fn choose_support_destination(
    app: tauri::AppHandle,
    report_id: uuid::Uuid,
) -> Result<Option<std::path::PathBuf>, String> {
    if report_id.is_nil() {
        return Err("Original support report is unavailable.".into());
    }
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        let _ = sender.send(choose_destination(
            "Save support report",
            &format!("codeswitch-support-{report_id}.json"),
        ));
    })
    .map_err(|_| "The original support dialog could not be opened.")?;
    drop(app);
    receiver
        .recv()
        .unwrap_or_else(|_| Err("The original support dialog was interrupted.".into()))
}
#[cfg(not(target_os = "macos"))]
pub(crate) fn choose_support_destination(
    _app: tauri::AppHandle,
    _report_id: uuid::Uuid,
) -> Result<Option<std::path::PathBuf>, String> {
    Err("Native support saving currently requires macOS.".into())
}
