//! Exclusive original tree; no pathname adoption or archive-library unpack.
use super::{
    bundle::EffectGate, bundle_policy as policy, persist, refusal, ArtifactStagingDirectory,
};
use crate::Result;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{CStr, CString},
    fs::{File, Metadata},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::MetadataExt,
    },
    path::PathBuf,
};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreparedTreeObservation {
    pub device: u64,
    pub inode: u64,
    pub entries: u64,
    pub bytes: u64,
    pub inventory_sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct Stamp {
    device: u64,
    inode: u64,
    mode: u32,
    bytes: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}
impl Stamp {
    fn of(m: &Metadata) -> Self {
        Self {
            device: m.dev(),
            inode: m.ino(),
            mode: m.mode(),
            bytes: m.len(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        }
    }
}
#[derive(Serialize)]
struct Item {
    stamp: Stamp,
    directory: bool,
    hash: Option<String>,
}
pub(super) struct PreparedTree {
    root: File,
    path: PathBuf,
    identity: (u64, u64),
    items: BTreeMap<String, Item>,
    aliases: BTreeSet<String>,
    bytes: u64,
    path_bytes: usize,
    partial: Option<File>,
    root_stamp: Option<Stamp>,
    parent_stamp: Option<Stamp>,
}
fn name(value: &str) -> Result<CString> {
    CString::new(value).map_err(|_| refusal("release tree path is invalid"))
}
fn owned(m: &Metadata, directory: bool) -> bool {
    m.uid() == unsafe { libc::geteuid() }
        && if directory {
            m.is_dir() && m.mode() & 0o7777 == 0o700
        } else {
            m.is_file() && m.nlink() == 1 && matches!(m.mode() & 0o7777, 0o600 | 0o700)
        }
}
fn open_directory(parent: &File, leaf: &str) -> Result<File> {
    let leaf = name(leaf)?;
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            leaf.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(refusal("original release directory could not be opened"));
    }
    let file = unsafe { File::from_raw_fd(fd) };
    if !owned(&file.metadata().map_err(persist)?, true) {
        return Err(refusal("original release directory ownership changed"));
    }
    Ok(file)
}
pub(super) fn leaf(id: Uuid) -> String {
    format!("release-{id}.prepared")
}
impl PreparedTree {
    pub fn create(parent: &ArtifactStagingDirectory, id: Uuid) -> Result<Self> {
        parent.verify()?;
        let leaf = name(&leaf(id))?;
        if unsafe { libc::mkdirat(parent.descriptor().as_raw_fd(), leaf.as_ptr(), 0o700) } != 0 {
            return Err(refusal(
                "exclusive release preparation directory is unavailable",
            ));
        }
        let fd = unsafe {
            libc::openat(
                parent.descriptor().as_raw_fd(),
                leaf.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(refusal(
                "original new release directory could not be retained",
            ));
        }
        let root = unsafe { File::from_raw_fd(fd) };
        let m = root.metadata().map_err(persist)?;
        if !owned(&m, true) {
            return Err(refusal("new release directory ownership is invalid"));
        }
        root.sync_all().map_err(persist)?;
        if unsafe { libc::fsync(parent.descriptor().as_raw_fd()) } != 0 {
            return Err(refusal(
                "original preparation parent synchronization is uncertain",
            ));
        }
        let this = Self {
            root,
            path: parent.observation().path.join(self::leaf(id)),
            identity: (m.dev(), m.ino()),
            items: BTreeMap::new(),
            aliases: BTreeSet::new(),
            bytes: 0,
            path_bytes: 0,
            partial: None,
            root_stamp: None,
            parent_stamp: None,
        };
        this.verify_root(parent)?;
        Ok(this)
    }
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }
    pub fn verification_directory(&self) -> Result<File> {
        self.root.try_clone().map_err(persist)
    }
    pub fn verify_root(&self, parent: &ArtifactStagingDirectory) -> Result<()> {
        parent.verify()?;
        let held = self.root.metadata().map_err(persist)?;
        let visible = std::fs::symlink_metadata(&self.path).map_err(persist)?;
        if !owned(&held, true)
            || !owned(&visible, true)
            || (held.dev(), held.ino()) != self.identity
            || (visible.dev(), visible.ino()) != self.identity
            || self
                .root_stamp
                .as_ref()
                .is_some_and(|stamp| *stamp != Stamp::of(&held))
            || self.parent_stamp.as_ref().is_some_and(|stamp| {
                parent
                    .metadata()
                    .map(|m| Stamp::of(&m) != *stamp)
                    .unwrap_or(true)
            })
        {
            return Err(refusal("original prepared tree changed"));
        }
        Ok(())
    }
    fn parent(&self, path: &str) -> Result<(File, String)> {
        let mut parts: Vec<_> = path.split('/').collect();
        let leaf = parts
            .pop()
            .ok_or_else(|| refusal("release tree path is invalid"))?
            .to_owned();
        let mut directory = self.root.try_clone().map_err(persist)?;
        let mut prefix = String::new();
        for part in parts {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            let expected = self
                .items
                .get(&prefix)
                .filter(|item| item.directory)
                .ok_or_else(|| refusal("release directories must precede their children"))?;
            directory = open_directory(&directory, part)?;
            let m = directory.metadata().map_err(persist)?;
            if (m.dev(), m.ino()) != (expected.stamp.device, expected.stamp.inode) {
                return Err(refusal("original release ancestor changed"));
            }
        }
        Ok((directory, leaf))
    }
    pub fn add(
        &mut self,
        path: &str,
        directory: bool,
        executable: bool,
        size: u64,
        input: &mut impl Read,
        gate: &impl EffectGate,
    ) -> Result<()> {
        gate.check()?;
        if self.root_stamp.is_some()
            || self.items.len() >= policy::MAX_ENTRIES
            || self.partial.is_some()
            || !self.aliases.insert(path.to_ascii_lowercase())
            || self
                .path_bytes
                .checked_add(path.len())
                .is_none_or(|n| n > policy::MAX_PATH_BYTES)
            || size > policy::MAX_FILE
            || self
                .bytes
                .checked_add(size)
                .is_none_or(|n| n > policy::MAX_BYTES)
        {
            return Err(refusal(
                "release tree entry is duplicate or exceeds its bound",
            ));
        }
        self.path_bytes += path.len();
        let (parent, leaf) = self.parent(path)?;
        let leaf = name(&leaf)?;
        if directory {
            if size != 0
                || gate.run(|| {
                    Ok(unsafe { libc::mkdirat(parent.as_raw_fd(), leaf.as_ptr(), 0o700) })
                })? != 0
            {
                return Err(refusal(
                    "exclusive release subdirectory could not be created",
                ));
            }
            let child = open_directory(
                &parent,
                leaf.to_str().map_err(|_| refusal("invalid release path"))?,
            )?;
            gate.run(|| child.sync_all().map_err(persist))?;
            gate.run(|| parent.sync_all().map_err(persist))?;
            self.items.insert(
                path.into(),
                Item {
                    stamp: Stamp::of(&child.metadata().map_err(persist)?),
                    directory: true,
                    hash: None,
                },
            );
            return Ok(());
        }
        let fd = gate.run(|| {
            Ok(unsafe {
                libc::openat(
                    parent.as_raw_fd(),
                    leaf.as_ptr(),
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC
                        | libc::O_NONBLOCK,
                    0o600,
                )
            })
        })?;
        if fd < 0 {
            return Err(refusal("exclusive release file could not be created"));
        }
        self.partial = Some(unsafe { File::from_raw_fd(fd) });
        let file = self
            .partial
            .as_mut()
            .ok_or_else(|| refusal("original partial file is absent"))?;
        let mut count = 0u64;
        let mut hash = Sha256::new();
        let mut buffer = [0; super::staging_fs::CHUNK_BYTES];
        while count < size {
            gate.check()?;
            let bound = buffer.len().min((size - count) as usize);
            let n = input
                .read(&mut buffer[..bound])
                .map_err(|_| refusal("release archive body is incomplete"))?;
            if n == 0 {
                return Err(refusal("release archive body ended early"));
            }
            let mut remaining = &buffer[..n];
            while !remaining.is_empty() {
                gate.check()?;
                let n = gate.run(|| {
                    file.write(remaining)
                        .map_err(|_| refusal("original release file write is uncertain"))
                })?;
                if n == 0 {
                    return Err(refusal("original release file write made no progress"));
                }
                remaining = &remaining[n..];
            }
            hash.update(&buffer[..n]);
            count += n as u64;
        }
        gate.check()?;
        let mode = if executable { 0o700 } else { 0o600 };
        if gate.run(|| Ok(unsafe { libc::fchmod(file.as_raw_fd(), mode) }))? != 0 {
            return Err(refusal("release file mode outcome is uncertain"));
        }
        gate.run(|| file.sync_all().map_err(persist))?;
        let m = file.metadata().map_err(persist)?;
        if !owned(&m, false) || m.len() != size {
            return Err(refusal("release file changed during extraction"));
        }
        self.items.insert(
            path.into(),
            Item {
                stamp: Stamp::of(&m),
                directory: false,
                hash: Some(format!("{:x}", hash.finalize())),
            },
        );
        self.partial.take();
        self.bytes += size;
        gate.run(|| parent.sync_all().map_err(persist))?;
        Ok(())
    }
    pub(super) fn compatibility_file(&self, path: &str, max: u64) -> Result<Option<File>> {
        let Some(item) = self.items.get(path) else {
            return Ok(None);
        };
        if item.directory || item.stamp.bytes > max {
            return Err(refusal(
                "compatibility input is not a bounded original file",
            ));
        }
        self.read_file(path).map(Some)
    }
    fn read_file(&self, path: &str) -> Result<File> {
        let item = self
            .items
            .get(path)
            .filter(|v| !v.directory)
            .ok_or_else(|| refusal("required release file is absent"))?;
        let (parent, leaf) = self.parent(path)?;
        let leaf = name(&leaf)?;
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                leaf.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            )
        };
        if fd < 0 {
            return Err(refusal("original release file could not be opened"));
        }
        let file = unsafe { File::from_raw_fd(fd) };
        let m = file.metadata().map_err(persist)?;
        if !owned(&m, false) || Stamp::of(&m) != item.stamp {
            return Err(refusal("original release file identity changed"));
        }
        Ok(file)
    }
    pub fn validate_layout(&self) -> Result<()> {
        for path in [policy::MAIN, policy::HELPER] {
            let mut file = self.read_file(path)?;
            if file.metadata().map_err(persist)?.mode() & 0o111 == 0 {
                return Err(refusal("release executable lacks its mode"));
            }
            let mut header = [0; 32];
            file.read_exact(&mut header)
                .map_err(|_| refusal("release executable header is incomplete"))?;
            policy::arm64(&header)?;
        }
        let info = self.read_file(policy::INFO)?;
        if info.metadata().map_err(persist)?.len() > 64 * 1024 {
            return Err(refusal("release Info.plist exceeds its bound"));
        }
        Ok(())
    }
    pub fn seal(
        &mut self,
        parent: &ArtifactStagingDirectory,
        gate: &impl EffectGate,
    ) -> Result<PreparedTreeObservation> {
        if self.root_stamp.is_some() {
            return Err(refusal("original release tree was already sealed"));
        }
        let directories: Vec<_> = self
            .items
            .iter()
            .filter(|(_, item)| item.directory)
            .map(|(path, _)| path.clone())
            .collect();
        for path in directories {
            gate.check()?;
            let (ancestor, leaf) = self.parent(&path)?;
            let directory = open_directory(&ancestor, &leaf)?;
            let m = directory.metadata().map_err(persist)?;
            let item = self
                .items
                .get_mut(&path)
                .ok_or_else(|| refusal("original release directory is absent"))?;
            if (m.dev(), m.ino()) != (item.stamp.device, item.stamp.inode) {
                return Err(refusal("release directory changed before sealing"));
            }
            item.stamp = Stamp::of(&m);
        }
        self.root_stamp = Some(Stamp::of(&self.root.metadata().map_err(persist)?));
        self.parent_stamp = Some(Stamp::of(&parent.metadata()?));
        self.verify(parent, gate)
    }
    pub fn verify(
        &self,
        parent: &ArtifactStagingDirectory,
        gate: &impl EffectGate,
    ) -> Result<PreparedTreeObservation> {
        gate.check()?;
        self.verify_root(parent)?;
        if self.partial.is_some() || self.root_stamp.is_none() || self.parent_stamp.is_none() {
            return Err(refusal("original release tree has an incomplete file"));
        }
        let mut expected: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        expected.insert(String::new(), BTreeSet::new());
        for (path, item) in &self.items {
            let (parent, leaf) = path.rsplit_once('/').unwrap_or(("", path));
            expected
                .entry(parent.into())
                .or_default()
                .insert(leaf.into());
            if item.directory {
                expected.entry(path.clone()).or_default();
            }
        }
        for (path, names) in expected {
            gate.check()?;
            let directory = if path.is_empty() {
                self.root.try_clone().map_err(persist)?
            } else {
                let (parent, leaf) = self.parent(&path)?;
                let d = open_directory(&parent, &leaf)?;
                let m = d.metadata().map_err(persist)?;
                let item = &self.items[&path];
                if Stamp::of(&m) != item.stamp {
                    return Err(refusal("release directory changed"));
                }
                d
            };
            if children(&directory)? != names {
                return Err(refusal("prepared release tree children changed"));
            }
        }
        for (path, item) in &self.items {
            if item.directory {
                continue;
            }
            gate.check()?;
            let mut file = self.read_file(path)?;
            let mut hash = Sha256::new();
            let mut count = 0u64;
            let mut buffer = [0; super::staging_fs::CHUNK_BYTES];
            loop {
                gate.check()?;
                let n = file.read(&mut buffer).map_err(persist)?;
                if n == 0 {
                    break;
                }
                count += n as u64;
                if count > item.stamp.bytes {
                    return Err(refusal("prepared release file grew"));
                }
                hash.update(&buffer[..n]);
            }
            if count != item.stamp.bytes
                || Some(format!("{:x}", hash.finalize())) != item.hash
                || Stamp::of(&file.metadata().map_err(persist)?) != item.stamp
            {
                return Err(refusal("prepared release file changed"));
            }
        }
        self.validate_layout()?;
        self.verify_root(parent)?;
        let digest = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(&self.items, &self.root_stamp, &self.parent_stamp))
                    .map_err(persist)?
            )
        );
        Ok(PreparedTreeObservation {
            device: self.identity.0,
            inode: self.identity.1,
            entries: self.items.len() as u64,
            bytes: self.bytes,
            inventory_sha256: digest,
        })
    }
}
pub(super) fn children(directory: &File) -> Result<BTreeSet<String>> {
    let fd = unsafe { libc::fcntl(directory.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
    if fd < 0 {
        return Err(refusal("release directory could not be enumerated"));
    }
    let ptr = unsafe { libc::fdopendir(fd) };
    if ptr.is_null() {
        unsafe {
            libc::close(fd);
        }
        return Err(refusal("release directory enumeration is unavailable"));
    }
    struct Stream(*mut libc::DIR);
    impl Drop for Stream {
        fn drop(&mut self) {
            unsafe {
                libc::closedir(self.0);
            }
        }
    }
    let stream = Stream(ptr);
    unsafe {
        libc::rewinddir(stream.0);
    }
    let mut result = BTreeSet::new();
    loop {
        #[cfg(target_os = "macos")]
        let errno = unsafe { libc::__error() };
        #[cfg(not(target_os = "macos"))]
        let errno = unsafe { libc::__errno_location() };
        unsafe {
            *errno = 0;
        }
        let entry = unsafe { libc::readdir(stream.0) };
        if entry.is_null() {
            if unsafe { *errno } != 0 {
                return Err(refusal("release directory enumeration is uncertain"));
            }
            break;
        }
        let text = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }
            .to_str()
            .map_err(|_| refusal("release directory contains an unsupported name"))?;
        if matches!(text, "." | "..") {
            continue;
        }
        if result.len() >= policy::MAX_ENTRIES || !result.insert(text.to_owned()) {
            return Err(refusal("release directory entry count is invalid"));
        }
    }
    Ok(result)
}
