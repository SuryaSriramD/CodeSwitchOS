//! Original descriptor mechanics from native_export_save/backup: exclusive
//! openat, private ownership, identity checks, bounded readback and fsync. Drop
//! only closes descriptors; partial artifacts are never adopted or removed.
use super::{persist, refusal};
use crate::Result;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    fs::{File, Metadata},
    io::{Read, Seek, SeekFrom, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{FileExt, MetadataExt},
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};
use uuid::Uuid;

pub(super) const CHUNK_BYTES: usize = 64 * 1024;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StagingDirectoryObservation {
    pub path: PathBuf,
    pub device: u64,
    pub inode: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StagedFileObservation {
    pub device: u64,
    pub inode: u64,
    pub bytes: u64,
}
/// The native caller supplies an already selected private directory descriptor.
/// This constructor does not create any directory or write any bytes.
pub struct ArtifactStagingDirectory {
    directory: File,
    observation: StagingDirectoryObservation,
}
impl ArtifactStagingDirectory {
    pub(super) fn retained_clone(&self) -> Result<Self> {
        self.verify()?;
        let copy = Self {
            directory: self.directory.try_clone().map_err(persist)?,
            observation: self.observation.clone(),
        };
        copy.verify()?;
        Ok(copy)
    }
    pub(super) fn descriptor(&self) -> std::os::fd::BorrowedFd<'_> {
        use std::os::fd::AsFd;
        self.directory.as_fd()
    }
    pub(super) fn metadata(&self) -> Result<Metadata> {
        self.verify()?;
        self.directory.metadata().map_err(persist)
    }
    pub fn from_private_directory(path: &Path, directory: File) -> Result<Self> {
        if !path.is_absolute() || path.as_os_str().len() > 4096 {
            return Err(refusal("artifact staging directory is invalid"));
        }
        let metadata = directory.metadata().map_err(persist)?;
        let value = Self {
            directory,
            observation: StagingDirectoryObservation {
                path: path.to_owned(),
                device: metadata.dev(),
                inode: metadata.ino(),
            },
        };
        value.verify()?;
        Ok(value)
    }
    pub fn observation(&self) -> &StagingDirectoryObservation {
        &self.observation
    }
    pub(super) fn verify(&self) -> Result<()> {
        let held = self.directory.metadata().map_err(persist)?;
        let visible = std::fs::symlink_metadata(&self.observation.path).map_err(persist)?;
        if std::fs::canonicalize(&self.observation.path).map_err(persist)? != self.observation.path
            || !private(&held, true)
            || !private(&visible, true)
            || held.dev() != self.observation.device
            || held.ino() != self.observation.inode
            || visible.dev() != held.dev()
            || visible.ino() != held.ino()
        {
            return Err(refusal("original private staging directory changed"));
        }
        Ok(())
    }
    pub(super) fn create(
        &self,
        id: Uuid,
        deadline: Instant,
        stop: &AtomicBool,
        authorize: impl FnOnce() -> Result<()>,
    ) -> Result<ArtifactFile> {
        self.verify()?;
        authorize()?;
        within(deadline, stop)?;
        let leaf = CString::new(leaf(id)).expect("fixed UUID basename");
        // SAFETY: original held directory, fixed basename, new owned FD.
        let fd = unsafe {
            libc::openat(
                self.directory.as_raw_fd(),
                leaf.as_ptr(),
                libc::O_RDWR
                    | libc::O_CREAT
                    | libc::O_EXCL
                    | libc::O_NOFOLLOW
                    | libc::O_CLOEXEC
                    | libc::O_NONBLOCK,
                0o600,
            )
        };
        if fd < 0 {
            return Err(persist(std::io::Error::last_os_error()));
        }
        let file = unsafe { File::from_raw_fd(fd) };
        let held = file.metadata().map_err(persist)?;
        let value = ArtifactFile {
            file,
            id,
            device: held.dev(),
            inode: held.ino(),
        };
        value.verify(self)?;
        self.directory.sync_all().map_err(persist)?;
        Ok(value)
    }
}
pub(super) fn leaf(id: Uuid) -> String {
    format!("release-{id}.staged")
}
fn private(metadata: &Metadata, directory: bool) -> bool {
    // SAFETY: geteuid has no arguments and no side effects.
    metadata.uid() == unsafe { libc::geteuid() }
        && if directory {
            metadata.is_dir() && metadata.mode() & 0o777 == 0o700
        } else {
            metadata.is_file() && metadata.mode() & 0o777 == 0o600 && metadata.nlink() == 1
        }
}
fn within(deadline: Instant, stop: &AtomicBool) -> Result<()> {
    if Instant::now() >= deadline || stop.load(Ordering::Acquire) {
        return Err(refusal("original staging deadline expired"));
    }
    Ok(())
}
pub(super) struct ArtifactFile {
    file: File,
    id: Uuid,
    device: u64,
    inode: u64,
}
impl ArtifactFile {
    /// Read-only bounded rehash on the original FD. Positional reads preserve
    /// the original transfer cursor; no synchronization/write or adoption occurs.
    pub(super) fn revalidate(
        &self,
        directory: &ArtifactStagingDirectory,
        expected: &StagedFileObservation,
        digest: &str,
        mut authorize: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        authorize()?;
        let before = self.verify(directory)?;
        if expected.device != self.device
            || expected.inode != self.inode
            || expected.bytes != before.len()
        {
            return Err(refusal("original verified artifact identity differs"));
        }
        let mut hash = Sha256::new();
        let mut offset = 0;
        let mut chunk = [0; CHUNK_BYTES];
        while offset < expected.bytes {
            authorize()?;
            let count = (expected.bytes - offset).min(CHUNK_BYTES as u64) as usize;
            self.file
                .read_exact_at(&mut chunk[..count], offset)
                .map_err(persist)?;
            hash.update(&chunk[..count]);
            offset += count as u64;
        }
        self.unchanged(directory, &before)?;
        authorize()?;
        if format!("{:x}", hash.finalize()) != digest {
            return Err(refusal("original verified artifact digest changed"));
        }
        Ok(())
    }
    pub(super) fn verified_reader(
        &mut self,
        directory: &ArtifactStagingDirectory,
        expected: &StagedFileObservation,
    ) -> Result<(File, Metadata)> {
        let metadata = self.verify(directory)?;
        if expected.device != self.device
            || expected.inode != self.inode
            || expected.bytes != metadata.len()
        {
            return Err(refusal("original verified artifact identity differs"));
        }
        self.file.seek(SeekFrom::Start(0)).map_err(persist)?;
        Ok((self.file.try_clone().map_err(persist)?, metadata))
    }
    pub(super) fn unchanged(
        &self,
        directory: &ArtifactStagingDirectory,
        before: &Metadata,
    ) -> Result<()> {
        let after = self.verify(directory)?;
        if before.len() != after.len()
            || before.mtime() != after.mtime()
            || before.mtime_nsec() != after.mtime_nsec()
            || before.ctime() != after.ctime()
            || before.ctime_nsec() != after.ctime_nsec()
        {
            return Err(refusal(
                "original artifact changed during bundle preparation",
            ));
        }
        Ok(())
    }
    fn verify(&self, directory: &ArtifactStagingDirectory) -> Result<Metadata> {
        directory.verify()?;
        let held = self.file.metadata().map_err(persist)?;
        let visible = std::fs::symlink_metadata(directory.observation.path.join(leaf(self.id)))
            .map_err(persist)?;
        if !private(&held, false)
            || !private(&visible, false)
            || held.dev() != self.device
            || held.ino() != self.inode
            || visible.dev() != held.dev()
            || visible.ino() != held.ino()
        {
            return Err(refusal("original staged artifact identity changed"));
        }
        Ok(held)
    }
    pub(super) fn write(
        &mut self,
        directory: &ArtifactStagingDirectory,
        bytes: &[u8],
        expected_offset: u64,
        deadline: Instant,
        stop: &AtomicBool,
        mut authorize: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        within(deadline, stop)?;
        if self.verify(directory)?.len() != expected_offset
            || self.file.stream_position().map_err(persist)? != expected_offset
        {
            return Err(refusal("staged artifact offset changed"));
        }
        let mut remaining = bytes;
        #[cfg(test)]
        if FAULT.get() == 1 {
            FAULT.set(0);
            self.file.write_all(&bytes[..1]).map_err(persist)?;
            return Err(persist("synthetic disk-full after partial write"));
        }
        while !remaining.is_empty() {
            within(deadline, stop)?;
            authorize()?;
            within(deadline, stop)?;
            match self.file.write(remaining) {
                Ok(0) => {
                    return Err(refusal(
                        "artifact write stopped before completing the chunk",
                    ))
                }
                Ok(count) => remaining = &remaining[count..],
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => return Err(persist(error)),
            }
        }
        if self.verify(directory)?.len() != expected_offset + bytes.len() as u64 {
            return Err(refusal("staged artifact changed during the chunk write"));
        }
        Ok(())
    }
    pub(super) fn finish(
        &mut self,
        directory: &ArtifactStagingDirectory,
        expected_bytes: u64,
        deadline: Instant,
        stop: &AtomicBool,
        mut authorize: impl FnMut() -> Result<()>,
    ) -> Result<(StagedFileObservation, String)> {
        within(deadline, stop)?;
        authorize()?;
        self.file.sync_all().map_err(persist)?;
        #[cfg(test)]
        if FAULT.get() == 2 {
            FAULT.set(0);
            return Err(persist("synthetic lost synchronization outcome"));
        }
        let before = self.verify(directory)?;
        if before.len() != expected_bytes {
            return Err(refusal("staged artifact size is incomplete"));
        }
        authorize()?;
        self.file.seek(SeekFrom::Start(0)).map_err(persist)?;
        let mut hash = Sha256::new();
        let mut bytes = 0u64;
        let mut chunk = [0; CHUNK_BYTES];
        loop {
            within(deadline, stop)?;
            authorize()?;
            let count = match self.file.read(&mut chunk) {
                Ok(count) => count,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(persist(error)),
            };
            if count == 0 {
                break;
            }
            bytes = bytes
                .checked_add(count as u64)
                .ok_or_else(|| refusal("artifact size overflow"))?;
            if bytes > expected_bytes {
                return Err(refusal("artifact exceeds the signed byte count"));
            }
            hash.update(&chunk[..count]);
        }
        let after = self.verify(directory)?;
        if bytes != expected_bytes
            || before.len() != after.len()
            || before.mtime() != after.mtime()
            || before.mtime_nsec() != after.mtime_nsec()
            || before.ctime() != after.ctime()
            || before.ctime_nsec() != after.ctime_nsec()
        {
            return Err(refusal(
                "artifact changed during original-descriptor verification",
            ));
        }
        authorize()?;
        directory.directory.sync_all().map_err(persist)?;
        within(deadline, stop)?;
        self.verify(directory)?;
        Ok((
            StagedFileObservation {
                device: self.device,
                inode: self.inode,
                bytes,
            },
            format!("{:x}", hash.finalize()),
        ))
    }
}
#[cfg(test)]
thread_local! { pub(super) static FAULT: std::cell::Cell<u8> = const { std::cell::Cell::new(0) }; }
