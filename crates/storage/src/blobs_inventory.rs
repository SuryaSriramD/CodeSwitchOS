//! Read-only, retained-directory enumeration. Entries are observations, never
//! ownership/absence certificates or permission to delete physical content.
use super::*;
use std::{
    ffi::CString,
    fs::{File, Metadata},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
};
const INSPECT_BYTES: u64 = 8 * 1024 * 1024;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Identity {
    device: u64,
    inode: u64,
    length: u64,
    links: u64,
    uid: u32,
    mode: u32,
    mtime: i64,
    mtime_ns: i64,
    ctime: i64,
    ctime_ns: i64,
}
fn identity(m: &Metadata) -> Identity {
    Identity {
        device: m.dev(),
        inode: m.ino(),
        length: m.len(),
        links: m.nlink(),
        uid: m.uid(),
        mode: m.mode(),
        mtime: m.mtime(),
        mtime_ns: m.mtime_nsec(),
        ctime: m.ctime(),
        ctime_ns: m.ctime_nsec(),
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Outcome {
    UnrecognizedName,
    UnsupportedEntry,
    LinkedOrForeign,
    MalformedEnvelope,
    Oversize,
    AuthenticationFailed,
    Authenticated,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Entry {
    pub(crate) name_digest: String,
    pub(crate) reference: Option<BlobRef>,
    pub(crate) outcome: Outcome,
}
impl Entry {
    pub(crate) fn validate(&self) -> Result<()> {
        let hash = |s: &str| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        if !hash(&self.name_digest)
            || self
                .reference
                .as_ref()
                .is_some_and(|r| !hash(&r.hash) || r.size > MAX_BLOB_BYTES as u64)
            || (self.outcome == Outcome::Authenticated
                && self
                    .reference
                    .as_ref()
                    .is_none_or(|r| r.size > INSPECT_BYTES))
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
}
struct Entries {
    directory: std::ptr::NonNull<libc::DIR>,
}
// The DIR allocation and descriptor have one exclusive owner. All accesses
// require &mut self; no borrowed dirent survives next_name or crosses threads.
unsafe impl Send for Entries {}
impl Drop for Entries {
    fn drop(&mut self) {
        unsafe { libc::closedir(self.directory.as_ptr()) };
    }
}
impl Entries {
    fn new(directory: &File) -> Result<Self> {
        let duplicate = unsafe { libc::fcntl(directory.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
        if duplicate < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let handle = unsafe { libc::fdopendir(duplicate) };
        let Some(directory) = std::ptr::NonNull::new(handle) else {
            let error = std::io::Error::last_os_error();
            unsafe { libc::close(duplicate) };
            return Err(error.into());
        };
        Ok(Self { directory })
    }
    fn next_name(&mut self) -> Result<Option<Vec<u8>>> {
        // readdir uses errno to distinguish EOF from an I/O failure. Platforms
        // without a qualified errno ABI refuse before traversing any entry.
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
        unsafe {
            *libc::__error() = 0;
        }
        #[cfg(any(target_os = "linux", target_os = "android"))]
        unsafe {
            *libc::__errno_location() = 0;
        }
        #[cfg(not(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "linux",
            target_os = "android"
        )))]
        return Err(Error::InvalidInput);
        let selected = unsafe { libc::readdir(self.directory.as_ptr()) };
        if selected.is_null() {
            let error = std::io::Error::last_os_error();
            return if error.raw_os_error() == Some(0) {
                Ok(None)
            } else {
                Err(error.into())
            };
        }
        let name = unsafe { std::ffi::CStr::from_ptr((*selected).d_name.as_ptr()) }.to_bytes();
        if name.len() > 255 {
            return Err(Error::IntegrityFailed);
        }
        Ok(Some(name.to_vec()))
    }
}
pub(crate) struct Inventory {
    root: PathBuf,
    directory: File,
    entries: Entries,
    identity: Identity,
    done: bool,
}
impl BlobStore {
    /// The fresh archive proof covers this actual application's blob directory,
    /// never a convenient empty directory supplied from a different copy.
    pub(crate) fn validate_fresh_archive_location(
        &self,
        store: &crate::Store,
        dispatch: &crate::DispatchGuard<'_>,
    ) -> Result<()> {
        store.validate_dispatch_guard(dispatch)?;
        let (database, _, _) = store.dispatch_gate.backup_database_identity(dispatch)?;
        let expected = database
            .parent()
            .ok_or(Error::IntegrityFailed)?
            .join("blobs");
        let leaf = self.root.file_name().ok_or(Error::InvalidInput)?;
        let actual = fs::canonicalize(self.root.parent().unwrap_or(Path::new(".")))?.join(leaf);
        if actual != expected {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
    pub(crate) fn open_inventory(&self, key: &[u8; 32]) -> Result<Inventory> {
        self.validate_application_key(key)?;
        let leaf = self.root.file_name().ok_or(Error::InvalidInput)?;
        let root = fs::canonicalize(self.root.parent().unwrap_or(Path::new(".")))?.join(leaf);
        let directory = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_DIRECTORY)
            .open(&root)?;
        let metadata = directory.metadata()?;
        if !metadata.is_dir()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.mode() & 0o077 != 0
        {
            return Err(Error::IntegrityFailed);
        }
        let captured = identity(&metadata);
        let entries = Entries::new(&directory)?;
        let inventory = Inventory {
            root,
            directory,
            entries,
            identity: captured,
            done: false,
        };
        inventory.verify()?;
        Ok(inventory)
    }
}
impl Inventory {
    pub(crate) fn binding(&self) -> Result<String> {
        self.verify()?;
        Ok(hex::encode(Sha256::digest(serde_json::to_vec(
            &self.identity,
        )?)))
    }
    fn verify(&self) -> Result<()> {
        let named = fs::symlink_metadata(&self.root)?;
        if named.file_type().is_symlink()
            || !named.is_dir()
            || identity(&named) != self.identity
            || identity(&self.directory.metadata()?) != self.identity
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
    pub(crate) fn next(
        &mut self,
        key: &[u8; 32],
        charge: &mut impl FnMut(usize) -> Result<()>,
    ) -> Result<Option<Entry>> {
        if self.done {
            return Err(Error::InvalidInput);
        }
        self.verify()?;
        charge(1024)?;
        let mut selected = None;
        // A POSIX directory has at most one dot and one dot-dot entry. Do not
        // permit an unusual filesystem to make this bounded step skip forever.
        for _ in 0..3 {
            let Some(name) = self.entries.next_name()? else {
                self.verify()?;
                self.done = true;
                return Ok(None);
            };
            if name != b"." && name != b".." {
                selected = Some(name);
                break;
            }
        }
        let selected = selected.ok_or(Error::IntegrityFailed)?;
        let raw = selected.as_slice();
        if raw.is_empty() || raw.len() > 255 || raw.contains(&b'/') {
            return Err(Error::IntegrityFailed);
        }
        charge(raw.len())?;
        let name_digest = hex::encode(Sha256::digest(raw));
        let hash = std::str::from_utf8(raw)
            .ok()
            .and_then(|s| s.strip_suffix(".blob"))
            .filter(|s| {
                s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            });
        let Some(hash) = hash else {
            self.verify()?;
            return Ok(Some(Entry {
                name_digest,
                reference: None,
                outcome: Outcome::UnrecognizedName,
            }));
        };
        let leaf = CString::new(raw).map_err(|_| Error::IntegrityFailed)?;
        // Inspect without opening a device/FIFO. A racing replacement is still
        // checked through the opened descriptor; no nonregular content is read.
        let mut before_open = std::mem::MaybeUninit::<libc::stat>::uninit();
        if unsafe {
            libc::fstatat(
                self.directory.as_raw_fd(),
                leaf.as_ptr(),
                before_open.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
        let before_open = unsafe { before_open.assume_init() };
        if before_open.st_mode & libc::S_IFMT != libc::S_IFREG {
            self.verify()?;
            return Ok(Some(Entry {
                name_digest,
                reference: None,
                outcome: Outcome::UnsupportedEntry,
            }));
        }
        // A held directory is the only child namespace. Nonblocking/no-follow
        // prevents named pipes and symlinks from becoming arbitrary reads.
        let fd = unsafe {
            libc::openat(
                self.directory.as_raw_fd(),
                leaf.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            )
        };
        if fd < 0 {
            let error = std::io::Error::last_os_error();
            self.verify()?;
            if matches!(
                error.raw_os_error(),
                Some(libc::ELOOP | libc::ENXIO | libc::ENODEV)
            ) {
                return Ok(Some(Entry {
                    name_digest,
                    reference: None,
                    outcome: Outcome::UnsupportedEntry,
                }));
            }
            return Err(error.into());
        }
        let mut file = unsafe { File::from_raw_fd(fd) };
        let metadata = file.metadata()?;
        let before = identity(&metadata);
        if u128::from(metadata.dev()) != before_open.st_dev as u128
            || u128::from(metadata.ino()) != before_open.st_ino as u128
        {
            return Err(Error::IntegrityFailed);
        }
        let outcome = if !metadata.is_file() {
            Outcome::UnsupportedEntry
        } else if metadata.nlink() != 1 || metadata.uid() != unsafe { libc::geteuid() } {
            Outcome::LinkedOrForeign
        } else if metadata.len() < 36 {
            Outcome::MalformedEnvelope
        } else if metadata.len() > INSPECT_BYTES + 36 {
            Outcome::Oversize
        } else {
            let size = usize::try_from(metadata.len()).map_err(|_| Error::InvalidInput)?;
            charge(
                size.checked_mul(3)
                    .and_then(|n| n.checked_add(1024))
                    .ok_or(Error::InvalidInput)?,
            )?;
            let mut bytes = Zeroizing::new(Vec::with_capacity(size));
            (&mut file)
                .take(metadata.len() + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() != size {
                return Err(Error::IntegrityFailed);
            }
            match super::authenticate_backup_ciphertext(key, hash, &bytes) {
                Ok(_) => Outcome::Authenticated,
                Err(Error::BlobAuthenticationFailed) => Outcome::AuthenticationFailed,
                Err(error) => return Err(error),
            }
        };
        if before != identity(&file.metadata()?) {
            return Err(Error::IntegrityFailed);
        }
        self.verify()?;
        charge(0)?;
        let reference =
            if metadata.is_file() && (36..=MAX_BLOB_BYTES as u64 + 36).contains(&metadata.len()) {
                Some(BlobRef {
                    hash: hash.into(),
                    size: metadata.len() - 36,
                })
            } else {
                None
            };
        let entry = Entry {
            name_digest,
            reference,
            outcome,
        };
        entry.validate()?;
        Ok(Some(entry))
    }
}

#[cfg(test)]
#[path = "blobs_inventory_tests.rs"]
mod tests;
