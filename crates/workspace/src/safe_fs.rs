use crate::{Error, Result};
use std::{
    ffi::CString,
    fs::{self, File, Metadata, OpenOptions},
    io::Read,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawFd, FromRawFd},
    },
    path::{Component, Path, PathBuf},
};

pub(crate) fn relative(path: &Path) -> Result<String> {
    let value = path
        .to_str()
        .ok_or_else(|| Error::UnsafePath("non-UTF8 path".into()))?;
    if path.components().count() > 128
        || value.is_empty()
        || value.len() > 4096
        || value.contains('\\')
        || value.contains(':')
        || value.chars().any(|c| {
            c.is_control()
                || matches!(c as u32, 0x2000..=0x200f | 0x202a..=0x202e | 0x2060..=0x206f | 0xfeff)
        })
    {
        return Err(Error::UnsafePath(value.into()));
    }
    // Reject spelling aliases as well as normalized traversal components.
    if value.split('/').any(|part| {
        part.is_empty()
            || part == "."
            || part == ".."
            || part
                .trim_end_matches([' ', '.'])
                .eq_ignore_ascii_case(".git")
    }) || !path
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(Error::UnsafePath(value.into()));
    }
    Ok(value.into())
}

pub(crate) fn identity(metadata: &Metadata) -> (u64, u64) {
    (metadata.dev(), metadata.ino())
}

fn stamp(metadata: &Metadata) -> (u64, u64, u64, i64, i64, i64, i64, u32) {
    (
        metadata.dev(),
        metadata.ino(),
        metadata.len(),
        metadata.mtime(),
        metadata.mtime_nsec(),
        metadata.ctime(),
        metadata.ctime_nsec(),
        metadata.mode(),
    )
}

pub(crate) struct Root {
    pub path: PathBuf,
    pub directory: File,
}

impl Root {
    pub fn open(path: &Path) -> Result<Self> {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(Error::UnsafePath(path.display().to_string()));
        }
        let path = path.canonicalize()?;
        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)?;
        if identity(&metadata) != identity(&directory.metadata()?) {
            return Err(Error::SourceChanged);
        }
        Ok(Self { path, directory })
    }

    pub fn verify(&self) -> Result<()> {
        let current = fs::symlink_metadata(&self.path)?;
        if !current.is_dir()
            || current.file_type().is_symlink()
            || identity(&current) != identity(&self.directory.metadata()?)
        {
            return Err(Error::SourceChanged);
        }
        Ok(())
    }

    fn parent(&self, path: &str) -> Result<(File, CString)> {
        relative(Path::new(path))?;
        let mut parts: Vec<_> = path.split('/').collect();
        let leaf =
            CString::new(parts.pop().unwrap()).map_err(|_| Error::UnsafePath(path.into()))?;
        let mut directory = self.directory.try_clone()?;
        for component in parts {
            let component = CString::new(component).map_err(|_| Error::UnsafePath(path.into()))?;
            let fd = unsafe {
                libc::openat(
                    directory.as_raw_fd(),
                    component.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            directory = unsafe { File::from_raw_fd(fd) };
        }
        Ok((directory, leaf))
    }

    pub fn read(&self, path: &str, limit: u64) -> Result<Option<(Vec<u8>, bool)>> {
        let (parent, leaf) = match self.parent(path) {
            Ok(value) => value,
            Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(None)
            }
            Err(error) => return Err(error),
        };
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                leaf.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            )
        };
        if fd < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::NotFound {
                return Ok(None);
            }
            return Err(error.into());
        }
        let mut file = unsafe { File::from_raw_fd(fd) };
        let before = file.metadata()?;
        if !before.is_file() {
            return Err(Error::Unsupported(format!("non-regular file: {path}")));
        }
        if before.len() > limit {
            return Err(Error::SizeLimit);
        }
        let mut bytes = Vec::with_capacity(before.len() as usize);
        (&mut file).take(limit + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit {
            return Err(Error::SizeLimit);
        }
        if stamp(&before) != stamp(&file.metadata()?) {
            return Err(Error::SourceChanged);
        }
        let (current_parent, current_leaf) = self.parent(path)?;
        let mut current = std::mem::MaybeUninit::<libc::stat>::uninit();
        if unsafe {
            libc::fstatat(
                current_parent.as_raw_fd(),
                current_leaf.as_ptr(),
                current.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            return Err(Error::SourceChanged);
        }
        let current = unsafe { current.assume_init() };
        if current.st_dev as u64 != before.dev() || current.st_ino != before.ino() {
            return Err(Error::SourceChanged);
        }
        Ok(Some((bytes, before.mode() & 0o111 != 0)))
    }

    pub fn publish_directory(
        &self,
        source_name: &std::ffi::OsStr,
        destination_name: &std::ffi::OsStr,
    ) -> Result<()> {
        self.verify()?;
        let source = CString::new(source_name.as_bytes())
            .map_err(|_| Error::UnsafePath("source name".into()))?;
        let destination = CString::new(destination_name.as_bytes())
            .map_err(|_| Error::UnsafePath("destination name".into()))?;
        #[cfg(target_os = "macos")]
        let result = unsafe {
            libc::renameatx_np(
                self.directory.as_raw_fd(),
                source.as_ptr(),
                self.directory.as_raw_fd(),
                destination.as_ptr(),
                libc::RENAME_EXCL,
            )
        };
        #[cfg(target_os = "linux")]
        let result = unsafe {
            libc::renameat2(
                self.directory.as_raw_fd(),
                source.as_ptr(),
                self.directory.as_raw_fd(),
                destination.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if result != 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                return Err(Error::DestinationExists);
            }
            return Err(error.into());
        }
        self.directory.sync_all()?;
        self.verify()?;
        Ok(())
    }
}
