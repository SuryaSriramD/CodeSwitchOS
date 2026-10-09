//! Actual exclusive output descriptors retained by a domain's original owner.
//! Nothing here accepts a serialized destination as permission to replay a write.
use super::*;
use std::os::{
    fd::{AsRawFd, FromRawFd},
    unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
};
use std::{
    ffi::CString,
    fs::{File, Metadata, OpenOptions},
    path::PathBuf,
};

pub(crate) struct RetainedExportFile {
    path: PathBuf,
    parent_path: PathBuf,
    parent: File,
    parent_identity: Metadata,
    name: CString,
    saved_name: String,
    file: Option<File>,
    attempted: bool,
    written: usize,
}
impl RetainedExportFile {
    /// Observe and retain the selected directory only. The exclusive output is
    /// created later, inside the original domain's guarded WriteClaimed callback.
    pub(crate) fn prepare(path: &Path) -> Result<Self, String> {
        if !path.is_absolute() || path.as_os_str().as_bytes().len() > 4096 {
            return Err("Invalid save destination.".into());
        }
        let parent_path = path
            .parent()
            .ok_or("Missing save directory.")?
            .to_path_buf();
        let name = path.file_name().ok_or("Missing save name.")?;
        let saved_name = name
            .to_str()
            .filter(|n| {
                !n.is_empty()
                    && n.len() <= 256
                    && !n.contains(['/', '\\'])
                    && !n.chars().any(char::is_control)
            })
            .ok_or("Invalid save name.")?
            .to_owned();
        let name = CString::new(name.as_bytes()).map_err(|_| "Invalid save name.")?;
        if parent_path
            .canonicalize()
            .map_err(|_| "Save directory unavailable.")?
            != parent_path
        {
            return Err("Choose a direct directory, not an alias.".into());
        }
        let parent = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&parent_path)
            .map_err(|_| "Save directory unavailable.")?;
        let parent_identity = parent
            .metadata()
            .map_err(|_| "Save directory unavailable.")?;
        let visible =
            std::fs::symlink_metadata(&parent_path).map_err(|_| "Save directory unavailable.")?;
        if !visible.is_dir()
            || visible.dev() != parent_identity.dev()
            || visible.ino() != parent_identity.ino()
        {
            return Err("Save directory changed.".into());
        }
        Ok(Self {
            path: path.into(),
            parent_path,
            parent,
            parent_identity,
            name,
            saved_name,
            file: None,
            attempted: false,
            written: 0,
        })
    }
    pub(crate) fn file_name(&self) -> &str {
        &self.saved_name
    }
    pub(crate) fn written_bytes(&self) -> usize {
        self.written
    }
    /// One attempt, including failure before create. The owner keeps both FDs
    /// and any partial file after error/panic. No unlink, truncate or retry path.
    pub(crate) fn write(&mut self, content: &str, content_hash: &str) -> Result<(), String> {
        if self.attempted {
            return Err("This original file write was already attempted.".into());
        }
        self.attempted = true;
        if content.is_empty()
            || content.len() > 24 * 1024 * 1024
            || content_hash != format!("{:x}", Sha256::digest(content.as_bytes()))
        {
            return Err("Invalid authenticated export bytes.".into());
        }
        self.verify_parent()?;
        // SAFETY: original held directory FD and validated single basename.
        let fd = unsafe {
            libc::openat(
                self.parent.as_raw_fd(),
                self.name.as_ptr(),
                libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            return Err(
                "The exclusive output could not be created; existing files were not overwritten."
                    .into(),
            );
        }
        // Install custody before any write, verification or callback can fail.
        self.file = Some(unsafe { File::from_raw_fd(fd) });
        let file = self
            .file
            .as_mut()
            .ok_or("Missing original output descriptor.")?;
        match write_bytes(file, content.as_bytes()) {
            Ok(n) => self.written = n,
            Err((n, _)) => {
                self.written = n;
                return Err("A partial output was retained.".into());
            }
        }
        #[cfg(test)]
        if FAIL_AFTER_WRITE.replace(false) {
            return Err("synthetic output verification failure".into());
        }
        file.sync_all()
            .map_err(|_| "Output durability is unknown; the original file remains.")?;
        verify_written(file, content, content_hash)?;
        let original = file
            .metadata()
            .map_err(|_| "Output identity unavailable.")?;
        self.verify_parent()?;
        let visible = std::fs::symlink_metadata(&self.path).map_err(|_| "Output path changed.")?;
        if !visible.is_file()
            || visible.dev() != original.dev()
            || visible.ino() != original.ino()
            || original.nlink() != 1
            || original.len() != content.len() as u64
        {
            return Err("Output identity changed; original file retained.".into());
        }
        self.parent
            .sync_all()
            .map_err(|_| "Output directory durability is unknown.")?;
        Ok(())
    }
    fn verify_parent(&self) -> Result<(), String> {
        let held = self
            .parent
            .metadata()
            .map_err(|_| "Output directory unavailable.")?;
        let visible = std::fs::symlink_metadata(&self.parent_path)
            .map_err(|_| "Output directory changed.")?;
        if !visible.is_dir()
            || held.dev() != self.parent_identity.dev()
            || held.ino() != self.parent_identity.ino()
            || visible.dev() != held.dev()
            || visible.ino() != held.ino()
        {
            return Err("Output directory changed.".into());
        }
        Ok(())
    }
}

#[cfg(test)]
thread_local! { static FAIL_AFTER_WRITE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
#[cfg(test)]
impl RetainedExportFile {
    pub(crate) fn fail_after_write() {
        FAIL_AFTER_WRITE.set(true);
    }
}
