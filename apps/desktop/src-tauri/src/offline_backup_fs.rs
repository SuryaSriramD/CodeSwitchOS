//! Native-selected fresh destination. The original parent descriptor survives
//! the confirmation interval; the core receives the actual private directory.
use codeswitch_storage::BackupDestination;
use std::os::{
    fd::{AsRawFd, FromRawFd},
    unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
};
use std::{
    ffi::{CString, OsStr},
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
    sync::Arc,
};

const INVALID: &str =
    "Choose a new folder in a direct, user-owned directory that other users cannot write.";
const CHANGED: &str = "The selected destination changed. Inspect it and choose a new folder.";
const RETAINED: &str = "The new folder may remain, but creation could not be confirmed. Inspect it before choosing another destination.";

pub(super) struct NewDestination {
    parent: File,
    parent_path: PathBuf,
    container_path: PathBuf,
    name: CString,
    used: bool,
    destination: Option<Arc<BackupDestination>>,
}
impl NewDestination {
    pub(super) fn select(path: PathBuf) -> Result<Self, String> {
        if path.to_str().is_none()
            || !path.is_absolute()
            || path.as_os_str().as_bytes().len() > 4000
        {
            return Err(INVALID.into());
        }
        let leaf = path
            .file_name()
            .and_then(OsStr::to_str)
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 200
                    && *s != "."
                    && *s != ".."
                    && !s.contains(['/', '\\'])
                    && !s.chars().any(char::is_control)
            })
            .ok_or(INVALID)?;
        let name = CString::new(leaf).map_err(|_| INVALID)?;
        let parent_path = path.parent().ok_or(INVALID)?.to_path_buf();
        if parent_path.canonicalize().map_err(|_| INVALID)? != parent_path {
            return Err(INVALID.into());
        }
        let parent = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
            .open(&parent_path)
            .map_err(|_| INVALID)?;
        let value = Self {
            parent,
            parent_path,
            container_path: path,
            name,
            used: false,
            destination: None,
        };
        value.verify_parent()?;
        value.absent()?;
        Ok(value)
    }
    fn verify_parent(&self) -> Result<(), String> {
        let original = self.parent.metadata().map_err(|_| CHANGED)?;
        let visible = std::fs::symlink_metadata(&self.parent_path).map_err(|_| CHANGED)?;
        if !original.is_dir()
            || !visible.is_dir()
            || original.uid() != unsafe { libc::geteuid() }
            || visible.uid() != original.uid()
            || original.mode() & 0o022 != 0
            || visible.mode() & 0o022 != 0
            || original.dev() != visible.dev()
            || original.ino() != visible.ino()
            || self.parent_path.canonicalize().map_err(|_| CHANGED)? != self.parent_path
        {
            return Err(CHANGED.into());
        }
        Ok(())
    }
    fn absent(&self) -> Result<(), String> {
        match std::fs::symlink_metadata(&self.container_path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            _ => Err(
                "That destination already exists or cannot be inspected. Choose a new folder name."
                    .into(),
            ),
        }
    }
    pub(super) fn prepare(
        &mut self,
        leaf: &str,
        protected: &[&Path],
    ) -> Result<Arc<BackupDestination>, String> {
        if self.used {
            return Err("This destination belongs to an earlier request. Inspect that original attempt; choose a new destination for new work.".into());
        }
        if protected
            .iter()
            .any(|p| self.container_path.starts_with(p) || p.starts_with(&self.container_path))
        {
            return Err(
                "Choose a destination outside the source and application data directories.".into(),
            );
        }
        self.verify_parent()?;
        self.absent()?;
        self.used = true;
        // SAFETY: a retained directory and validated single basename. Existing
        // entries are never changed, removed, or chmodded.
        if unsafe { libc::mkdirat(self.parent.as_raw_fd(), self.name.as_ptr(), 0o700) } != 0 {
            return Err(RETAINED.into());
        }
        let fd = unsafe {
            libc::openat(
                self.parent.as_raw_fd(),
                self.name.as_ptr(),
                libc::O_RDONLY
                    | libc::O_DIRECTORY
                    | libc::O_NOFOLLOW
                    | libc::O_CLOEXEC
                    | libc::O_NONBLOCK,
            )
        };
        if fd < 0 {
            return Err(RETAINED.into());
        }
        // SAFETY: fd is newly owned and consumed exactly once.
        let directory = unsafe { File::from_raw_fd(fd) };
        directory.sync_all().map_err(|_| RETAINED)?;
        self.parent.sync_all().map_err(|_| RETAINED)?;
        self.verify_parent()?;
        let destination = Arc::new(
            BackupDestination::from_private_directory(directory, &self.container_path, leaf)
                .map_err(|_| RETAINED)?,
        );
        self.destination = Some(Arc::clone(&destination));
        Ok(destination)
    }
    pub(super) fn original(&self) -> Result<Arc<BackupDestination>, String> {
        self.destination.as_ref().map(Arc::clone).ok_or_else(|| "No authenticated original destination is retained. Inspect the selected folder and any original attempt; do not repeat the write.".into())
    }
    pub(super) fn display_name(&self) -> String {
        display_name(&self.container_path)
    }
}
pub(super) fn display_name(path: &Path) -> String {
    let value = path
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("Selected directory");
    let screened = codeswitch_storage::redact_value(&serde_json::Value::String(value.to_owned()));
    let mut result = String::new();
    for c in screened
        .as_str()
        .unwrap_or("Selected directory")
        .chars()
        .filter(|c| !c.is_control())
    {
        if result.len() + c.len_utf8() > 256 {
            break;
        }
        result.push(c);
    }
    if result.trim().is_empty() {
        "Selected directory".into()
    } else {
        result
    }
}

#[cfg(target_os = "macos")]
pub(super) fn choose(kind: super::SelectionKind) -> Result<Option<PathBuf>, String> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponseCancel, NSModalResponseOK, NSOpenPanel, NSSavePanel};
    use objc2_foundation::NSString;
    let mtm = MainThreadMarker::new().ok_or("The chooser must run on the main thread.")?;
    if kind == super::SelectionKind::Destination {
        let panel = NSSavePanel::savePanel(mtm);
        panel.setTitle(Some(&NSString::from_str(
            "Choose a new backup or recovery folder",
        )));
        panel.setMessage(Some(&NSString::from_str("This private folder is created only when you start Backup or Restore. Existing folders are never replaced.")));
        panel.setNameFieldStringValue(&NSString::from_str("CodeSwitchOS data"));
        panel.setCanCreateDirectories(false);
        let response = panel.runModal();
        if response == NSModalResponseCancel {
            return Ok(None);
        }
        if response != NSModalResponseOK {
            return Err("The destination chooser was interrupted.".into());
        }
        let url = panel.URL().ok_or("The chooser returned no destination.")?;
        if !url.isFileURL() {
            return Err("Choose a local destination.".into());
        }
        return Ok(Some(PathBuf::from(
            url.path()
                .ok_or("The chosen destination is unavailable.")?
                .to_string(),
        )));
    }
    let panel = NSOpenPanel::openPanel(mtm);
    let title = if kind == super::SelectionKind::Package {
        "Choose an encrypted backup package"
    } else {
        "Choose the original .attempt folder"
    };
    panel.setTitle(Some(&NSString::from_str(title)));
    panel.setCanChooseDirectories(true);
    panel.setCanChooseFiles(false);
    panel.setAllowsMultipleSelection(false);
    panel.setCanCreateDirectories(false);
    panel.setShowsHiddenFiles(true);
    let response = panel.runModal();
    if response == NSModalResponseCancel {
        return Ok(None);
    }
    if response != NSModalResponseOK {
        return Err("The directory chooser was interrupted.".into());
    }
    let url = panel.URL().ok_or("The chooser returned no directory.")?;
    if !url.isFileURL() {
        return Err("Choose a local directory.".into());
    }
    Ok(Some(PathBuf::from(
        url.path()
            .ok_or("The chosen directory is unavailable.")?
            .to_string(),
    )))
}
#[cfg(not(target_os = "macos"))]
pub(super) fn choose(_kind: super::SelectionKind) -> Result<Option<PathBuf>, String> {
    Err("Offline backup dialogs require macOS.".into())
}
