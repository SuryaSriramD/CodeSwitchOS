//! Read-only capture of the native current executable's actual containing app.
//! No public path constructor, followed links, restart adoption or content-only
//! drift comparison. Every copied inode retains its original metadata stamp.
use super::{
    bundle::EffectGate,
    bundle_fs::{children, PreparedTree},
    bundle_policy as policy, persist, refusal,
};
use crate::Result;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::CString,
    fs::{File, Metadata, OpenOptions},
    io::Read,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstalledBundleObservation {
    pub path: PathBuf,
    pub device: u64,
    pub inode: u64,
    pub entries: u64,
    pub bytes: u64,
    pub inventory_sha256: String,
    pub executable_sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct Stamp {
    device: u64,
    inode: u64,
    uid: u32,
    mode: u32,
    links: u64,
    bytes: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}
impl Stamp {
    fn of(m: &Metadata) -> Self {
        Self {
            device: m.dev(),
            inode: m.ino(),
            uid: m.uid(),
            mode: m.mode(),
            links: m.nlink(),
            bytes: m.len(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        }
    }
}
#[derive(Clone, PartialEq, Eq, Serialize)]
struct Item {
    stamp: Stamp,
    directory: bool,
    hash: Option<String>,
}
pub(super) struct InstalledSource {
    root: File,
    parent: File,
    parent_path: PathBuf,
    parent_stamp: Stamp,
    items: BTreeMap<String, Item>,
    observation: InstalledBundleObservation,
}
fn acceptable(m: &Metadata, directory: bool) -> bool {
    (m.uid() == 0 || m.uid() == unsafe { libc::geteuid() })
        && m.mode() & 0o7022 == 0
        && if directory {
            m.is_dir() && m.mode() & 0o500 == 0o500
        } else {
            m.is_file() && m.nlink() == 1 && m.mode() & 0o400 != 0
        }
}
fn open_child(parent: &File, leaf: &str, directory: bool) -> Result<File> {
    if leaf.is_empty() || leaf.contains('/') || matches!(leaf, "." | "..") {
        return Err(refusal("installed bundle leaf is invalid"));
    }
    let name = CString::new(leaf).map_err(|_| refusal("installed bundle leaf is invalid"))?;
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY
                | libc::O_NOFOLLOW
                | libc::O_CLOEXEC
                | libc::O_NONBLOCK
                | if directory { libc::O_DIRECTORY } else { 0 },
        )
    };
    if fd < 0 {
        return Err(refusal("original installed bundle entry is unavailable"));
    }
    let file = unsafe { File::from_raw_fd(fd) };
    if !acceptable(&file.metadata().map_err(persist)?, directory) {
        return Err(refusal(
            "installed bundle ownership, type or link count is unsupported",
        ));
    }
    Ok(file)
}
fn hash_file(file: &mut File, stamp: &Stamp, gate: &impl EffectGate) -> Result<String> {
    let mut hash = Sha256::new();
    let mut count = 0u64;
    let mut bytes = [0; super::staging_fs::CHUNK_BYTES];
    loop {
        gate.check()?;
        let n = file
            .read(&mut bytes)
            .map_err(|_| refusal("installed bundle read failed"))?;
        if n == 0 {
            break;
        }
        count += n as u64;
        if count > stamp.bytes {
            return Err(refusal("installed bundle file grew"));
        }
        hash.update(&bytes[..n]);
    }
    if count != stamp.bytes || Stamp::of(&file.metadata().map_err(persist)?) != *stamp {
        return Err(refusal("installed bundle file changed during capture"));
    }
    Ok(format!("{:x}", hash.finalize()))
}
impl InstalledSource {
    pub fn capture_current(gate: &impl EffectGate) -> Result<Self> {
        #[cfg(not(target_os = "macos"))]
        {
            let _ = gate;
            Err(refusal("installed bundle preservation supports macOS only"))
        }
        #[cfg(target_os = "macos")]
        {
            Self::capture_executable(
                &std::env::current_exe()
                    .map_err(|_| refusal("native current executable is unavailable"))?,
                gate,
            )
        }
    }
    fn capture_executable(exe: &Path, gate: &impl EffectGate) -> Result<Self> {
        gate.check()?;
        if !exe.is_absolute()
            || exe.as_os_str().len() > 4096
            || std::fs::canonicalize(exe).map_err(persist)? != exe
        {
            return Err(refusal("native executable path is unsupported"));
        }
        let root = exe
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
            .ok_or_else(|| refusal("native executable is not in a supported app"))?;
        if root.file_name() != Some(std::ffi::OsStr::new(policy::APP))
            || root.parent().map(|p| p.join(policy::MAIN)).as_deref() != Some(exe)
        {
            return Err(refusal(
                "native executable is not the fixed application main",
            ));
        }
        let parent_path = root
            .parent()
            .ok_or_else(|| refusal("installed app parent unavailable"))?
            .to_path_buf();
        let parent = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&parent_path)
            .map_err(persist)?;
        let parent_stamp = Stamp::of(&parent.metadata().map_err(persist)?);
        let original = open_child(&parent, policy::APP, true)?;
        let m = original.metadata().map_err(persist)?;
        let mut value = Self {
            root: original,
            parent,
            parent_path,
            parent_stamp,
            items: BTreeMap::new(),
            observation: InstalledBundleObservation {
                path: root.to_owned(),
                device: m.dev(),
                inode: m.ino(),
                entries: 0,
                bytes: 0,
                inventory_sha256: String::new(),
                executable_sha256: String::new(),
            },
        };
        let root = value.root.try_clone().map_err(persist)?;
        let mut aliases = BTreeSet::new();
        let mut inodes = BTreeSet::new();
        let mut paths = 0;
        value.scan(
            &root,
            policy::APP,
            gate,
            &mut aliases,
            &mut inodes,
            &mut paths,
        )?;
        value.observation.entries = value.items.len() as u64;
        value.observation.executable_sha256 = value
            .items
            .get(policy::MAIN)
            .and_then(|v| v.hash.clone())
            .ok_or_else(|| refusal("installed main executable absent"))?;
        value.observation.inventory_sha256 = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(&value.items, &value.parent_stamp)).map_err(persist)?
            )
        );
        value.verify(gate)?;
        Ok(value)
    }
    fn scan(
        &mut self,
        file: &File,
        path: &str,
        gate: &impl EffectGate,
        aliases: &mut BTreeSet<String>,
        inodes: &mut BTreeSet<(u64, u64)>,
        paths: &mut usize,
    ) -> Result<()> {
        gate.check()?;
        let m = file.metadata().map_err(persist)?;
        let directory = m.is_dir();
        policy::path(path.as_bytes(), directory)?;
        *paths = paths
            .checked_add(path.len())
            .ok_or_else(|| refusal("installed path inventory overflow"))?;
        if self.items.len() >= policy::MAX_ENTRIES
            || *paths > policy::MAX_PATH_BYTES
            || !acceptable(&m, directory)
            || !aliases.insert(path.to_ascii_lowercase())
            || !inodes.insert((m.dev(), m.ino()))
        {
            return Err(refusal(
                "installed bundle inventory is unsupported or aliased",
            ));
        }
        let stamp = Stamp::of(&m);
        let hash = if directory {
            None
        } else {
            if m.len() > policy::MAX_FILE
                || self
                    .observation
                    .bytes
                    .checked_add(m.len())
                    .is_none_or(|v| v > policy::MAX_BYTES)
            {
                return Err(refusal("installed bundle exceeds its byte bound"));
            }
            self.observation.bytes += m.len();
            let mut reader = file.try_clone().map_err(persist)?;
            Some(hash_file(&mut reader, &stamp, gate)?)
        };
        self.items.insert(
            path.into(),
            Item {
                stamp: stamp.clone(),
                directory,
                hash,
            },
        );
        if directory {
            for leaf in children(file)? {
                let child_path = format!("{path}/{leaf}");
                policy::path(child_path.as_bytes(), true)?;
                // O_NONBLOCK permits inspecting and rejecting FIFOs/devices
                // without waiting. The actual held inode determines its kind.
                let name =
                    CString::new(leaf.as_bytes()).map_err(|_| refusal("installed name invalid"))?;
                let mut entry = std::mem::MaybeUninit::<libc::stat>::uninit();
                if unsafe {
                    libc::fstatat(
                        file.as_raw_fd(),
                        name.as_ptr(),
                        entry.as_mut_ptr(),
                        libc::AT_SYMLINK_NOFOLLOW,
                    )
                } != 0
                {
                    return Err(refusal("installed entry could not be inspected"));
                }
                let entry = unsafe { entry.assume_init() };
                if !matches!(entry.st_mode & libc::S_IFMT, libc::S_IFREG | libc::S_IFDIR) {
                    return Err(refusal(
                        "installed links or special entries are unsupported",
                    ));
                }
                let fd = unsafe {
                    libc::openat(
                        file.as_raw_fd(),
                        name.as_ptr(),
                        libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
                    )
                };
                if fd < 0 {
                    return Err(refusal("installed entry could not be retained"));
                }
                let child = unsafe { File::from_raw_fd(fd) };
                self.scan(&child, &child_path, gate, aliases, inodes, paths)?;
            }
        }
        if Stamp::of(&file.metadata().map_err(persist)?) != stamp {
            return Err(refusal("installed directory changed during capture"));
        }
        Ok(())
    }
    pub fn observation(&self) -> &InstalledBundleObservation {
        &self.observation
    }
    pub fn verification_directory(&self) -> Result<File> {
        self.verify_root()?;
        self.parent.try_clone().map_err(persist)
    }
    pub fn verify_root(&self) -> Result<()> {
        if std::fs::canonicalize(&self.parent_path).map_err(persist)? != self.parent_path
            || Stamp::of(&self.parent.metadata().map_err(persist)?) != self.parent_stamp
            || Stamp::of(&std::fs::symlink_metadata(&self.parent_path).map_err(persist)?)
                != self.parent_stamp
        {
            return Err(refusal("original installed parent changed"));
        }
        let root = self
            .items
            .get(policy::APP)
            .ok_or_else(|| refusal("installed root inventory absent"))?;
        let visible = open_child(&self.parent, policy::APP, true)?;
        if Stamp::of(&self.root.metadata().map_err(persist)?) != root.stamp
            || Stamp::of(&visible.metadata().map_err(persist)?) != root.stamp
        {
            return Err(refusal("original installed root changed"));
        }
        Ok(())
    }
    pub(super) fn compatibility_file(&self, path: &str, max: u64) -> Result<Option<File>> {
        self.verify_root()?;
        let Some(item) = self.items.get(path) else {
            return Ok(None);
        };
        if item.directory || item.stamp.bytes > max {
            return Err(refusal(
                "compatibility input is not a bounded original file",
            ));
        }
        self.open_original(path).map(Some)
    }
    fn open_original(&self, path: &str) -> Result<File> {
        self.verify_root()?;
        let mut file = self.root.try_clone().map_err(persist)?;
        let mut prefix = policy::APP.to_owned();
        if path == policy::APP {
            return Ok(file);
        }
        let remainder = path
            .strip_prefix(&format!("{}/", policy::APP))
            .ok_or_else(|| refusal("installed source path escaped"))?;
        for leaf in remainder.split('/') {
            prefix.push('/');
            prefix.push_str(leaf);
            let expected = self
                .items
                .get(&prefix)
                .ok_or_else(|| refusal("installed source path absent"))?;
            file = open_child(&file, leaf, expected.directory)?;
            if Stamp::of(&file.metadata().map_err(persist)?) != expected.stamp {
                return Err(refusal("original installed entry changed"));
            }
        }
        Ok(file)
    }
    pub fn verify(&self, gate: &impl EffectGate) -> Result<()> {
        self.verify_root()?;
        let mut directories: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (path, item) in &self.items {
            if item.directory {
                directories.entry(path.clone()).or_default();
            }
            if let Some((parent, leaf)) = path.rsplit_once('/') {
                directories
                    .entry(parent.into())
                    .or_default()
                    .insert(leaf.into());
            }
        }
        for (path, item) in &self.items {
            gate.check()?;
            let mut file = self.open_original(path)?;
            if item.directory {
                if directories.get(path) != Some(&children(&file)?) {
                    return Err(refusal("installed directory children changed"));
                }
            } else if Some(hash_file(&mut file, &item.stamp, gate)?) != item.hash {
                return Err(refusal("installed original content changed"));
            }
        }
        for path in [policy::MAIN, policy::HELPER] {
            let mut file = self.open_original(path)?;
            if file.metadata().map_err(persist)?.mode() & 0o111 == 0 {
                return Err(refusal("installed executable mode missing"));
            }
            let mut header = [0; 32];
            file.read_exact(&mut header).map_err(persist)?;
            policy::arm64(&header)?;
        }
        if self
            .items
            .get(policy::INFO)
            .is_none_or(|item| item.directory || item.stamp.bytes > 64 * 1024)
        {
            return Err(refusal("installed Info.plist unavailable or oversized"));
        }
        self.verify_root()
    }
    pub fn copy_into(&self, tree: &mut PreparedTree, gate: &impl EffectGate) -> Result<()> {
        self.verify(gate)?;
        for (path, item) in &self.items {
            gate.check()?;
            let mut file = self.open_original(path)?;
            let size = if item.directory { 0 } else { item.stamp.bytes };
            tree.add(
                path,
                item.directory,
                item.stamp.mode & 0o111 != 0,
                size,
                &mut file,
                gate,
            )?;
            if Stamp::of(&file.metadata().map_err(persist)?) != item.stamp {
                return Err(refusal("installed source changed during copy"));
            }
        }
        self.verify(gate)
    }
    #[cfg(test)]
    pub(super) fn capture_fixture(exe: &Path, gate: &impl EffectGate) -> Result<Self> {
        Self::capture_executable(exe, gate)
    }
}
