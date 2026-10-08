//! Private original descriptor mechanics. No truncate, unlink, rename, reopen
//! for writing, restart adoption, or arbitrary basename API exists.
use super::*;
use std::{
    ffi::CString,
    fs::{File, Metadata},
    io::Write,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{FileExt, MetadataExt},
    },
};
fn leaf(id: Uuid) -> CString {
    CString::new(format!("install-{id}.journal-v1")).expect("fixed UUID leaf")
}
fn io_error(_: std::io::Error) -> crate::Error {
    refusal("original external journal I/O is uncertain")
}
fn private(m: &Metadata) -> bool {
    m.is_file()
        && m.nlink() == 1
        && m.uid() == unsafe { libc::geteuid() }
        && m.mode() & 0o7777 == 0o600
}
fn bounded(deadline: Instant) -> Result<()> {
    if Instant::now() >= deadline {
        Err(refusal("original journal deadline expired"))
    } else {
        Ok(())
    }
}
fn visible(directory: &ArtifactStagingDirectory, id: Uuid) -> Result<Option<File>> {
    directory.verify()?;
    let leaf = leaf(id);
    let fd = unsafe {
        libc::openat(
            directory.descriptor().as_raw_fd(),
            leaf.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        let error = std::io::Error::last_os_error();
        return if error.kind() == std::io::ErrorKind::NotFound {
            Ok(None)
        } else {
            Err(io_error(error))
        };
    }
    let file = unsafe { File::from_raw_fd(fd) };
    if !private(&file.metadata().map_err(io_error)?) {
        return Err(refusal("journal file ownership differs"));
    }
    Ok(Some(file))
}
fn stable(before: &Metadata, after: &Metadata) -> bool {
    before.dev() == after.dev()
        && before.ino() == after.ino()
        && before.len() == after.len()
        && before.mtime() == after.mtime()
        && before.mtime_nsec() == after.mtime_nsec()
        && before.ctime() == after.ctime()
        && before.ctime_nsec() == after.ctime_nsec()
        && private(before)
        && private(after)
}
fn read(file: &File, deadline: Instant) -> Result<Vec<u8>> {
    bounded(deadline)?;
    let before = file.metadata().map_err(io_error)?;
    if !private(&before) || before.len() > MAX_JOURNAL as u64 {
        return Err(refusal("journal byte bound or ownership differs"));
    }
    let mut bytes = vec![0; before.len() as usize];
    let mut offset = 0;
    for chunk in bytes.chunks_mut(64 * 1024) {
        bounded(deadline)?;
        file.read_exact_at(chunk, offset).map_err(io_error)?;
        offset += chunk.len() as u64;
    }
    if !stable(&before, &file.metadata().map_err(io_error)?) {
        return Err(refusal("journal changed during bounded observation"));
    }
    bounded(deadline)?;
    Ok(bytes)
}
pub(super) fn exact_bytes(expected: &[u8], observed: &[u8]) -> Result<()> {
    if expected.is_empty() || expected.len() > MAX_JOURNAL || expected != observed {
        return Err(refusal("original pending journal bytes remain uncertain"));
    }
    Ok(())
}
pub(super) struct OriginalFile {
    directory: ArtifactStagingDirectory,
    file: File,
    id: Uuid,
    device: u64,
    inode: u64,
    nonce: Uuid,
}
impl OriginalFile {
    pub(super) fn create(directory: ArtifactStagingDirectory, id: Uuid) -> Result<Self> {
        directory.verify()?;
        let leaf = leaf(id);
        let fd = unsafe {
            libc::openat(
                directory.descriptor().as_raw_fd(),
                leaf.as_ptr(),
                libc::O_RDWR
                    | libc::O_APPEND
                    | libc::O_CREAT
                    | libc::O_EXCL
                    | libc::O_NOFOLLOW
                    | libc::O_CLOEXEC
                    | libc::O_NONBLOCK,
                0o600,
            )
        };
        if fd < 0 {
            return Err(io_error(std::io::Error::last_os_error()));
        }
        let file = unsafe { File::from_raw_fd(fd) };
        let m = file.metadata().map_err(io_error)?;
        let value = Self {
            directory,
            file,
            id,
            device: m.dev(),
            inode: m.ino(),
            nonce: Uuid::new_v4(),
        };
        value.verify()?;
        if m.len() != 0 {
            return Err(refusal("new journal was not empty"));
        }
        value.synchronize()?;
        Ok(value)
    }
    pub(super) fn directory_path(&self) -> &Path {
        &self.directory.observation().path
    }
    pub(super) fn binding(&self, exclusion: InstallExclusionReceipt) -> JournalBinding {
        JournalBinding {
            exclusion,
            directory: self.directory.observation().clone(),
            device: self.device,
            inode: self.inode,
            nonce: self.nonce,
        }
    }
    pub(super) fn verify(&self) -> Result<()> {
        self.directory.verify()?;
        let held = self.file.metadata().map_err(io_error)?;
        let visible = visible(&self.directory, self.id)?
            .ok_or_else(|| refusal("original journal is missing"))?;
        let seen = visible.metadata().map_err(io_error)?;
        if !private(&held)
            || !private(&seen)
            || (held.dev(), held.ino()) != (self.device, self.inode)
            || (seen.dev(), seen.ino()) != (self.device, self.inode)
        {
            return Err(refusal("original journal descriptor identity changed"));
        }
        self.directory.verify()
    }
    fn synchronize(&self) -> Result<()> {
        self.file.sync_all().map_err(io_error)?;
        if unsafe { libc::fsync(self.directory.descriptor().as_raw_fd()) } != 0 {
            return Err(io_error(std::io::Error::last_os_error()));
        }
        self.verify()
    }
    pub(super) fn append_once(
        &mut self,
        previous: &[u8],
        frame: &[u8],
        deadline: Instant,
    ) -> Result<()> {
        bounded(deadline)?;
        self.verify()?;
        if previous
            .len()
            .checked_add(frame.len())
            .is_none_or(|len| len > MAX_JOURNAL)
            || frame.is_empty()
            || read(&self.file, deadline)? != previous
        {
            return Err(refusal("journal no longer has the original append prefix"));
        }
        // Caller marks the attempt before entry. Any error, including a zero
        // byte failure, leaves frozen bytes and forbids another append syscall.
        for chunk in frame.chunks(64 * 1024) {
            bounded(deadline)?;
            self.file.write_all(chunk).map_err(io_error)?;
        }
        self.verify()
    }
    pub(super) fn confirm_exact(&self, expected: &[u8], deadline: Instant) -> Result<()> {
        bounded(deadline)?;
        self.verify()?;
        exact_bytes(expected, &read(&self.file, deadline)?)?;
        self.synchronize()?;
        exact_bytes(expected, &read(&self.file, deadline)?)?;
        self.verify()
    }
}
pub(super) fn inspect(directory: &ArtifactStagingDirectory, id: Uuid) -> Result<Option<Vec<u8>>> {
    let Some(file) = visible(directory, id)? else {
        return Ok(None);
    };
    let before = file.metadata().map_err(io_error)?;
    let bytes = read(&file, Instant::now() + Duration::from_secs(5))?;
    let now =
        visible(directory, id)?.ok_or_else(|| refusal("journal disappeared during inspection"))?;
    if !stable(&before, &now.metadata().map_err(io_error)?) {
        return Err(refusal("journal inspection lost original file identity"));
    }
    directory.verify()?;
    Ok(Some(bytes))
}
