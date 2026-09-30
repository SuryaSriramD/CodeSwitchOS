//! Authenticated streaming capture of private managed copies. Every path, mode
//! and byte is encrypted. External project folders are never traversed.
use super::*;
use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use rand::RngCore;
use std::os::unix::fs::PermissionsExt;
const MAGIC: &[u8; 8] = b"CSWSC001";
const MAGIC_V3: &[u8; 8] = b"CSWSC003";
const CHUNK: usize = 1024 * 1024;
const MAX_FILES: usize = 100_000;
const MAX_BYTES: u64 = 32 << 30;
#[derive(Clone, Debug, PartialEq, Eq)]
struct EntryStamp {
    id: Identity,
    bytes: u64,
    mode: u32,
    mtime: (i64, i64),
    ctime: (i64, i64),
}
fn entry_stamp(m: &Metadata) -> EntryStamp {
    EntryStamp {
        id: identity(m),
        bytes: m.len(),
        mode: m.mode(),
        mtime: (m.mtime(), m.mtime_nsec()),
        ctime: (m.ctime(), m.ctime_nsec()),
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    path: String,
    kind: String,
    executable: bool,
    target: Option<String>,
    bytes: u64,
}
struct Tree {
    root: PathBuf,
    dir: File,
    id: Identity,
}
impl Tree {
    fn open(root: &Path) -> BackupResult<Self> {
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(root)?;
        let m = dir.metadata()?;
        if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } {
            return Err(BackupError::InvalidPackage);
        }
        let value = Self {
            root: root.into(),
            dir,
            id: identity(&m),
        };
        value.verify()?;
        Ok(value)
    }
    fn verify(&self) -> BackupResult<()> {
        let m = fs::symlink_metadata(&self.root)?;
        if !m.is_dir()
            || m.file_type().is_symlink()
            || identity(&m) != self.id
            || identity(&self.dir.metadata()?) != self.id
        {
            return Err(BackupError::Drift);
        }
        Ok(())
    }
    fn child(&self, leaf: &str) -> BackupResult<Self> {
        self.verify()?;
        let dir = at(
            &self.dir,
            OsStr::new(leaf),
            libc::O_RDONLY | libc::O_DIRECTORY,
        )?;
        let id = identity(&dir.metadata()?);
        let value = Self {
            root: self.root.join(leaf),
            dir,
            id,
        };
        value.verify()?;
        self.verify()?;
        Ok(value)
    }
    fn scan(
        &self,
        prefix: &str,
        budget: &Budget,
        out: &mut BTreeMap<String, EntryStamp>,
    ) -> BackupResult<()> {
        self.verify()?;
        let before = entry_stamp(&self.dir.metadata()?);
        for entry in fs::read_dir(&self.root)? {
            budget.check()?;
            let entry = entry?;
            let leaf = entry
                .file_name()
                .into_string()
                .map_err(|_| BackupError::InvalidPackage)?;
            let path = if prefix.is_empty() {
                leaf.clone()
            } else {
                format!("{prefix}/{leaf}")
            };
            validate_path(&path)?;
            let m = fs::symlink_metadata(entry.path())?;
            if out.len() >= MAX_FILES {
                return Err(BackupError::LimitExceeded);
            }
            if !m.is_file() && !m.is_dir() && !m.file_type().is_symlink() {
                return Err(BackupError::InvalidPackage);
            }
            out.insert(path.clone(), entry_stamp(&m));
            if m.is_dir() {
                self.child(&leaf)?.scan(&path, budget, out)?;
            }
        }
        self.verify()?;
        if before != entry_stamp(&self.dir.metadata()?) {
            return Err(BackupError::Drift);
        }
        Ok(())
    }
    fn parent(&self, path: &str) -> BackupResult<(Tree, String)> {
        validate_path(path)?;
        let mut parts = path.split('/').collect::<Vec<_>>();
        let leaf = parts.pop().ok_or(BackupError::InvalidPackage)?.to_owned();
        let mut dir = Self {
            root: self.root.clone(),
            dir: self.dir.try_clone()?,
            id: self.id.clone(),
        };
        for part in parts {
            dir = dir.child(part)?;
        }
        Ok((dir, leaf))
    }
}
fn validate_path(path: &str) -> BackupResult<()> {
    if path.is_empty()
        || path.len() > 4096
        || path.contains('\0')
        || path.contains('\\')
        || Path::new(path)
            .components()
            .any(|v| !matches!(v, std::path::Component::Normal(_)))
    {
        return Err(BackupError::InvalidPackage);
    }
    Ok(())
}
fn cipher(key: &[u8; 32], kind: Option<ManagedRootKind>) -> BackupResult<Aes256Gcm> {
    let mut sub = Zeroizing::new([0u8; 32]);
    hkdf::Hkdf::<Sha256>::new(None, key)
        .expand(
            kind.map(|k| format!("CodeSwitchOS/managed-copy-backup/v3/{}", k.directory_name()))
                .as_deref()
                .unwrap_or("CodeSwitchOS/managed-copy-backup/v1")
                .as_bytes(),
            sub.as_mut(),
        )
        .map_err(|_| BackupError::InvalidPackage)?;
    Aes256Gcm::new_from_slice(sub.as_ref()).map_err(|_| BackupError::InvalidPackage)
}
fn aad(request: Uuid, index: u64, kind: Option<ManagedRootKind>) -> Vec<u8> {
    let mut bytes = if kind.is_some() { MAGIC_V3 } else { MAGIC }.to_vec();
    if let Some(kind) = kind {
        bytes.extend(kind.directory_name().as_bytes());
    }
    bytes.extend(request.as_bytes());
    bytes.extend(index.to_be_bytes());
    bytes
}
struct Writer<'a> {
    file: File,
    hash: Sha256,
    bytes: u64,
    index: u64,
    cipher: Aes256Gcm,
    request: Uuid,
    budget: &'a Budget,
    kind: Option<ManagedRootKind>,
    max_bytes: u64,
}
impl Writer<'_> {
    fn raw(&mut self, bytes: &[u8]) -> BackupResult<()> {
        self.budget.check()?;
        self.bytes = self
            .bytes
            .checked_add(bytes.len() as u64)
            .ok_or(BackupError::LimitExceeded)?;
        if self.bytes > self.max_bytes {
            return Err(BackupError::LimitExceeded);
        }
        self.file.write_all(bytes)?;
        self.hash.update(bytes);
        Ok(())
    }
    fn frame(&mut self, kind: u8, data: &[u8]) -> BackupResult<()> {
        if data.len() > CHUNK + 8192 {
            return Err(BackupError::LimitExceeded);
        }
        let mut plain = Zeroizing::new(Vec::with_capacity(data.len() + 1));
        plain.push(kind);
        plain.extend(data);
        let mut nonce = [0; 12];
        rand::rngs::OsRng
            .try_fill_bytes(&mut nonce)
            .map_err(|_| BackupError::InvalidPackage)?;
        let encrypted = self
            .cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &plain,
                    aad: &aad(self.request, self.index, self.kind),
                },
            )
            .map_err(|_| BackupError::InvalidPackage)?;
        self.raw(&((encrypted.len() + 12) as u32).to_be_bytes())?;
        self.raw(&nonce)?;
        self.raw(&encrypted)?;
        self.index += 1;
        Ok(())
    }
}
pub(super) struct Capture {
    pub(super) record: FileRecord,
    pub(super) entry_count: u64,
    pub(super) plaintext_bytes: u64,
    tree: Tree,
    expected: BTreeMap<String, EntryStamp>,
}
pub(super) fn verify_source_root(
    root: &Directory,
    capture: &Option<Capture>,
    budget: &Budget,
    kind: ManagedRootKind,
) -> BackupResult<()> {
    root.verify()?;
    if let Some(capture) = capture {
        let mut actual = BTreeMap::new();
        capture.tree.scan("", budget, &mut actual)?;
        if actual != capture.expected {
            return Err(BackupError::Drift);
        }
    } else {
        match fs::symlink_metadata(root.path.join(kind.directory_name())) {
            Ok(_) => return Err(BackupError::Drift),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
#[derive(Clone, Copy)]
pub(super) struct CaptureLimits {
    pub entries: u64,
    pub plaintext_bytes: u64,
    pub archive_bytes: u64,
}
impl Default for CaptureLimits {
    fn default() -> Self {
        Self {
            entries: MAX_FILES as u64,
            plaintext_bytes: MAX_BYTES,
            archive_bytes: MAX_BYTES,
        }
    }
}
#[derive(Clone, Copy)]
pub(super) struct ArchiveContext<'a> {
    pub key: &'a [u8; 32],
    pub request: Uuid,
    pub budget: &'a Budget,
}

pub(super) fn capture_root(
    root: &Directory,
    target: &Directory,
    context: ArchiveContext<'_>,
    kind: ManagedRootKind,
    v3: bool,
    limits: CaptureLimits,
) -> BackupResult<Option<Capture>> {
    let ArchiveContext {
        key,
        request,
        budget,
    } = context;
    root.verify()?;
    let path = root.path.join(kind.directory_name());
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(_) => {}
    }
    let tree = Tree::open(&path)?;
    let mut expected = BTreeMap::new();
    tree.scan("", budget, &mut expected)?;
    let entry_count = expected.len() as u64;
    let plaintext_bytes = expected
        .values()
        .filter(|s| s.mode & u32::from(libc::S_IFMT) == u32::from(libc::S_IFREG))
        .try_fold(0u64, |sum, s| {
            sum.checked_add(s.bytes).ok_or(BackupError::LimitExceeded)
        })?;
    if entry_count > limits.entries || plaintext_bytes > limits.plaintext_bytes {
        return Err(BackupError::LimitExceeded);
    }
    let archive_kind = v3.then_some(kind);
    let mut writer = Writer {
        file: target.create(&kind.archive_name())?,
        hash: Sha256::new(),
        bytes: 0,
        index: 0,
        cipher: cipher(key, archive_kind)?,
        request,
        budget,
        kind: archive_kind,
        max_bytes: limits.archive_bytes.min(MAX_BYTES),
    };
    writer.raw(if v3 { MAGIC_V3 } else { MAGIC })?;
    writer.raw(request.as_bytes())?;
    for (path, stamp) in &expected {
        budget.check()?;
        let (parent, leaf) = tree.parent(path)?;
        let m = fs::symlink_metadata(parent.root.join(&leaf))?;
        if entry_stamp(&m) != *stamp {
            return Err(BackupError::Drift);
        }
        let mut entry = Entry {
            path: path.clone(),
            kind: if m.is_dir() {
                "directory"
            } else if m.file_type().is_symlink() {
                "symlink"
            } else {
                "file"
            }
            .into(),
            executable: m.mode() & 0o111 != 0,
            target: None,
            bytes: if m.is_file() { m.len() } else { 0 },
        };
        if m.file_type().is_symlink() {
            let mut bytes = vec![0u8; 4097];
            let name = name(OsStr::new(&leaf))?;
            let n = unsafe {
                libc::readlinkat(
                    parent.dir.as_raw_fd(),
                    name.as_ptr(),
                    bytes.as_mut_ptr().cast(),
                    bytes.len(),
                )
            };
            if n < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            if n as usize >= bytes.len() {
                return Err(BackupError::LimitExceeded);
            }
            bytes.truncate(n as usize);
            entry.target = Some(String::from_utf8(bytes).map_err(|_| BackupError::InvalidPackage)?);
        }
        writer.frame(
            1,
            &serde_json::to_vec(&entry).map_err(|_| BackupError::InvalidPackage)?,
        )?;
        if m.is_file() {
            let mut file = at(&parent.dir, OsStr::new(&leaf), libc::O_RDONLY)?;
            if entry_stamp(&file.metadata()?) != *stamp {
                return Err(BackupError::Drift);
            }
            let mut data = Zeroizing::new(vec![0u8; CHUNK]);
            let mut size = 0u64;
            loop {
                let n = file.read(&mut data)?;
                if n == 0 {
                    break;
                }
                size += n as u64;
                if size > stamp.bytes {
                    return Err(BackupError::Drift);
                }
                writer.frame(2, &data[..n])?;
            }
            if size != stamp.bytes || entry_stamp(&file.metadata()?) != *stamp {
                return Err(BackupError::Drift);
            }
            writer.frame(3, &[])?;
        }
        parent.verify()?;
        if entry_stamp(&fs::symlink_metadata(parent.root.join(&leaf))?) != *stamp {
            return Err(BackupError::Drift);
        }
    }
    writer.frame(4, &[])?;
    writer.file.sync_all()?;
    let record = FileRecord {
        bytes: writer.bytes,
        sha256: hex::encode(writer.hash.finalize()),
    };
    let mut actual = BTreeMap::new();
    tree.scan("", budget, &mut actual)?;
    if actual != expected {
        return Err(BackupError::Drift);
    }
    root.verify()?;
    target.verify()?;
    Ok(Some(Capture {
        record,
        entry_count,
        plaintext_bytes,
        tree,
        expected,
    }))
}
fn walk(
    package: &Directory,
    context: ArchiveContext<'_>,
    expected: &FileRecord,
    destination: Option<&Directory>,
    compare: bool,
    kind: ManagedRootKind,
    v3: bool,
) -> BackupResult<(u64, u64)> {
    let ArchiveContext {
        key,
        request,
        budget,
    } = context;
    if expected.bytes > MAX_BYTES {
        return Err(BackupError::LimitExceeded);
    }
    let mut file = package.read(&kind.archive_name())?;
    let before = stamp(&file)?;
    if before.bytes != expected.bytes {
        return Err(BackupError::InvalidPackage);
    }
    let mut hash = Sha256::new();
    let mut read = |file: &mut File, buf: &mut [u8]| -> BackupResult<()> {
        budget.check()?;
        file.read_exact(buf)?;
        hash.update(buf);
        Ok(())
    };
    let mut head = [0u8; 24];
    read(&mut file, &mut head)?;
    if &head[..8] != if v3 { MAGIC_V3 } else { MAGIC } || &head[8..] != request.as_bytes() {
        return Err(BackupError::InvalidPackage);
    }
    let cipher = cipher(key, v3.then_some(kind))?;
    let mut index = 0u64;
    let mut entries = BTreeMap::<String, String>::new();
    let mut plaintext_bytes = 0u64;
    let mut active = None::<(String, u64, u64, Option<File>)>;
    let mut symlinks = Vec::new();
    let target_tree = destination
        .map(|target| Tree::open(&target.path))
        .transpose()?;
    let mut compared_inventory = BTreeMap::new();
    if compare {
        target_tree
            .as_ref()
            .ok_or(BackupError::InvalidPackage)?
            .scan("", budget, &mut compared_inventory)?;
    }
    loop {
        let mut size = [0; 4];
        read(&mut file, &mut size)?;
        let size = u32::from_be_bytes(size) as usize;
        if !(29..=CHUNK + 8192 + 29).contains(&size) {
            return Err(BackupError::InvalidPackage);
        }
        let mut bytes = vec![0; size];
        read(&mut file, &mut bytes)?;
        let plain = Zeroizing::new(
            cipher
                .decrypt(
                    Nonce::from_slice(&bytes[..12]),
                    Payload {
                        msg: &bytes[12..],
                        aad: &aad(request, index, v3.then_some(kind)),
                    },
                )
                .map_err(|_| BackupError::InvalidPackage)?,
        );
        index += 1;
        let (&kind, data) = plain.split_first().ok_or(BackupError::InvalidPackage)?;
        match kind {
            1 => {
                if active.is_some() || entries.len() >= MAX_FILES {
                    return Err(BackupError::InvalidPackage);
                }
                let entry: Entry =
                    serde_json::from_slice(data).map_err(|_| BackupError::InvalidPackage)?;
                validate_path(&entry.path)?;
                if !matches!(entry.kind.as_str(), "directory" | "file" | "symlink")
                    || entry.bytes > MAX_BYTES
                    || entries.contains_key(&entry.path)
                {
                    return Err(BackupError::InvalidPackage);
                }
                if let Some(parent) = Path::new(&entry.path)
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                {
                    if entries
                        .get(parent.to_str().ok_or(BackupError::InvalidPackage)?)
                        .map(String::as_str)
                        != Some("directory")
                    {
                        return Err(BackupError::InvalidPackage);
                    }
                }
                if entry.kind == "file" {
                    plaintext_bytes = plaintext_bytes
                        .checked_add(entry.bytes)
                        .ok_or(BackupError::LimitExceeded)?;
                    if plaintext_bytes > MAX_BYTES {
                        return Err(BackupError::LimitExceeded);
                    }
                }
                entries.insert(entry.path.clone(), entry.kind.clone());
                if entry.kind == "directory" {
                    if entry.bytes != 0 || entry.target.is_some() {
                        return Err(BackupError::InvalidPackage);
                    }
                    if let Some(target) = &target_tree {
                        let (parent, leaf) = target.parent(&entry.path)?;
                        let name = name(OsStr::new(&leaf))?;
                        if !compare
                            && unsafe {
                                libc::mkdirat(parent.dir.as_raw_fd(), name.as_ptr(), 0o700)
                            } != 0
                        {
                            return Err(std::io::Error::last_os_error().into());
                        }
                        parent.child(&leaf)?.verify()?;
                        parent.dir.sync_all()?;
                        parent.verify()?;
                    }
                } else if entry.kind == "symlink" {
                    let link = entry.target.ok_or(BackupError::InvalidPackage)?;
                    if entry.bytes != 0
                        || link.is_empty()
                        || link.len() > 4096
                        || link.contains('\0')
                    {
                        return Err(BackupError::InvalidPackage);
                    }
                    symlinks.push((entry.path, link));
                } else {
                    if entry.target.is_some() {
                        return Err(BackupError::InvalidPackage);
                    }
                    let target = target_tree
                        .as_ref()
                        .map(|target| -> BackupResult<File> {
                            let (parent, leaf) = target.parent(&entry.path)?;
                            let file = at(
                                &parent.dir,
                                OsStr::new(&leaf),
                                if compare {
                                    libc::O_RDONLY
                                } else {
                                    libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL
                                },
                            )?;
                            let metadata = regular(&file)?;
                            if compare {
                                if metadata.len() != entry.bytes
                                    || (metadata.mode() & 0o111 != 0) != entry.executable
                                {
                                    return Err(BackupError::Drift);
                                }
                            } else {
                                file.set_permissions(fs::Permissions::from_mode(
                                    if entry.executable { 0o700 } else { 0o600 },
                                ))?;
                            }
                            parent.verify()?;
                            parent.dir.sync_all()?;
                            Ok(file)
                        })
                        .transpose()?;
                    active = Some((entry.path, entry.bytes, 0, target));
                }
            }
            2 => {
                let (_, max, seen, target) = active.as_mut().ok_or(BackupError::InvalidPackage)?;
                *seen = seen
                    .checked_add(data.len() as u64)
                    .ok_or(BackupError::LimitExceeded)?;
                if *seen > *max {
                    return Err(BackupError::InvalidPackage);
                }
                if let Some(target) = target {
                    if compare {
                        let mut actual = Zeroizing::new(vec![0u8; data.len()]);
                        target.read_exact(&mut actual)?;
                        if actual.as_slice() != data {
                            return Err(BackupError::Drift);
                        }
                    } else {
                        target.write_all(data)?;
                    }
                }
            }
            3 => {
                let (_, max, seen, target) = active.take().ok_or(BackupError::InvalidPackage)?;
                if max != seen || !data.is_empty() {
                    return Err(BackupError::InvalidPackage);
                }
                if let Some(target) = target {
                    target.sync_all()?;
                }
            }
            4 => {
                if active.is_some() || !data.is_empty() {
                    return Err(BackupError::InvalidPackage);
                }
                break;
            }
            _ => return Err(BackupError::InvalidPackage),
        }
    }
    let mut extra = [0u8; 1];
    if file.read(&mut extra)? != 0
        || hex::encode(hash.finalize()) != expected.sha256
        || stamp(&file)? != before
        || stamp(&package.read(&kind.archive_name())?)? != before
    {
        return Err(BackupError::Drift);
    }
    package.verify()?;
    if let Some(target) = destination {
        target.verify()?;
        for (path, link) in symlinks {
            let (parent, leaf) = target_tree
                .as_ref()
                .ok_or(BackupError::InvalidPackage)?
                .parent(&path)?;
            let leaf = name(OsStr::new(&leaf))?;
            let link = CString::new(link).map_err(|_| BackupError::InvalidPackage)?;
            if compare {
                let mut actual = vec![0u8; 4097];
                let length = unsafe {
                    libc::readlinkat(
                        parent.dir.as_raw_fd(),
                        leaf.as_ptr(),
                        actual.as_mut_ptr().cast(),
                        actual.len(),
                    )
                };
                if length < 0 || &actual[..length as usize] != link.as_bytes() {
                    return Err(BackupError::Drift);
                }
            }
            if !compare
                && unsafe { libc::symlinkat(link.as_ptr(), parent.dir.as_raw_fd(), leaf.as_ptr()) }
                    != 0
            {
                return Err(std::io::Error::last_os_error().into());
            }
            parent.verify()?;
            parent.dir.sync_all()?;
        }
        target.file.sync_all()?;
        target.verify()?;
        if compare {
            let mut actual = BTreeMap::new();
            target_tree
                .as_ref()
                .ok_or(BackupError::InvalidPackage)?
                .scan("", budget, &mut actual)?;
            if actual.keys().ne(entries.keys()) || actual != compared_inventory {
                return Err(BackupError::Drift);
            }
        }
    }
    Ok((entries.len() as u64, plaintext_bytes))
}
pub(super) fn verify_root(
    package: &Directory,
    key: &[u8; 32],
    request: Uuid,
    expected: &FileRecord,
    budget: &Budget,
    kind: ManagedRootKind,
    v3: bool,
) -> BackupResult<(u64, u64)> {
    walk(
        package,
        ArchiveContext {
            key,
            request,
            budget,
        },
        expected,
        None,
        false,
        kind,
        v3,
    )
}
pub(super) fn extract_root(
    package: &Directory,
    context: ArchiveContext<'_>,
    expected: &FileRecord,
    target: &Directory,
    kind: ManagedRootKind,
    v3: bool,
) -> BackupResult<()> {
    verify_root(
        package,
        context.key,
        context.request,
        expected,
        context.budget,
        kind,
        v3,
    )?;
    let target = target.create_dir(kind.directory_name())?;
    walk(package, context, expected, Some(&target), false, kind, v3).map(|_| ())
}
pub(super) fn verify_extracted_root(
    package: &Directory,
    context: ArchiveContext<'_>,
    expected: &FileRecord,
    target: &Directory,
    kind: ManagedRootKind,
    v3: bool,
) -> BackupResult<()> {
    let target = target.child(kind.directory_name())?;
    walk(package, context, expected, Some(&target), true, kind, v3).map(|_| ())
}

/// Inspection never follows old absolute paths or creates execution bindings.
pub(super) fn inspect_directory(
    root: &Directory,
    kind: ManagedRootKind,
    relative: &Path,
) -> BackupResult<PathBuf> {
    let tree = Tree::open(&root.path.join(kind.directory_name()))?;
    if relative.as_os_str().is_empty() {
        return Ok(tree.root);
    }
    let path = relative.to_str().ok_or(BackupError::InvalidPackage)?;
    let (parent, leaf) = tree.parent(path)?;
    Ok(parent.child(&leaf)?.root)
}
pub(super) fn inspect_file(
    root: &Directory,
    kind: ManagedRootKind,
    relative: &str,
    budget: &Budget,
) -> BackupResult<Vec<u8>> {
    let tree = Tree::open(&root.path.join(kind.directory_name()))?;
    let (parent, leaf) = tree.parent(relative)?;
    let mut file = at(&parent.dir, OsStr::new(&leaf), libc::O_RDONLY)?;
    let before = stamp(&file)?;
    let bytes = read_file(&mut file, 32 * 1024, true, budget)?.0;
    if stamp(&file)? != before
        || stamp(&at(&parent.dir, OsStr::new(&leaf), libc::O_RDONLY)?)? != before
    {
        return Err(BackupError::Drift);
    }
    parent.verify()?;
    tree.verify()?;
    root.verify()?;
    Ok(bytes)
}
pub(super) fn inspect_listing(
    root: &Directory,
    id: Uuid,
    kind: ManagedRootKind,
    relative: &str,
    cursor: Option<&RestoredDirectoryCursor>,
    budget: &Budget,
) -> BackupResult<RestoredDirectoryPage> {
    let path = inspect_directory(root, kind, Path::new(relative))?;
    let tree = Tree::open(&path)?;
    let before = entry_stamp(&tree.dir.metadata()?);
    let mut rows = BTreeMap::new();
    let mut stamps = BTreeMap::new();
    for entry in fs::read_dir(&path)? {
        budget.check()?;
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| BackupError::InvalidPackage)?;
        validate_path(&name)?;
        let m = fs::symlink_metadata(entry.path())?;
        let entry_kind = if m.is_dir() {
            RestoredEntryKind::Directory
        } else if m.file_type().is_symlink() {
            RestoredEntryKind::Symlink
        } else if m.is_file() {
            RestoredEntryKind::File
        } else {
            return Err(BackupError::InvalidPackage);
        };
        if rows.len() >= MAX_FILES {
            return Err(BackupError::LimitExceeded);
        }
        stamps.insert(name.clone(), entry_stamp(&m));
        rows.insert(
            name.clone(),
            RestoredDirectoryEntry {
                name: name.clone(),
                relative_path: if relative.is_empty() {
                    name
                } else {
                    format!("{relative}/{name}")
                },
                kind: entry_kind,
                bytes: m.len(),
            },
        );
    }
    let mut digest = Sha256::new();
    digest.update(format!(
        "{id}\0{}\0{relative}\0{before:?}",
        kind.directory_name()
    ));
    for (name, stamp) in &stamps {
        digest.update(format!("{name}\0{stamp:?}\0"));
    }
    let token = hex::encode(digest.finalize());
    if let Some(cursor) = cursor {
        if cursor.directory_token != token || !rows.contains_key(&cursor.after_name) {
            return Err(BackupError::Drift);
        }
    }
    let mut entries = rows
        .into_iter()
        .filter(|(name, _)| cursor.is_none_or(|c| name > &c.after_name))
        .map(|(_, entry)| entry)
        .take(201)
        .collect::<Vec<_>>();
    let more = entries.len() > 200;
    entries.truncate(200);
    let next_cursor = if more {
        Some(RestoredDirectoryCursor {
            after_name: entries.last().unwrap().name.clone(),
            directory_token: token,
        })
    } else {
        None
    };
    for (name, expected) in stamps {
        if entry_stamp(&fs::symlink_metadata(path.join(name))?) != expected {
            return Err(BackupError::Drift);
        }
    }
    tree.verify()?;
    root.verify()?;
    if entry_stamp(&tree.dir.metadata()?) != before {
        return Err(BackupError::Drift);
    }
    Ok(RestoredDirectoryPage {
        kind,
        relative_path: relative.into(),
        entries,
        next_cursor,
    })
}
