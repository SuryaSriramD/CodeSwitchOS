//! Descriptor-relative two-pass sampling; no source writes or path canonicalization.
use super::*;
use std::{
    ffi::{CStr, CString},
    fs::File,
    io::Read,
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::ffi::OsStrExt,
    },
    time::{Duration, Instant},
};

const DIRECTORIES: usize = 1024;
const BUDGET: Duration = Duration::from_secs(8);
const CHUNK: usize = 64 * 1024;

fn refused() -> Error {
    Error::InvalidInput("Skill directory is unsafe, changed, unreadable, or contains unsupported metadata; no capture was retained".into())
}
fn io<T>(r: std::io::Result<T>) -> Result<T> {
    r.map_err(|_| refused())
}
struct Budget(Instant);
impl Budget {
    fn check(&self) -> Result<()> {
        if self.0.elapsed() >= BUDGET {
            Err(limit())
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Stamp {
    dev: u64,
    ino: u64,
    mode: u32,
    links: u64,
    size: i64,
    uid: u32,
    gid: u32,
    mtime: i64,
    mtime_ns: i64,
    ctime: i64,
    ctime_ns: i64,
    #[cfg(target_os = "macos")]
    flags: u32,
}
impl Stamp {
    fn from(v: libc::stat) -> Self {
        Self {
            dev: v.st_dev as u64,
            ino: v.st_ino,
            mode: v.st_mode as u32,
            links: v.st_nlink as u64,
            size: v.st_size,
            uid: v.st_uid,
            gid: v.st_gid,
            mtime: v.st_mtime,
            mtime_ns: v.st_mtime_nsec,
            ctime: v.st_ctime,
            ctime_ns: v.st_ctime_nsec,
            #[cfg(target_os = "macos")]
            flags: v.st_flags,
        }
    }
    fn identity(&self) -> (u64, u64) {
        (self.dev, self.ino)
    }
    fn kind(&self) -> u32 {
        self.mode & libc::S_IFMT as u32
    }
    fn directory(&self) -> bool {
        self.kind() == libc::S_IFDIR as u32
    }
    fn regular(&self) -> bool {
        self.kind() == libc::S_IFREG as u32
    }
}
fn stamp(file: &File) -> Result<Stamp> {
    let mut value = MaybeUninit::uninit();
    if unsafe { libc::fstat(file.as_raw_fd(), value.as_mut_ptr()) } != 0 {
        return Err(refused());
    }
    Ok(Stamp::from(unsafe { value.assume_init() }))
}
fn at(parent: &File, name: &str) -> Result<Stamp> {
    let name = CString::new(name).map_err(|_| refused())?;
    let mut value = MaybeUninit::uninit();
    if unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            value.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(refused());
    }
    Ok(Stamp::from(unsafe { value.assume_init() }))
}
fn open(parent: &File, name: &str, directory: bool) -> Result<File> {
    let name = CString::new(name).map_err(|_| refused())?;
    let flags = libc::O_RDONLY
        | libc::O_CLOEXEC
        | libc::O_NOFOLLOW
        | libc::O_NONBLOCK
        | if directory { libc::O_DIRECTORY } else { 0 };
    let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 {
        return Err(refused());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

// macOS adds this OS provenance tag to ordinary new files. Its value is neither
// read nor trusted nor preserved. Every other visible xattr is unsupported.
const XATTR_NAMES_MAX: usize = 4096;
fn list_xattrs(file: &File, names: *mut libc::c_char, size: usize) -> isize {
    #[cfg(target_os = "macos")]
    {
        unsafe { libc::flistxattr(file.as_raw_fd(), names, size, 0) }
    }
    #[cfg(target_os = "linux")]
    {
        unsafe { libc::flistxattr(file.as_raw_fd(), names, size) }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (file, names, size);
        -1
    }
}
pub(super) fn validate_xattr_names(names: &[u8]) -> Result<()> {
    if names.is_empty() {
        return Ok(());
    }
    if names.len() > XATTR_NAMES_MAX || names.last() != Some(&0) {
        return Err(refused());
    }
    let mut seen = BTreeSet::new();
    for name in names[..names.len() - 1].split(|b| *b == 0) {
        if name.is_empty() || !seen.insert(name) {
            return Err(refused());
        }
        if !cfg!(target_os = "macos") || name != b"com.apple.provenance" {
            return Err(refused());
        }
    }
    Ok(())
}
fn supported_xattrs(file: &File) -> Result<()> {
    let count = list_xattrs(file, std::ptr::null_mut(), 0);
    if count < 0 || count as usize > XATTR_NAMES_MAX {
        return Err(refused());
    }
    if count == 0 {
        return Ok(());
    }
    let mut names = vec![0; count as usize];
    let observed = list_xattrs(file, names.as_mut_ptr().cast(), names.len());
    if observed != count {
        return Err(refused());
    }
    validate_xattr_names(&names)
}

#[derive(PartialEq, Eq)]
struct Mount(Vec<u8>);
#[cfg(any(target_os = "macos", test))]
pub(super) fn mount_name(raw: &[u8]) -> Result<Vec<u8>> {
    let end = raw.iter().position(|byte| *byte == 0).ok_or_else(refused)?;
    if end == 0 {
        return Err(refused());
    }
    Ok(raw[..end].to_vec())
}
fn mount(file: &File) -> Result<Mount> {
    #[cfg(target_os = "macos")]
    {
        let mut value = MaybeUninit::uninit();
        if unsafe { libc::fstatfs(file.as_raw_fd(), value.as_mut_ptr()) } != 0 {
            return Err(refused());
        }
        let value = unsafe { value.assume_init() };
        // Only the bounded C-string is mount identity; trailing buffer padding is not.
        let raw: Vec<u8> = value.f_mntonname.iter().map(|v| *v as u8).collect();
        Ok(Mount(mount_name(&raw)?))
    }
    #[cfg(target_os = "linux")]
    {
        let mut value = MaybeUninit::uninit();
        if unsafe {
            libc::statx(
                file.as_raw_fd(),
                c"".as_ptr(),
                libc::AT_EMPTY_PATH,
                libc::STATX_MNT_ID,
                value.as_mut_ptr(),
            )
        } != 0
        {
            return Err(refused());
        }
        let value = unsafe { value.assume_init() };
        if value.stx_mask & libc::STATX_MNT_ID == 0 {
            return Err(refused());
        }
        Ok(Mount(value.stx_mnt_id.to_be_bytes().to_vec()))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = file;
        Err(refused())
    }
}

pub(super) fn entry_name(bytes: &[u8]) -> Result<&str> {
    let name = std::str::from_utf8(bytes).map_err(|_| refused())?;
    bundle::valid_path(name)?;
    if name.contains('/') {
        return Err(refused());
    }
    Ok(name)
}
fn names(directory: &File, budget: &Budget) -> Result<Vec<String>> {
    // Reopen '.'; dup alone shares a directory's old enumeration offset.
    let independent = open(directory, ".", true)?;
    let fd = unsafe { libc::dup(independent.as_raw_fd()) };
    if fd < 0 {
        return Err(refused());
    }
    let dir = unsafe { libc::fdopendir(fd) };
    if dir.is_null() {
        unsafe { libc::close(fd) };
        return Err(refused());
    }
    struct Dir(*mut libc::DIR);
    impl Drop for Dir {
        fn drop(&mut self) {
            unsafe { libc::closedir(self.0) };
        }
    }
    let dir = Dir(dir);
    let mut names = BTreeSet::new();
    let mut aliases = BTreeSet::new();
    loop {
        budget.check()?;
        #[cfg(target_os = "macos")]
        unsafe {
            *libc::__error() = 0;
        }
        #[cfg(not(target_os = "macos"))]
        unsafe {
            *libc::__errno_location() = 0;
        }
        let entry = unsafe { libc::readdir(dir.0) };
        if entry.is_null() {
            if std::io::Error::last_os_error().raw_os_error() != Some(0) {
                return Err(refused());
            }
            break;
        }
        let bytes = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if bytes == b"." || bytes == b".." {
            continue;
        }
        if names.len() >= bundle::FILES_MAX + DIRECTORIES {
            return Err(limit());
        }
        let name = entry_name(bytes)?;
        if !names.insert(name.to_owned()) || !aliases.insert(name.to_ascii_lowercase()) {
            return Err(refused());
        }
    }
    Ok(names.into_iter().collect())
}

struct Root {
    anchor: File,
    components: Vec<(String, (u64, u64))>,
    directory: File,
}
impl Root {
    fn open(path: &Path, budget: &Budget) -> Result<Self> {
        let raw = path.as_os_str().as_bytes();
        let text = std::str::from_utf8(raw).map_err(|_| refused())?;
        if !path.is_absolute() || raw.len() > 4096 || text.chars().any(char::is_control) {
            return Err(refused());
        }
        let fd = unsafe {
            libc::open(
                c"/".as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            )
        };
        if fd < 0 {
            return Err(refused());
        }
        let anchor = unsafe { File::from_raw_fd(fd) };
        let mut directory = io(anchor.try_clone())?;
        let mut components = Vec::new();
        if text != "/" {
            for name in text[1..].split('/') {
                budget.check()?;
                if name.is_empty() || name == "." || name == ".." || components.len() >= 128 {
                    return Err(refused());
                }
                let before = at(&directory, name)?;
                if !before.directory() {
                    return Err(refused());
                }
                let next = open(&directory, name, true)?;
                if stamp(&next)?.identity() != before.identity() {
                    return Err(refused());
                }
                components.push((name.to_owned(), before.identity()));
                directory = next;
            }
        }
        Ok(Self {
            anchor,
            components,
            directory,
        })
    }
    fn verify(&self, budget: &Budget) -> Result<()> {
        let mut directory = io(self.anchor.try_clone())?;
        for (name, identity) in &self.components {
            budget.check()?;
            let before = at(&directory, name)?;
            if !before.directory() || before.identity() != *identity {
                return Err(refused());
            }
            let next = open(&directory, name, true)?;
            if stamp(&next)?.identity() != *identity {
                return Err(refused());
            }
            directory = next;
        }
        if stamp(&directory)?.identity() != stamp(&self.directory)?.identity() {
            return Err(refused());
        }
        Ok(())
    }
}

struct Walk<'a> {
    budget: &'a Budget,
    device: u64,
    mount: Mount,
    nodes: BTreeMap<String, Stamp>,
    directories: BTreeMap<String, Vec<String>>,
    identities: BTreeSet<(u64, u64)>,
    rows: Vec<(String, u32, Vec<u8>)>,
    bytes: usize,
}
impl Walk<'_> {
    fn check(&self, file: &File, expected: &Stamp) -> Result<()> {
        self.budget.check()?;
        if expected.dev != self.device
            || expected.mode & 0o7000 != 0
            || (!expected.directory() && (!expected.regular() || expected.links != 1))
            || stamp(file)? != *expected
            || mount(file)? != self.mount
        {
            return Err(refused());
        }
        supported_xattrs(file)
    }
    fn sample(&mut self, directory: &File, prefix: &str) -> Result<()> {
        if self.directories.len() >= DIRECTORIES {
            return Err(limit());
        }
        let before = stamp(directory)?;
        if !before.directory() || !self.identities.insert(before.identity()) {
            return Err(refused());
        }
        self.check(directory, &before)?;
        let entries = names(directory, self.budget)?;
        self.nodes.insert(prefix.into(), before.clone());
        self.directories.insert(prefix.into(), entries.clone());
        for name in entries {
            self.budget.check()?;
            let path = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            bundle::valid_path(&path)?;
            codeswitch_storage::screen_bytes(path.as_bytes()).map_err(persist)?;
            let entry = at(directory, &name)?;
            if !entry.directory() && !entry.regular() {
                return Err(refused());
            }
            #[cfg(test)]
            super::tests::mutate("before_open", &path);
            let mut child = open(directory, &name, entry.directory())?;
            self.check(&child, &entry)?;
            if entry.directory() {
                self.sample(&child, &path)?;
            } else {
                if self.rows.len() >= bundle::FILES_MAX {
                    return Err(limit());
                }
                if !self.identities.insert(entry.identity())
                    || entry.size < 0
                    || entry.size as u64 > bundle::FILE_MAX as u64
                {
                    return Err(refused());
                }
                let remaining = bundle::RAW_MAX.checked_sub(self.bytes).ok_or_else(limit)?;
                if entry.size as u64 > remaining as u64 {
                    return Err(limit());
                }
                let mut raw = Vec::with_capacity(entry.size as usize);
                // Heap storage avoids reserving 64 KiB in every recursive directory frame.
                let mut chunk = vec![0; CHUNK];
                loop {
                    self.budget.check()?;
                    let n = io(child.read(&mut chunk))?;
                    if n == 0 {
                        break;
                    }
                    let length = raw.len().checked_add(n).ok_or_else(limit)?;
                    if length > bundle::FILE_MAX || length > remaining {
                        return Err(limit());
                    }
                    raw.extend_from_slice(&chunk[..n]);
                }
                #[cfg(test)]
                super::tests::mutate("after_read", &path);
                self.check(&child, &entry)?;
                if raw.len() as u64 != entry.size as u64 || at(directory, &name)? != entry {
                    return Err(refused());
                }
                codeswitch_storage::screen_bytes(&raw).map_err(persist)?;
                self.bytes += raw.len();
                self.nodes.insert(path.clone(), entry.clone());
                self.rows.push((path, entry.mode & 0o777, raw));
            }
            if at(directory, &name)? != entry {
                return Err(refused());
            }
        }
        self.check(directory, &before)?;
        if names(directory, self.budget)? != self.directories[prefix] {
            return Err(refused());
        }
        Ok(())
    }
    fn verify(&self, directory: &File, prefix: &str) -> Result<()> {
        let expected = self.nodes.get(prefix).ok_or_else(refused)?;
        self.check(directory, expected)?;
        let entries = self.directories.get(prefix).ok_or_else(refused)?;
        if &names(directory, self.budget)? != entries {
            return Err(refused());
        }
        for name in entries {
            self.budget.check()?;
            let path = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            let expected = self.nodes.get(&path).ok_or_else(refused)?;
            if at(directory, name)? != *expected {
                return Err(refused());
            }
            let child = open(directory, name, expected.directory())?;
            self.check(&child, expected)?;
            if expected.directory() {
                self.verify(&child, &path)?;
            }
            if at(directory, name)? != *expected {
                return Err(refused());
            }
        }
        self.check(directory, expected)?;
        if &names(directory, self.budget)? != entries {
            return Err(refused());
        }
        Ok(())
    }
}

pub(super) fn capture(path: &Path) -> Result<CapturedSkillDirectory> {
    let budget = Budget(Instant::now());
    let root = Root::open(path, &budget)?;
    let mut walk = Walk {
        budget: &budget,
        device: stamp(&root.directory)?.dev,
        mount: mount(&root.directory)?,
        nodes: BTreeMap::new(),
        directories: BTreeMap::new(),
        identities: BTreeSet::new(),
        rows: Vec::new(),
        bytes: 0,
    };
    walk.sample(&root.directory, "")?;
    if walk.rows.is_empty() {
        return Err(refused());
    }
    #[cfg(test)]
    super::tests::mutate("before_final", "");
    root.verify(&budget)?;
    walk.verify(&root.directory, "")?;
    root.verify(&budget)?;
    let result = captured(walk.rows);
    budget.check()?;
    Ok(result)
}
