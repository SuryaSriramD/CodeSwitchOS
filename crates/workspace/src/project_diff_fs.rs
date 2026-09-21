//! Descriptor-relative directory traversal and bounded local ignore rules.
use super::*;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use std::{
    ffi::{CStr, CString},
    fs::{File, Metadata},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::MetadataExt,
    },
};

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub(super) struct Stamp {
    dev: u64,
    ino: u64,
    size: u64,
    mode: u32,
    mtime: i64,
    mtime_ns: i64,
    ctime: i64,
    ctime_ns: i64,
}
fn stamp(m: &Metadata) -> Stamp {
    Stamp {
        dev: m.dev(),
        ino: m.ino(),
        size: m.len(),
        mode: m.mode(),
        mtime: m.mtime(),
        mtime_ns: m.mtime_nsec(),
        ctime: m.ctime(),
        ctime_ns: m.ctime_nsec(),
    }
}
fn child(parent: &File, name: &str) -> Result<File> {
    let name = CString::new(name).map_err(|_| Error::Integrity)?;
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}
fn metadata_at(parent: &File, name: &str) -> Result<Stamp> {
    let name = CString::new(name).map_err(|_| Error::Integrity)?;
    let mut value = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            value.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    let v = unsafe { value.assume_init() };
    #[cfg(target_os = "macos")]
    let (mtime_ns, ctime_ns) = (v.st_mtime_nsec, v.st_ctime_nsec);
    #[cfg(not(target_os = "macos"))]
    let (mtime_ns, ctime_ns) = (v.st_mtime_nsec, v.st_ctime_nsec);
    Ok(Stamp {
        dev: v.st_dev as u64,
        ino: v.st_ino,
        size: v.st_size as u64,
        mode: v.st_mode as u32,
        mtime: v.st_mtime,
        mtime_ns,
        ctime: v.st_ctime,
        ctime_ns,
    })
}
fn names(directory: &File, limit: usize) -> Result<Vec<String>> {
    // dup shares the seek offset; reopen '.' relative to the held directory for
    // a separate file description on each pass.
    let independent = child(directory, ".")?;
    let fd = unsafe { libc::dup(independent.as_raw_fd()) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let dir = unsafe { libc::fdopendir(fd) };
    if dir.is_null() {
        unsafe { libc::close(fd) };
        return Err(std::io::Error::last_os_error().into());
    }
    struct Dir(*mut libc::DIR);
    impl Drop for Dir {
        fn drop(&mut self) {
            unsafe { libc::closedir(self.0) };
        }
    }
    let dir = Dir(dir);
    let mut result = Vec::new();
    loop {
        // errno must be reset to distinguish EOF from a failed directory read.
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
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() != Some(0) {
                return Err(error.into());
            }
            break;
        }
        let bytes = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if bytes == b"." || bytes == b".." {
            continue;
        }
        if result.len() >= limit {
            return Err(Error::SizeLimit);
        }
        // Lossy display paths never become lookup identities.
        let value = std::str::from_utf8(bytes)
            .map_err(|_| Error::Unsupported("Non-UTF8 paths cannot be inspected".into()))?;
        result.push(value.to_owned());
    }
    result.sort();
    Ok(result)
}
fn file_type(s: &Stamp) -> u32 {
    s.mode & libc::S_IFMT as u32
}

pub(super) fn metadata(root: &Root, limits: ProjectDiffLimits) -> Result<BTreeMap<String, Stamp>> {
    let mut result = BTreeMap::new();
    fn walk(
        dir: &File,
        prefix: &str,
        out: &mut BTreeMap<String, Stamp>,
        cap: usize,
        enumerated: &mut usize,
    ) -> Result<()> {
        if prefix.split('/').count() > 128 {
            return Err(Error::SizeLimit);
        }
        let children = names(dir, cap.saturating_sub(*enumerated))?;
        *enumerated += children.len();
        for name in children {
            let path = format!("{prefix}{name}");
            safe_fs::relative(Path::new(&path))?;
            if out.len() >= cap {
                return Err(Error::SizeLimit);
            }
            let before = metadata_at(dir, &name)?;
            if file_type(&before) == libc::S_IFDIR as u32 {
                let next = child(dir, &name)?;
                walk(&next, &format!("{path}/"), out, cap, enumerated)?;
            } else if file_type(&before) != libc::S_IFREG as u32 {
                return Err(Error::Unsupported(
                    "Git metadata contains a symlink or special file".into(),
                ));
            }
            if metadata_at(dir, &name)? != before {
                return Err(Error::SourceChanged);
            }
            out.insert(path, before);
        }
        Ok(())
    }
    walk(
        &root.directory,
        "",
        &mut result,
        limits.max_paths.saturating_mul(2),
        &mut 0,
    )?;
    root.verify()?;
    let mut total = 0u64;
    for entry in result.values() {
        if file_type(entry) == libc::S_IFREG as u32 {
            if entry.size > 64 * 1024 * 1024 {
                return Err(Error::SizeLimit);
            }
            total = total.checked_add(entry.size).ok_or(Error::SizeLimit)?;
            if total > 256 * 1024 * 1024 {
                return Err(Error::SizeLimit);
            }
        }
    }
    Ok(result)
}
pub(super) struct Work {
    pub files: BTreeMap<String, Working>,
    pub directories: BTreeMap<String, Stamp>,
    pub rules: BTreeMap<String, String>,
    pub visited: usize,
}
struct Walker<'a> {
    root: &'a Root,
    tracked: &'a BTreeSet<String>,
    gitlinks: &'a BTreeSet<String>,
    limits: ProjectDiffLimits,
    total: u64,
    result: Work,
}
impl Walker<'_> {
    fn rule(&mut self, relative: &str, base: &str) -> Result<Option<Gitignore>> {
        let Some((bytes, _)) = self.root.read(relative, 64 * 1024)? else {
            return Ok(None);
        };
        self.total += bytes.len() as u64;
        if self.total > self.limits.max_total_bytes {
            return Err(Error::SizeLimit);
        }
        self.result.rules.insert(relative.into(), hash(&bytes));
        let text = std::str::from_utf8(&bytes)
            .map_err(|_| Error::Unsupported("Ignore rules must be UTF-8".into()))?;
        let mut builder = GitignoreBuilder::new(self.root.path.join(base));
        for line in text.lines() {
            builder
                .add_line(None, line)
                .map_err(|_| Error::Unsupported("Unsupported local ignore pattern".into()))?;
        }
        Ok(Some(builder.build().map_err(|_| {
            Error::Unsupported("Unsupported local ignore pattern".into())
        })?))
    }
    fn walk(
        &mut self,
        dir: &File,
        prefix: &str,
        rules: &mut Vec<Gitignore>,
        excluded_parent: bool,
    ) -> Result<()> {
        if prefix.split('/').count() > 128 {
            return Err(Error::SizeLimit);
        }
        let before = stamp(&dir.metadata()?);
        let count = rules.len();
        if !excluded_parent {
            if let Some(rule) = self.rule(&format!("{prefix}.gitignore"), prefix)? {
                rules.push(rule);
            }
        }
        let children = names(
            dir,
            self.limits.max_paths.saturating_sub(self.result.visited),
        )?;
        self.result.visited += children.len();
        for name in children {
            if name.eq_ignore_ascii_case(".git") {
                continue;
            }
            let path = format!("{prefix}{name}");
            safe_fs::relative(Path::new(&path))?;
            let observed = metadata_at(dir, &name)?;
            let directory = file_type(&observed) == libc::S_IFDIR as u32;
            let absolute = self.root.path.join(&path);
            let mut ignored = excluded_parent;
            for rule in rules.iter().filter(|_| !excluded_parent) {
                let matched = rule.matched(&absolute, directory);
                if matched.is_ignore() {
                    ignored = true;
                } else if matched.is_whitelist() {
                    ignored = false;
                }
            }
            let tracked = self.tracked.contains(&path)
                || directory
                    && self
                        .tracked
                        .range(format!("{path}/")..)
                        .next()
                        .is_some_and(|p| p.starts_with(&format!("{path}/")));
            if ignored && !tracked {
                continue;
            }
            if directory {
                let next = child(dir, &name)?;
                let nested_repository = match metadata_at(&next, ".git") {
                    Ok(_) => true,
                    Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => false,
                    Err(e) => return Err(e),
                };
                if self.gitlinks.contains(&path) || nested_repository {
                    self.result.files.insert(
                        path,
                        Working {
                            descriptor: None,
                            bytes: 0,
                            content: ProjectDiffContent::UnsafePath,
                            stamp: observed,
                        },
                    );
                    continue;
                }
                self.walk(&next, &format!("{path}/"), rules, ignored)?;
                if metadata_at(dir, &name)? != observed {
                    return Err(Error::SourceChanged);
                }
                self.result.directories.insert(path, observed);
            } else {
                let (descriptor, kind) = if file_type(&observed) != libc::S_IFREG as u32 {
                    (None, ProjectDiffContent::UnsafePath)
                } else if observed.size > self.limits.max_file_bytes {
                    (None, ProjectDiffContent::TooLarge)
                } else {
                    self.total += observed.size;
                    if self.total > self.limits.max_total_bytes {
                        return Err(Error::SizeLimit);
                    }
                    let (bytes, executable) = self
                        .root
                        .read(&path, self.limits.max_file_bytes)?
                        .ok_or(Error::SourceChanged)?;
                    (
                        Some(Descriptor {
                            oid: Oid::hash_object(ObjectType::Blob, &bytes)?.to_string(),
                            mode: if executable { 0o100755 } else { 0o100644 },
                        }),
                        content(&bytes),
                    )
                };
                if metadata_at(dir, &name)? != observed {
                    return Err(Error::SourceChanged);
                }
                self.result.files.insert(
                    path,
                    Working {
                        descriptor,
                        bytes: observed.size,
                        content: kind,
                        stamp: observed,
                    },
                );
            }
        }
        rules.truncate(count);
        if stamp(&dir.metadata()?) != before {
            return Err(Error::SourceChanged);
        }
        Ok(())
    }
}
pub(super) fn working(
    root: &Root,
    git: &Root,
    tracked: &BTreeSet<String>,
    gitlinks: &BTreeSet<String>,
    limits: ProjectDiffLimits,
) -> Result<Work> {
    let mut walker = Walker {
        root,
        tracked,
        gitlinks,
        limits,
        total: 0,
        result: Work {
            files: BTreeMap::new(),
            directories: BTreeMap::new(),
            rules: BTreeMap::new(),
            visited: 0,
        },
    };
    let mut rules = Vec::new();
    if let Some((bytes, _)) = git.read("info/exclude", 64 * 1024)? {
        walker
            .result
            .rules
            .insert(".git/info/exclude".into(), hash(&bytes));
        let mut builder = GitignoreBuilder::new(&root.path);
        for line in std::str::from_utf8(&bytes)
            .map_err(|_| Error::Integrity)?
            .lines()
        {
            builder
                .add_line(None, line)
                .map_err(|_| Error::Unsupported("Unsupported local exclude pattern".into()))?;
        }
        rules.push(
            builder
                .build()
                .map_err(|_| Error::Unsupported("Unsupported local exclude pattern".into()))?,
        );
    }
    walker.walk(&root.directory, "", &mut rules, false)?;
    // A tracked descendant behind a replaced symlink/file parent is unavailable,
    // not a deletion. Never traverse the replacement to infer its contents.
    for path in tracked {
        if walker.result.files.contains_key(path) {
            continue;
        }
        for (at, _) in path.match_indices('/') {
            if let Some(parent) = walker.result.files.get(&path[..at]).cloned() {
                walker.result.files.insert(
                    path.clone(),
                    Working {
                        descriptor: None,
                        bytes: 0,
                        content: ProjectDiffContent::UnsafePath,
                        stamp: parent.stamp,
                    },
                );
                break;
            }
        }
    }
    root.verify()?;
    Ok(walker.result)
}
