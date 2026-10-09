//! Offline encrypted database, blobs and private managed-copy recovery.
#[path = "backup_activation.rs"]
mod activation;
#[path = "backup_upgrade.rs"]
mod upgrade;
pub use upgrade::{
    open_with_upgrade_backup, open_with_upgrade_backup_observed, UpgradeBackup, UpgradeStage,
};
#[path = "backup_live_source.rs"]
mod live_source;
pub use live_source::{
    CurrentReleaseBase, RetainedApplicationLock, RetainedApplicationLockLease, UpgradeBackupLocks,
    UpgradeBackupSource, VerifiedUpgradeBackup,
};
#[path = "backup_retention.rs"]
mod retention;
pub use retention::{RestoredCopyLocation, RestoredGeneration};
#[path = "backup_managed.rs"]
mod managed;
#[path = "backup_workspaces.rs"]
mod workspaces;
use crate::{backup_codec as codec, blobs::authenticate_backup_ciphertext, Error};
pub use activation::{active_store_path, ActiveStore};
pub use codec::ManagedRootKind;
use codec::{Attempt, AttemptKind, BlobRecord, FileRecord, Identity, Manifest, Page};
pub use managed::{
    ManagedRootCoverage, RestoredArtifactLocation, RestoredDirectoryCursor, RestoredDirectoryEntry,
    RestoredDirectoryPage, RestoredEntryKind, RestoredRootMapping,
};
use rusqlite::{backup::StepResult, Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{CString, OsStr},
    fs::{self, File, Metadata, OpenOptions},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant},
};
use uuid::Uuid;
use zeroize::Zeroizing;

pub type BackupResult<T> = std::result::Result<T, BackupError>;
#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error(transparent)]
    Storage(#[from] Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("original backup operation was stopped or its deadline expired")]
    Interrupted,
    #[error("application.lock is held by another owner")]
    Busy,
    #[error("retained source or destination changed")]
    Drift,
    #[error("backup metadata or physical contents do not authenticate")]
    InvalidPackage,
    #[error("backup operation or format resource limit exceeded")]
    LimitExceeded,
    #[error("original attempt already exists at {path}; inspect it instead of recapturing")]
    IncompleteAttempt { path: PathBuf },
    #[error("legacy managed data exists outside workspaces; reconcile peer-integrations or learning-evaluations before backing up")]
    UncoveredManagedData,
    #[error("destination already exists; it will not be replaced")]
    DestinationExists,
}
impl From<rusqlite::Error> for BackupError {
    fn from(value: rusqlite::Error) -> Self {
        Self::Storage(Error::Database(value))
    }
}

/// Sticky cancellation of one operation. It is neither a lifecycle proof nor an owner.
#[derive(Clone, Default)]
pub struct BackupStop(Arc<AtomicBool>);
impl BackupStop {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}
#[derive(Debug, Clone, Copy)]
pub struct BackupLimits {
    pub max_blobs: u64,
    pub max_database_bytes: u64,
    pub max_ciphertext_bytes: u64,
}
impl Default for BackupLimits {
    fn default() -> Self {
        Self {
            max_blobs: codec::MAX_BLOBS,
            max_database_bytes: 256 << 30,
            max_ciphertext_bytes: codec::MAX_CIPHERTEXT_BYTES,
        }
    }
}
#[derive(Clone)]
pub struct BackupOptions {
    pub stop: BackupStop,
    pub timeout: Duration,
    pub limits: BackupLimits,
}
impl Default for BackupOptions {
    fn default() -> Self {
        Self {
            stop: BackupStop::new(),
            timeout: Duration::from_secs(300),
            limits: BackupLimits::default(),
        }
    }
}
// Cloning retains the exact original deadline and sticky Stop, never renews it.
#[derive(Clone)]
struct Budget {
    stop: BackupStop,
    deadline: Instant,
    limits: BackupLimits,
}
impl Budget {
    fn new(options: BackupOptions) -> BackupResult<Self> {
        if options.timeout.is_zero()
            || options.timeout > Duration::from_secs(24 * 60 * 60)
            || options.limits.max_blobs > codec::MAX_BLOBS
            || options.limits.max_database_bytes == 0
            || options.limits.max_database_bytes > codec::MAX_DATABASE_BYTES
            || options.limits.max_ciphertext_bytes > codec::MAX_CIPHERTEXT_BYTES
        {
            return Err(BackupError::LimitExceeded);
        }
        let value = Self {
            stop: options.stop,
            deadline: Instant::now() + options.timeout,
            limits: options.limits,
        };
        value.check()?;
        Ok(value)
    }
    fn check(&self) -> BackupResult<()> {
        if self.stop.is_cancelled() || Instant::now() >= self.deadline {
            Err(BackupError::Interrupted)
        } else {
            Ok(())
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackupSummary {
    #[serde(with = "codec::uuid_serde")]
    pub request_id: Uuid,
    pub database_bytes: u64,
    pub database_sha256: String,
    pub schema_version: u64,
    pub blob_count: u64,
    pub ciphertext_bytes: u64,
    pub managed_workspace_contents_included: bool,
    pub key_recovery_included: bool,
    pub execution_available: bool,
    pub format_version: u32,
    pub managed_roots: Vec<ManagedRootCoverage>,
}
impl From<&Manifest> for BackupSummary {
    fn from(m: &Manifest) -> Self {
        Self {
            request_id: m.request_id,
            database_bytes: m.database.bytes,
            database_sha256: m.database.sha256.clone(),
            schema_version: m.schema_version,
            blob_count: m.blob_count,
            ciphertext_bytes: m.ciphertext_bytes,
            managed_workspace_contents_included: m.managed_workspace_contents_included,
            key_recovery_included: false,
            execution_available: false,
            format_version: m.version,
            managed_roots: managed::coverage(m),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RestoredBackup {
    #[serde(with = "codec::uuid_serde")]
    pub request_id: Uuid,
    pub backup: BackupSummary,
    pub directory: PathBuf,
    pub execution_available: bool,
}
/// Data about a retained attempt only. This cannot resume work or recover an owner.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackupAttempt {
    #[serde(with = "codec::uuid_serde")]
    pub request_id: Uuid,
    pub destination: PathBuf,
    pub restoration: bool,
    pub published: bool,
    pub backup: Option<BackupSummary>,
}

fn identity(m: &Metadata) -> Identity {
    Identity {
        device: m.dev(),
        inode: m.ino(),
    }
}
fn name(value: &OsStr) -> BackupResult<CString> {
    if value.as_bytes().is_empty() || value.as_bytes().contains(&b'/') {
        return Err(BackupError::InvalidPackage);
    }
    CString::new(value.as_bytes()).map_err(|_| BackupError::InvalidPackage)
}
fn regular(file: &File) -> BackupResult<Metadata> {
    let m = file.metadata()?;
    if !m.is_file() || m.nlink() != 1 || m.uid() != unsafe { libc::geteuid() } {
        return Err(BackupError::InvalidPackage);
    }
    Ok(m)
}
fn at(dir: &File, leaf: &OsStr, flags: i32) -> BackupResult<File> {
    let leaf = name(leaf)?;
    // A retained directory supplies the only namespace; never follow a leaf symlink.
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            leaf.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            0o600,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}
struct Directory {
    path: PathBuf,
    file: File,
    id: Identity,
}
impl Directory {
    fn retained_clone(&self) -> BackupResult<Self> {
        self.verify()?;
        let value = Self {
            path: self.path.clone(),
            file: self.file.try_clone()?,
            id: self.id.clone(),
        };
        value.verify()?;
        Ok(value)
    }
    fn open(path: &Path) -> BackupResult<Self> {
        let leaf = path.file_name().ok_or(BackupError::InvalidPackage)?;
        let parent = fs::canonicalize(path.parent().unwrap_or(Path::new(".")))?;
        let path = parent.join(leaf);
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_DIRECTORY)
            .open(&path)?;
        Self::from_file(path, file)
    }
    fn from_file(path: PathBuf, file: File) -> BackupResult<Self> {
        if path.to_str().is_none() || path.as_os_str().as_bytes().len() > 4096 {
            return Err(BackupError::InvalidPackage);
        }
        let m = file.metadata()?;
        if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 {
            return Err(BackupError::InvalidPackage);
        }
        Ok(Self {
            path,
            file,
            id: identity(&m),
        })
    }
    fn verify(&self) -> BackupResult<()> {
        let m = fs::symlink_metadata(&self.path).map_err(|_| BackupError::Drift)?;
        let held = self.file.metadata()?;
        let uid = unsafe { libc::geteuid() };
        if !m.is_dir()
            || m.file_type().is_symlink()
            || identity(&m) != self.id
            || identity(&held) != self.id
            || m.uid() != uid
            || held.uid() != uid
            || m.mode() & 0o077 != 0
            || held.mode() & 0o077 != 0
        {
            return Err(BackupError::Drift);
        }
        Ok(())
    }
    fn child(&self, leaf: &str) -> BackupResult<Self> {
        self.verify()?;
        let file = at(
            &self.file,
            OsStr::new(leaf),
            libc::O_RDONLY | libc::O_DIRECTORY,
        )?;
        let value = Self::from_file(self.path.join(leaf), file)?;
        self.verify()?;
        Ok(value)
    }
    fn create_dir(&self, leaf: &str) -> BackupResult<Self> {
        self.verify()?;
        let c = name(OsStr::new(leaf))?;
        if unsafe { libc::mkdirat(self.file.as_raw_fd(), c.as_ptr(), 0o700) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        self.file.sync_all()?;
        self.child(leaf)
    }
    fn read(&self, leaf: &str) -> BackupResult<File> {
        self.verify()?;
        let file = at(&self.file, OsStr::new(leaf), libc::O_RDONLY)?;
        regular(&file)?;
        self.verify()?;
        Ok(file)
    }
    fn create(&self, leaf: &str) -> BackupResult<File> {
        self.verify()?;
        let file = at(
            &self.file,
            OsStr::new(leaf),
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
        )?;
        regular(&file)?;
        self.verify()?;
        Ok(file)
    }
    fn write(&self, leaf: &str, bytes: &[u8], budget: &Budget) -> BackupResult<()> {
        let mut file = self.create(leaf)?;
        for chunk in bytes.chunks(1024 * 1024) {
            budget.check()?;
            file.write_all(chunk)?;
        }
        file.sync_all()?;
        self.verify()?;
        self.file.sync_all()?;
        budget.check()
    }
    fn names(&self, max: usize, budget: &Budget) -> BackupResult<BTreeSet<String>> {
        self.verify()?;
        let before = self.file.metadata()?;
        let mut result = BTreeSet::new();
        for entry in fs::read_dir(&self.path)? {
            budget.check()?;
            let entry = entry?;
            let value = entry
                .file_name()
                .into_string()
                .map_err(|_| BackupError::InvalidPackage)?;
            if result.len() >= max || !result.insert(value) {
                return Err(BackupError::LimitExceeded);
            }
        }
        self.verify()?;
        let after = self.file.metadata()?;
        if (
            before.mtime(),
            before.mtime_nsec(),
            before.ctime(),
            before.ctime_nsec(),
        ) != (
            after.mtime(),
            after.mtime_nsec(),
            after.ctime(),
            after.ctime_nsec(),
        ) {
            return Err(BackupError::Drift);
        }
        Ok(result)
    }
}

/// All SQLite VM work shares the original deadline, including integrity PRAGMAs.
/// The scoped watcher is joined before returning; it never outlives this call.
fn sql<T>(
    connection: &Connection,
    budget: &Budget,
    work: impl FnOnce() -> BackupResult<T>,
) -> BackupResult<T> {
    interrupted(vec![connection.get_interrupt_handle()], budget, work)
}
fn interrupted<T>(
    handles: Vec<rusqlite::InterruptHandle>,
    budget: &Budget,
    work: impl FnOnce() -> BackupResult<T>,
) -> BackupResult<T> {
    budget.check()?;
    std::thread::scope(|scope| {
        // These endpoints are scope-local: unwinding work drops the sender before
        // the scoped join, immediately waking the watcher instead of waiting for
        // the (potentially day-long) operation deadline.
        let (done, waiter) = mpsc::channel();
        scope.spawn(move || loop {
            let interrupted = budget.check().is_err();
            if interrupted {
                // sqlite3_interrupt while idle does not cancel a later statement.
                // Retain the watcher through all statements in work, repeating
                // the same original cancellation until the scope is complete.
                for handle in &handles {
                    handle.interrupt();
                }
            }
            let remaining = if interrupted {
                Duration::from_millis(10)
            } else {
                budget
                    .deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(10))
            };
            match waiter.recv_timeout(remaining) {
                Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        });
        let result = work();
        let _ = done.send(());
        budget.check()?;
        result
    })
}

fn keyed(
    path: &Path,
    key: &[u8; 32],
    read_only: bool,
    budget: &Budget,
) -> BackupResult<Connection> {
    budget.check()?;
    let flags = if read_only {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    };
    let connection = Connection::open_with_flags(
        path,
        flags | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    sql(&connection, budget, || {
        crate::configure_keyed(&connection, key)?;
        connection.busy_timeout(Duration::from_millis(50))?;
        Ok(())
    })?;
    Ok(connection)
}
fn verify_database(connection: &Connection, key: &[u8; 32], budget: &Budget) -> BackupResult<u64> {
    sql(connection, budget, || {
        crate::verify_schema(connection, key)?;
        crate::check_integrity(connection)?;
        Ok(connection.query_row("PRAGMA user_version", [], |row| row.get::<_, u64>(0))?)
    })
}
fn version(connection: &Connection, budget: &Budget) -> BackupResult<u64> {
    sql(connection, budget, || {
        Ok(connection.query_row("PRAGMA data_version", [], |row| row.get::<_, u64>(0))?)
    })
}
fn copy_database(
    source: &Connection,
    target_dir: &Directory,
    key: &[u8; 32],
    budget: &Budget,
) -> BackupResult<FileRecord> {
    let source_bytes = sql(source, budget, || {
        let pages: u64 = source.query_row("PRAGMA page_count", [], |row| row.get(0))?;
        // SQLCipher overrides page_size with a TEXT result for keyed databases.
        let encoded_size: String =
            source.query_row("PRAGMA cipher_page_size", [], |row| row.get(0))?;
        let page_size: u64 = encoded_size
            .parse()
            .map_err(|_| BackupError::InvalidPackage)?;
        if encoded_size != page_size.to_string()
            || !(512..=65536).contains(&page_size)
            || !page_size.is_power_of_two()
        {
            return Err(BackupError::InvalidPackage);
        }
        pages
            .checked_mul(page_size)
            .ok_or(BackupError::LimitExceeded)
    })?;
    if source_bytes > budget.limits.max_database_bytes {
        return Err(BackupError::LimitExceeded);
    }
    let file = target_dir.create("projects.db")?;
    let original = identity(&file.metadata()?);
    let mut target = keyed(&target_dir.path.join("projects.db"), key, false, budget)?;
    sql(&target, budget, || {
        target.pragma_update(None, "journal_mode", "DELETE")?;
        target.pragma_update(None, "synchronous", "FULL")?;
        Ok(())
    })?;
    let target_interrupt = target.get_interrupt_handle();
    let backup = rusqlite::backup::Backup::new(source, &mut target)?;
    let result = interrupted(
        vec![source.get_interrupt_handle(), target_interrupt],
        budget,
        || {
            loop {
                budget.check()?;
                match backup.step(128)? {
                    StepResult::Done => break,
                    StepResult::More => {}
                    StepResult::Busy | StepResult::Locked => {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    _ => return Err(BackupError::InvalidPackage),
                }
                if regular(&file)?.len() > budget.limits.max_database_bytes {
                    return Err(BackupError::LimitExceeded);
                }
            }
            Ok(())
        },
    );
    drop(backup);
    result?;
    // SQLite backup copies page1, including a WAL source's journal-mode header.
    // Normalize only the copied destination after backup completion so a closed
    // package is self-contained and read-only verification needs no WAL/SHM.
    sql(&target, budget, || {
        let mode: String = target.query_row("PRAGMA journal_mode=DELETE", [], |row| row.get(0))?;
        if !mode.eq_ignore_ascii_case("delete") {
            return Err(BackupError::InvalidPackage);
        }
        Ok(())
    })?;
    if regular(&file)?.len() > budget.limits.max_database_bytes {
        return Err(BackupError::LimitExceeded);
    }
    verify_database(&target, key, budget)?;
    target
        .close()
        .map_err(|(_, error)| Error::Database(error))?;
    file.sync_all()?;
    target_dir.verify()?;
    if identity(&regular(&target_dir.read("projects.db")?)?) != original {
        return Err(BackupError::Drift);
    }
    let (_, record) = read_file(
        &mut target_dir.read("projects.db")?,
        budget.limits.max_database_bytes,
        false,
        budget,
    )?;
    target_dir.file.sync_all()?;
    Ok(record)
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    id: Identity,
    bytes: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}
fn stamp(file: &File) -> BackupResult<Stamp> {
    let m = regular(file)?;
    Ok(Stamp {
        id: identity(&m),
        bytes: m.len(),
        modified: (m.mtime(), m.mtime_nsec()),
        changed: (m.ctime(), m.ctime_nsec()),
    })
}
fn read_file(
    file: &mut File,
    max: u64,
    retain: bool,
    budget: &Budget,
) -> BackupResult<(Vec<u8>, FileRecord)> {
    let before = stamp(file)?;
    if before.bytes > max {
        return Err(BackupError::LimitExceeded);
    }
    let mut data = Vec::new();
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    let mut count = 0u64;
    loop {
        budget.check()?;
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        count = count
            .checked_add(n as u64)
            .ok_or(BackupError::LimitExceeded)?;
        if count > max || count > before.bytes {
            return Err(BackupError::Drift);
        }
        hash.update(&buf[..n]);
        if retain {
            data.extend_from_slice(&buf[..n]);
        }
    }
    budget.check()?;
    if stamp(file)? != before || count != before.bytes {
        return Err(BackupError::Drift);
    }
    Ok((
        data,
        FileRecord {
            bytes: count,
            sha256: hex::encode(hash.finalize()),
        },
    ))
}
fn small(dir: &Directory, leaf: &str, max: usize, budget: &Budget) -> BackupResult<Vec<u8>> {
    Ok(read_file(&mut dir.read(leaf)?, max as u64, true, budget)?.0)
}
fn hex_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn blob_catalog(dir: &Directory, budget: &Budget) -> BackupResult<BTreeMap<String, Stamp>> {
    let names = dir.names(budget.limits.max_blobs as usize, budget)?;
    let mut output = BTreeMap::new();
    for leaf in names {
        budget.check()?;
        let hash = leaf
            .strip_suffix(".blob")
            .filter(|hash| hex_hash(hash))
            .ok_or(BackupError::InvalidPackage)?;
        output.insert(hash.to_owned(), stamp(&dir.read(&leaf)?)?);
    }
    Ok(output)
}
fn catalog_digest(catalog: &BTreeMap<String, Stamp>) -> [u8; 32] {
    let mut digest = Sha256::new();
    for (name, stamp) in catalog {
        digest.update(name.as_bytes());
        for value in [
            stamp.id.device,
            stamp.id.inode,
            stamp.bytes,
            stamp.modified.0 as u64,
            stamp.modified.1 as u64,
            stamp.changed.0 as u64,
            stamp.changed.1 as u64,
        ] {
            digest.update(value.to_le_bytes());
        }
    }
    digest.update((catalog.len() as u64).to_le_bytes());
    digest.finalize().into()
}

fn blob(
    dir: &Directory,
    hash: &str,
    key: &[u8; 32],
    budget: &Budget,
) -> BackupResult<(Vec<u8>, BlobRecord)> {
    let (bytes, ciphertext) = read_file(
        &mut dir.read(&format!("{hash}.blob"))?,
        (64 << 20) + 36,
        true,
        budget,
    )?;
    budget.check()?;
    let reference = authenticate_backup_ciphertext(key, hash, &bytes)?;
    budget.check()?;
    Ok((
        bytes,
        BlobRecord {
            reference,
            ciphertext,
        },
    ))
}

struct Destination {
    parent: Directory,
    leaf: String,
    path: PathBuf,
}
impl Destination {
    fn new(path: &Path) -> BackupResult<Self> {
        let leaf = path
            .file_name()
            .and_then(OsStr::to_str)
            .filter(|s| !s.is_empty())
            .ok_or(BackupError::InvalidPackage)?
            .to_owned();
        name(OsStr::new(&leaf))?;
        let parent_path = fs::canonicalize(path.parent().unwrap_or(Path::new(".")))?;
        let parent = Directory::open(&parent_path)?;
        let path = parent.path.join(&leaf);
        if path.as_os_str().as_bytes().len() > 4096 {
            return Err(BackupError::LimitExceeded);
        }
        Ok(Self { parent, leaf, path })
    }
    fn absent(&self) -> BackupResult<()> {
        self.parent.verify()?;
        match fs::symlink_metadata(&self.path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Ok(_) => Err(BackupError::DestinationExists),
            Err(e) => Err(e.into()),
        }
    }
    fn anchor_leaf(&self, request: Uuid) -> String {
        let suffix = hex::encode(Sha256::digest(self.path.as_os_str().as_bytes()));
        format!(".codeswitch-backup-{request}-{}.attempt", &suffix[..16])
    }
    fn retained_clone(&self) -> BackupResult<Self> {
        Ok(Self {
            parent: self.parent.retained_clone()?,
            leaf: self.leaf.clone(),
            path: self.path.clone(),
        })
    }
}

/// A retained original private destination parent, not a write or execution permit.
/// No directory is created by either constructor.
pub struct BackupDestination {
    destination: Destination,
}
impl BackupDestination {
    pub fn open_existing_parent(path: impl AsRef<Path>) -> BackupResult<Self> {
        Ok(Self {
            destination: Destination::new(path.as_ref())?,
        })
    }
    /// Retain the actual directory descriptor supplied by a trusted native chooser.
    /// The supplied path must still name that same private directory.
    pub fn from_private_directory(
        parent: File,
        parent_path: impl AsRef<Path>,
        leaf: &str,
    ) -> BackupResult<Self> {
        let parent_path = parent_path.as_ref();
        if !parent_path.is_absolute() || leaf == "." || leaf == ".." {
            return Err(BackupError::InvalidPackage);
        }
        name(OsStr::new(leaf))?;
        let parent = Directory::from_file(parent_path.to_path_buf(), parent)?;
        parent.verify()?;
        let path = parent.path.join(leaf);
        if path.as_os_str().as_bytes().len() > 4096 {
            return Err(BackupError::LimitExceeded);
        }
        Ok(Self {
            destination: Destination {
                parent,
                leaf: leaf.into(),
                path,
            },
        })
    }
    /// Native-only location data. Operations still validate the retained descriptor.
    pub fn path(&self) -> &Path {
        &self.destination.path
    }
}
struct AttemptOwner {
    anchor: Directory,
    payload: Directory,
    destination: Destination,
    attempt_sha256: String,
}
impl AttemptOwner {
    fn create(
        destination: Destination,
        attempt: &Attempt,
        key: &[u8; 32],
        budget: &Budget,
    ) -> BackupResult<Self> {
        destination.absent()?;
        let leaf = destination.anchor_leaf(attempt.request_id);
        let anchor = match destination.parent.create_dir(&leaf) {
            Ok(dir) => dir,
            Err(BackupError::Io(error)) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                return Err(BackupError::IncompleteAttempt {
                    path: destination.parent.path.join(leaf),
                })
            }
            Err(error) => return Err(error),
        };
        // The exclusive, fsynced anchor survives failure and successful payload rename.
        // A fresh owner cannot replace it and recapture newer source under this request.
        let encoded = codec::encode_attempt(key, attempt, &mut || budget.check())?;
        anchor.write("attempt.enc", &encoded, budget)?;
        let payload = anchor.create_dir("payload")?;
        payload.write("attempt.enc", &encoded, budget)?;
        Ok(Self {
            anchor,
            payload,
            destination,
            attempt_sha256: hex::encode(Sha256::digest(&encoded)),
        })
    }
    fn publish(
        self,
        budget: &Budget,
        validate: impl FnOnce(&Directory) -> BackupResult<()>,
    ) -> BackupResult<PathBuf> {
        boundary("before_publish", budget)?;
        validate(&self.payload)?;
        budget.check()?;
        // The completion marker cannot replace the original restore/backup
        // request identity. Authenticate both retained copies before rename.
        for directory in [&self.anchor, &self.payload] {
            let encoded = small(directory, "attempt.enc", codec::MAX_SMALL_ENCRYPTED, budget)?;
            if hex::encode(Sha256::digest(encoded)) != self.attempt_sha256 {
                return Err(BackupError::Drift);
            }
        }
        self.destination.absent()?;
        self.anchor.verify()?;
        self.payload.verify()?;
        self.payload.file.sync_all()?;
        let from = name(OsStr::new("payload"))?;
        let to = name(OsStr::new(&self.destination.leaf))?;
        #[cfg(target_os = "macos")]
        let result = unsafe {
            libc::renameatx_np(
                self.anchor.file.as_raw_fd(),
                from.as_ptr(),
                self.destination.parent.file.as_raw_fd(),
                to.as_ptr(),
                libc::RENAME_EXCL,
            )
        };
        #[cfg(target_os = "linux")]
        let result = unsafe {
            libc::renameat2(
                self.anchor.file.as_raw_fd(),
                from.as_ptr(),
                self.destination.parent.file.as_raw_fd(),
                to.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let result = {
            let _ = (from, to);
            return Err(BackupError::InvalidPackage);
        };
        if result != 0 {
            let error = std::io::Error::last_os_error();
            return Err(if error.kind() == std::io::ErrorKind::AlreadyExists {
                BackupError::DestinationExists
            } else {
                error.into()
            });
        }
        self.anchor.file.sync_all()?;
        self.destination.parent.file.sync_all()?;
        self.destination.parent.verify()?;
        let published = self.destination.parent.child(&self.destination.leaf)?;
        if published.id != self.payload.id {
            return Err(BackupError::Drift);
        }
        // A failure after this point is a lost reply; inspection authenticates completion.
        boundary("published", budget)?;
        Ok(self.destination.path)
    }
}

fn source_sidecars(root: &Directory, budget: &Budget) -> BackupResult<()> {
    for leaf in ["projects.db-wal", "projects.db-shm", "projects.db-journal"] {
        budget.check()?;
        match root.read(leaf) {
            Ok(file) => {
                regular(&file)?;
            }
            Err(BackupError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// The real application.lock is held continuously. This excludes cooperating
/// desktop owners only; it proves no native process, mount or provider quiescence.
fn acquire_application_lock(root: &Directory, budget: &Budget) -> BackupResult<(File, Identity)> {
    budget.check()?;
    root.verify()?;
    let lock = at(
        &root.file,
        OsStr::new("application.lock"),
        libc::O_RDWR | libc::O_CREAT,
    )?;
    let lock_id = identity(&regular(&lock)?);
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let error = std::io::Error::last_os_error();
        return Err(if error.kind() == std::io::ErrorKind::WouldBlock {
            BackupError::Busy
        } else {
            error.into()
        });
    }
    verify_application_lock(root, &lock, &lock_id, budget)?;
    Ok((lock, lock_id))
}
fn verify_application_lock(
    root: &Directory,
    lock: &File,
    lock_id: &Identity,
    budget: &Budget,
) -> BackupResult<()> {
    budget.check()?;
    root.verify()?;
    if identity(&regular(lock)?) != *lock_id
        || identity(&regular(&root.read("application.lock")?)?) != *lock_id
    {
        return Err(BackupError::Drift);
    }
    budget.check()
}

/// A continuously held application lock, original deadline and native-only existing key.
/// This data-maintenance owner supplies no workspace, mount or execution authority.
pub struct OfflineBackupAccess {
    // Drop the lazily opened SQLite source before any original lock/key fields.
    source: Option<OfflineBackupSource>,
    write: Option<AccessWrite>,
    root: Directory,
    key: Zeroizing<[u8; 32]>,
    budget: Budget,
    lock_id: Identity,
    lock: File,
    // The selected database, key and lock close before releasing base activation ownership.
    activation_owner: Option<Box<OfflineBackupAccess>>,
}
enum AccessWrite {
    Backup {
        request: Uuid,
        destination: PathBuf,
    },
    Restore {
        request: Uuid,
        destination: PathBuf,
        original: PackagePin,
        completed: Option<Box<RestoredBackup>>,
    },
}
impl OfflineBackupAccess {
    /// The existing private root must already exist. The callback runs exactly once,
    /// only after real lock acquisition. This API never creates an application key.
    pub fn open_existing_key(
        application_root: impl AsRef<Path>,
        options: BackupOptions,
        existing_key: impl FnOnce() -> BackupResult<Zeroizing<[u8; 32]>>,
    ) -> BackupResult<Self> {
        let budget = Budget::new(options)?;
        let root = Directory::open(application_root.as_ref())?;
        let (lock, lock_id) = acquire_application_lock(&root, &budget)?;
        let key = existing_key();
        // A synchronous key callback is not preemptible. Late return cannot renew
        // the deadline, clear Stop, or replace the original namespace binding.
        verify_application_lock(&root, &lock, &lock_id, &budget)?;
        Ok(Self {
            activation_owner: None,
            source: None,
            write: None,
            root,
            key: key?,
            budget,
            lock_id,
            lock,
        })
    }
    fn verify(&self) -> BackupResult<()> {
        if let Some(parent) = &self.activation_owner {
            parent.verify()?;
            if active_store_path(&parent.root.path, &parent.key)? != self.root.path {
                return Err(BackupError::Drift);
            }
        }
        verify_application_lock(&self.root, &self.lock, &self.lock_id, &self.budget)
    }
    /// Retain the base activation lock while operating on a selected generation.
    /// The original deadline and native key are retained, never reacquired/reset.
    pub fn select_active_store(self) -> BackupResult<Self> {
        self.verify()?;
        let path = active_store_path(&self.root.path, &self.key)?;
        if path == self.root.path {
            return Ok(self);
        }
        let root = Directory::open(&path)?;
        let (lock, lock_id) = acquire_application_lock(&root, &self.budget)?;
        let key = Zeroizing::new(*self.key);
        let budget = self.budget.clone();
        let value = Self {
            activation_owner: Some(Box::new(self)),
            source: None,
            write: None,
            root,
            key,
            budget,
            lock_id,
            lock,
        };
        value.verify()?;
        Ok(value)
    }
    pub fn export_recovery_key(&self, passphrase: &[u8]) -> BackupResult<Vec<u8>> {
        self.verify()?;
        let wrapped = crate::wrap_recovery_key(&self.key, passphrase)?;
        self.verify()?;
        Ok(wrapped)
    }
    pub fn write_package(
        &mut self,
        request: Uuid,
        destination: impl AsRef<Path>,
    ) -> BackupResult<BackupSummary> {
        self.write_to(request, Destination::new(destination.as_ref())?)
    }
    pub fn write_package_to(
        &mut self,
        request: Uuid,
        destination: &BackupDestination,
    ) -> BackupResult<BackupSummary> {
        self.write_to(request, destination.destination.retained_clone()?)
    }
    fn write_to(&mut self, request: Uuid, destination: Destination) -> BackupResult<BackupSummary> {
        if let Some(write) = &self.write {
            return match write {
                AccessWrite::Backup {
                    request: saved,
                    destination: path,
                } if *saved == request && *path == destination.path => self
                    .source
                    .as_mut()
                    .ok_or(BackupError::InvalidPackage)?
                    .write_to(request, destination),
                _ => Err(BackupError::InvalidPackage),
            };
        }
        self.verify()?;
        if request.is_nil() {
            return Err(BackupError::InvalidPackage);
        }
        self.write = Some(AccessWrite::Backup {
            request,
            destination: destination.path.clone(),
        });
        // Clone the original flock description; a second independent flock would
        // contend with this owner and dropping/reacquiring would open a race.
        self.source = Some(OfflineBackupSource::from_locked(
            self.root.retained_clone()?,
            self.lock.try_clone()?,
            self.lock_id.clone(),
            &self.key,
            self.budget.clone(),
        )?);
        self.source
            .as_mut()
            .ok_or(BackupError::InvalidPackage)?
            .write_to(request, destination)
    }
    pub fn inspect(&self, package: impl AsRef<Path>) -> BackupResult<InspectedBackup> {
        self.verify()?;
        let package = Package::open(package.as_ref(), &self.key, &self.budget)?;
        let pin = package_pin(&package, &self.key, &self.budget)?;
        package.verify(&self.key, &self.budget)?;
        if package_pin(&package, &self.key, &self.budget)? != pin {
            return Err(BackupError::Drift);
        }
        self.verify()?;
        let summary = BackupSummary::from(&package.manifest);
        Ok(InspectedBackup {
            package,
            pin,
            summary,
        })
    }
    /// Revalidate exact inspected data before a native destination-container effect.
    /// Returns no replacement pin and shares this owner's original lock and deadline.
    pub fn verify_inspected(&self, original: &InspectedBackup) -> BackupResult<()> {
        self.verify()?;
        original.reopen(&self.key, &self.budget)?;
        self.verify()
    }
    pub fn inspect_attempt(
        &self,
        original_anchor: impl AsRef<Path>,
    ) -> BackupResult<BackupAttempt> {
        self.verify()?;
        let result = inspect_attempt_root(
            Directory::open(original_anchor.as_ref())?,
            &self.key,
            &self.budget,
        )?;
        self.verify()?;
        Ok(result)
    }
    pub fn inspect_request_attempt(
        &self,
        request: Uuid,
        original_destination: impl AsRef<Path>,
        restoration: bool,
    ) -> BackupResult<BackupAttempt> {
        self.inspect_at_destination(
            request,
            Destination::new(original_destination.as_ref())?,
            restoration,
        )
    }
    /// Exact lookup using the original retained destination parent, without reopening it by path.
    pub fn inspect_destination_attempt(
        &self,
        request: Uuid,
        destination: &BackupDestination,
        restoration: bool,
    ) -> BackupResult<BackupAttempt> {
        self.inspect_at_destination(
            request,
            destination.destination.retained_clone()?,
            restoration,
        )
    }
    fn inspect_at_destination(
        &self,
        request: Uuid,
        destination: Destination,
        restoration: bool,
    ) -> BackupResult<BackupAttempt> {
        self.verify()?;
        if request.is_nil() {
            return Err(BackupError::InvalidPackage);
        }
        let anchor = destination
            .parent
            .child(&destination.anchor_leaf(request))?;
        let result = inspect_attempt_root(anchor, &self.key, &self.budget)?;
        if result.request_id != request
            || result.destination != destination.path
            || result.restoration != restoration
        {
            return Err(BackupError::InvalidPackage);
        }
        destination.parent.verify()?;
        self.verify()?;
        Ok(result)
    }
    pub fn restore_to_new(
        &mut self,
        original: &InspectedBackup,
        destination: impl AsRef<Path>,
        request: Uuid,
    ) -> BackupResult<RestoredBackup> {
        self.restore_to(original, Destination::new(destination.as_ref())?, request)
    }
    pub fn restore_to_destination(
        &mut self,
        original: &InspectedBackup,
        destination: &BackupDestination,
        request: Uuid,
    ) -> BackupResult<RestoredBackup> {
        self.restore_to(original, destination.destination.retained_clone()?, request)
    }
    fn restore_to(
        &mut self,
        original: &InspectedBackup,
        destination: Destination,
        request: Uuid,
    ) -> BackupResult<RestoredBackup> {
        if let Some(write) = &self.write {
            return match write {
                AccessWrite::Restore {
                    request: saved,
                    destination: path,
                    original: pin,
                    completed: Some(result),
                } if *saved == request && *path == destination.path && *pin == original.pin => {
                    Ok((**result).clone())
                }
                _ => Err(BackupError::InvalidPackage),
            };
        }
        self.verify()?;
        if request.is_nil() {
            return Err(BackupError::InvalidPackage);
        }
        let package = original.reopen(&self.key, &self.budget)?;
        self.verify()?;
        self.write = Some(AccessWrite::Restore {
            request,
            destination: destination.path.clone(),
            original: original.pin.clone(),
            completed: None,
        });
        let restored = restore_open_package(
            package,
            destination,
            &self.key,
            request,
            &self.budget,
            &|| {
                self.verify()?;
                if package_pin(&original.package, &self.key, &self.budget)? != original.pin {
                    return Err(BackupError::Drift);
                }
                Ok(())
            },
        )?;
        if let Some(AccessWrite::Restore { completed, .. }) = &mut self.write {
            *completed = Some(Box::new(restored.clone()));
        }
        Ok(restored)
    }
}

/// The real application.lock remains held until this source and all its clones close.
pub struct OfflineBackupSource {
    // Field drop order closes SQLite before releasing application.lock.
    connection: Connection,
    root: Directory,
    database: File,
    database_id: Identity,
    blobs: Directory,
    key: Zeroizing<[u8; 32]>,
    budget: Budget,
    lock_id: Identity,
    lock: File,
    schema: u64,
    attempted: bool,
    completed: Option<(Uuid, PathBuf, BackupSummary)>,
    completed_source: Option<CompletedSource>,
}
struct CompletedSource {
    data_version: u64,
    blob_catalog: BTreeMap<String, Stamp>,
    managed: managed::Captures,
}
impl OfflineBackupSource {
    pub fn open_existing(
        root: impl AsRef<Path>,
        key: &[u8; 32],
        options: BackupOptions,
    ) -> BackupResult<Self> {
        let budget = Budget::new(options)?;
        let root = Directory::open(root.as_ref())?;
        let (lock, lock_id) = acquire_application_lock(&root, &budget)?;
        Self::from_locked(root, lock, lock_id, key, budget)
    }
    fn from_locked(
        root: Directory,
        lock: File,
        lock_id: Identity,
        key: &[u8; 32],
        budget: Budget,
    ) -> BackupResult<Self> {
        verify_application_lock(&root, &lock, &lock_id, &budget)?;
        let database = root.read("projects.db")?;
        let database_id = identity(&regular(&database)?);
        let blobs = root.child("blobs")?;
        source_sidecars(&root, &budget)?;
        let connection = keyed(&root.path.join("projects.db"), key, true, &budget)?;
        let schema = verify_database(&connection, key, &budget)?;
        let value = Self {
            root,
            lock,
            lock_id,
            database,
            database_id,
            blobs,
            connection,
            key: Zeroizing::new(*key),
            budget,
            schema,
            attempted: false,
            completed: None,
            completed_source: None,
        };
        value.verify()?;
        Ok(value)
    }
    fn verify(&self) -> BackupResult<()> {
        self.budget.check()?;
        self.root.verify()?;
        self.blobs.verify()?;
        source_sidecars(&self.root, &self.budget)?;
        if identity(&regular(&self.lock)?) != self.lock_id
            || identity(&regular(&self.root.read("application.lock")?)?) != self.lock_id
            || identity(&regular(&self.database)?) != self.database_id
            || identity(&regular(&self.root.read("projects.db")?)?) != self.database_id
        {
            return Err(BackupError::Drift);
        }
        Ok(())
    }
    pub fn write_package(
        &mut self,
        request_id: Uuid,
        destination: impl AsRef<Path>,
    ) -> BackupResult<BackupSummary> {
        let destination = Destination::new(destination.as_ref())?;
        self.write_to(request_id, destination)
    }
    fn write_to(
        &mut self,
        request_id: Uuid,
        destination: Destination,
    ) -> BackupResult<BackupSummary> {
        if let Some((saved_id, saved_path, summary)) = &self.completed {
            if *saved_id == request_id && *saved_path == destination.path {
                return Ok(summary.clone());
            }
            return Err(BackupError::InvalidPackage);
        }
        self.verify()?;
        if request_id.is_nil() || self.attempted {
            return Err(BackupError::InvalidPackage);
        }
        if destination.path.starts_with(&self.root.path)
            || self.root.path.starts_with(&destination.path)
        {
            return Err(BackupError::InvalidPackage);
        }
        let attempt = Attempt {
            version: 1,
            request_id,
            kind: AttemptKind::Backup,
            source_path: self
                .root
                .path
                .to_str()
                .ok_or(BackupError::InvalidPackage)?
                .to_owned(),
            source_identity: self.root.id.clone(),
            destination_path: destination
                .path
                .to_str()
                .ok_or(BackupError::InvalidPackage)?
                .to_owned(),
            source_package: None,
        };
        self.attempted = true;
        let owner = AttemptOwner::create(destination, &attempt, &self.key, &self.budget)?;
        boundary("attempt_reserved", &self.budget)?;
        let before_version = version(&self.connection, &self.budget)?;
        let database = copy_database(&self.connection, &owner.payload, &self.key, &self.budget)?;
        boundary("database_copied", &self.budget)?;
        let pages = owner.payload.create_dir("pages")?;
        let target_blobs = owner.payload.create_dir("blobs")?;
        let catalog = blob_catalog(&self.blobs, &self.budget)?;
        let mut previous = codec::empty_digest();
        let mut rows = Vec::with_capacity(codec::PAGE_ROWS);
        let mut page_index = 0u32;
        let mut bytes = 0u64;
        for (hash, expected_stamp) in &catalog {
            self.verify()?;
            let (ciphertext, record) = blob(&self.blobs, hash, &self.key, &self.budget)?;
            if stamp(&self.blobs.read(&format!("{hash}.blob"))?)? != *expected_stamp {
                return Err(BackupError::Drift);
            }
            bytes = bytes
                .checked_add(record.ciphertext.bytes)
                .ok_or(BackupError::LimitExceeded)?;
            if bytes > self.budget.limits.max_ciphertext_bytes {
                return Err(BackupError::LimitExceeded);
            }
            target_blobs.write(&format!("{hash}.blob"), &ciphertext, &self.budget)?;
            rows.push(record);
            if rows.len() == codec::PAGE_ROWS {
                previous = write_page(
                    &pages,
                    request_id,
                    page_index,
                    previous,
                    std::mem::take(&mut rows),
                    &self.key,
                    &self.budget,
                )?;
                page_index += 1;
            }
            boundary("blob_copied", &self.budget)?;
        }
        if !rows.is_empty() {
            previous = write_page(
                &pages,
                request_id,
                page_index,
                previous,
                rows,
                &self.key,
                &self.budget,
            )?;
            page_index += 1;
        }
        let attempt_bytes = small(
            &owner.payload,
            "attempt.enc",
            codec::MAX_SMALL_ENCRYPTED,
            &self.budget,
        )?;
        let (workspace_capture, managed_roots) = managed::capture(
            &self.root,
            &owner.payload,
            &self.key,
            request_id,
            &self.budget,
        )?;
        let manifest = Manifest {
            version: 3,
            request_id,
            source_identity: self.root.id.clone(),
            attempt_sha256: hex::encode(Sha256::digest(&attempt_bytes)),
            database,
            schema_version: self.schema,
            blob_count: catalog.len() as u64,
            ciphertext_bytes: bytes,
            page_count: page_index,
            pages_digest: previous,
            managed_workspace_contents_included: managed_roots.iter().any(|r| r.archive.is_some()),
            workspaces: None,
            managed_roots,
            key_recovery_included: false,
            execution_available: false,
        };
        boundary("before_seal", &self.budget)?;
        managed::verify_source(&self.root, &workspace_capture, &self.budget)?;
        // Reauthenticate every copied/source object against the paged expected bytes.
        verify_records(
            &pages,
            &self.blobs,
            &manifest,
            &self.key,
            &self.budget,
            None,
        )?;
        verify_records(
            &pages,
            &target_blobs,
            &manifest,
            &self.key,
            &self.budget,
            None,
        )?;
        if catalog != blob_catalog(&self.blobs, &self.budget)?
            || version(&self.connection, &self.budget)? != before_version
        {
            return Err(BackupError::Drift);
        }
        self.verify()?;
        let encoded = codec::encode_manifest(&self.key, &manifest, &mut || self.budget.check())?;
        owner
            .payload
            .write("manifest.enc", &encoded, &self.budget)?;
        self.verify()?;
        let destination = owner.publish(&self.budget, |payload| {
            self.verify()?;
            managed::verify_source(&self.root, &workspace_capture, &self.budget)?;
            if catalog != blob_catalog(&self.blobs, &self.budget)?
                || version(&self.connection, &self.budget)? != before_version
            {
                return Err(BackupError::Drift);
            }
            let saved = Package::open(&payload.path, &self.key, &self.budget)?;
            if saved.manifest != manifest {
                return Err(BackupError::Drift);
            }
            saved.verify(&self.key, &self.budget)?;
            managed::verify_source(&self.root, &workspace_capture, &self.budget)?;
            self.verify()?;
            if version(&self.connection, &self.budget)? != before_version
                || catalog != blob_catalog(&self.blobs, &self.budget)?
            {
                return Err(BackupError::Drift);
            }
            Ok(())
        })?;
        let summary = BackupSummary::from(&manifest);
        self.completed_source = Some(CompletedSource {
            data_version: before_version,
            blob_catalog: catalog,
            managed: workspace_capture,
        });
        self.completed = Some((request_id, destination, summary.clone()));
        Ok(summary)
    }
}
fn write_page(
    dir: &Directory,
    request_id: Uuid,
    index: u32,
    previous_digest: String,
    records: Vec<BlobRecord>,
    key: &[u8; 32],
    budget: &Budget,
) -> BackupResult<String> {
    let bytes = codec::encode_page(
        key,
        &Page {
            version: 1,
            request_id,
            index,
            previous_digest,
            records,
        },
        &mut || budget.check(),
    )?;
    dir.write(&format!("{index:08}.enc"), &bytes, budget)?;
    Ok(hex::encode(Sha256::digest(bytes)))
}
fn verify_records(
    pages: &Directory,
    blobs: &Directory,
    manifest: &Manifest,
    key: &[u8; 32],
    budget: &Budget,
    copy_to: Option<&Directory>,
) -> BackupResult<()> {
    let mut actual = blob_catalog(blobs, budget)?;
    let original_catalog = catalog_digest(&actual);
    let mut page_stamps = Vec::with_capacity(manifest.page_count as usize);
    let page_names = pages.names(manifest.page_count as usize, budget)?;
    if page_names
        != (0..manifest.page_count)
            .map(|i| format!("{i:08}.enc"))
            .collect()
    {
        return Err(BackupError::InvalidPackage);
    }
    let mut previous = codec::empty_digest();
    let mut last_hash = String::new();
    let mut count = 0u64;
    let mut total = 0u64;
    for index in 0..manifest.page_count {
        let page_name = format!("{index:08}.enc");
        let page_stamp = stamp(&pages.read(&page_name)?)?;
        let bytes = small(pages, &page_name, codec::MAX_PAGE_ENCRYPTED, budget)?;
        if stamp(&pages.read(&page_name)?)? != page_stamp {
            return Err(BackupError::Drift);
        }
        page_stamps.push(page_stamp);
        let page = codec::decode_page(
            key,
            &bytes,
            manifest.request_id,
            index,
            &previous,
            &mut || budget.check(),
        )?;
        if index + 1 < manifest.page_count && page.records.len() != codec::PAGE_ROWS {
            return Err(BackupError::InvalidPackage);
        }
        previous = hex::encode(Sha256::digest(bytes));
        for expected in page.records {
            budget.check()?;
            let hash = &expected.reference.hash;
            if *hash <= last_hash || actual.remove(hash).is_none() {
                return Err(BackupError::InvalidPackage);
            }
            let (bytes, actual_record) = blob(blobs, hash, key, budget)?;
            if actual_record != expected {
                return Err(BackupError::InvalidPackage);
            }
            if let Some(destination) = copy_to {
                destination.write(&format!("{hash}.blob"), &bytes, budget)?;
            }
            last_hash.clone_from(hash);
            count += 1;
            total = total
                .checked_add(expected.ciphertext.bytes)
                .ok_or(BackupError::LimitExceeded)?;
            if count > budget.limits.max_blobs || total > budget.limits.max_ciphertext_bytes {
                return Err(BackupError::LimitExceeded);
            }
        }
    }
    if !actual.is_empty()
        || previous != manifest.pages_digest
        || count != manifest.blob_count
        || total != manifest.ciphertext_bytes
    {
        return Err(BackupError::InvalidPackage);
    }
    boundary("records_read", budget)?;
    if catalog_digest(&blob_catalog(blobs, budget)?) != original_catalog
        || pages.names(manifest.page_count as usize, budget)? != page_names
    {
        return Err(BackupError::Drift);
    }
    for (index, before) in page_stamps.iter().enumerate() {
        budget.check()?;
        if stamp(&pages.read(&format!("{index:08}.enc"))?)? != *before {
            return Err(BackupError::Drift);
        }
    }
    Ok(())
}
struct Package {
    root: Directory,
    pages: Directory,
    blobs: Directory,
    manifest: Manifest,
    attempt: Attempt,
    recovery: bool,
}
#[derive(Clone, PartialEq, Eq)]
struct PackagePin {
    path: PathBuf,
    root: Identity,
    pages: Identity,
    blobs: Identity,
    metadata_sha256: String,
}
/// Exact previously inspected package data. It is not a restore or runtime authority.
/// Original descriptors remain private; there is no key, deserializer or constructor.
pub struct InspectedBackup {
    package: Package,
    pin: PackagePin,
    summary: BackupSummary,
}
impl InspectedBackup {
    pub fn summary(&self) -> &BackupSummary {
        &self.summary
    }
    fn reopen(&self, key: &[u8; 32], budget: &Budget) -> BackupResult<Package> {
        self.package.root.verify()?;
        self.package.pages.verify()?;
        self.package.blobs.verify()?;
        let fresh = Package::open(&self.pin.path, key, budget)?;
        if package_pin(&fresh, key, budget)? != self.pin {
            return Err(BackupError::Drift);
        }
        fresh.verify(key, budget)?;
        if package_pin(&fresh, key, budget)? != self.pin {
            return Err(BackupError::Drift);
        }
        Ok(fresh)
    }
}
fn package_pin(package: &Package, key: &[u8; 32], budget: &Budget) -> BackupResult<PackagePin> {
    budget.check()?;
    package.root.verify()?;
    package.pages.verify()?;
    package.blobs.verify()?;
    // Pins only ordinary backup packages. Restored directories are original-attempt history.
    if package.recovery {
        return Err(BackupError::InvalidPackage);
    }
    let manifest = small(
        &package.root,
        "manifest.enc",
        codec::MAX_SMALL_ENCRYPTED,
        budget,
    )?;
    let attempt = small(
        &package.root,
        "attempt.enc",
        codec::MAX_SMALL_ENCRYPTED,
        budget,
    )?;
    if codec::decode_manifest(key, &manifest, &mut || budget.check())? != package.manifest
        || codec::decode_attempt(key, &attempt, &mut || budget.check())? != package.attempt
    {
        return Err(BackupError::Drift);
    }
    let mut hash = Sha256::new();
    hash.update(b"CodeSwitchOS/inspected-backup/v1\0");
    for bytes in [&manifest, &attempt] {
        hash.update((bytes.len() as u64).to_be_bytes());
        hash.update(bytes);
    }
    package.root.verify()?;
    Ok(PackagePin {
        path: package.root.path.clone(),
        root: package.root.id.clone(),
        pages: package.pages.id.clone(),
        blobs: package.blobs.id.clone(),
        metadata_sha256: hex::encode(hash.finalize()),
    })
}
impl Package {
    fn open(path: &Path, key: &[u8; 32], budget: &Budget) -> BackupResult<Self> {
        Self::open_kind(path, key, budget, false)
    }
    fn open_kind(
        path: &Path,
        key: &[u8; 32],
        budget: &Budget,
        recovery: bool,
    ) -> BackupResult<Self> {
        let root = Directory::open(path)?;
        let manifest = codec::decode_manifest(
            key,
            &small(
                &root,
                if recovery {
                    "recovery.enc"
                } else {
                    "manifest.enc"
                },
                codec::MAX_SMALL_ENCRYPTED,
                budget,
            )?,
            &mut || budget.check(),
        )?;
        let mut expected: BTreeSet<String> = if recovery {
            [
                "attempt.enc",
                "projects.db",
                "pages",
                "blobs",
                "recovery.enc",
                "backup-attempt.enc",
                "application.lock",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect()
        } else {
            [
                "attempt.enc",
                "projects.db",
                "pages",
                "blobs",
                "manifest.enc",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect()
        };
        for (kind, _, _) in managed::archives(&manifest) {
            expected.insert(kind.archive_name());
        }
        if root.names(expected.len(), budget)? != expected {
            return Err(BackupError::InvalidPackage);
        }
        if recovery && regular(&root.read("application.lock")?)?.len() != 0 {
            return Err(BackupError::InvalidPackage);
        }
        let manifest_name = if recovery {
            "recovery.enc"
        } else {
            "manifest.enc"
        };
        let attempt_name = if recovery {
            "backup-attempt.enc"
        } else {
            "attempt.enc"
        };
        let manifest = codec::decode_manifest(
            key,
            &small(&root, manifest_name, codec::MAX_SMALL_ENCRYPTED, budget)?,
            &mut || budget.check(),
        )?;
        if manifest.blob_count > budget.limits.max_blobs
            || manifest.database.bytes > budget.limits.max_database_bytes
            || manifest.ciphertext_bytes > budget.limits.max_ciphertext_bytes
        {
            return Err(BackupError::LimitExceeded);
        }
        let attempt_bytes = small(&root, attempt_name, codec::MAX_SMALL_ENCRYPTED, budget)?;
        if hex::encode(Sha256::digest(&attempt_bytes)) != manifest.attempt_sha256 {
            return Err(BackupError::InvalidPackage);
        }
        let attempt = codec::decode_attempt(key, &attempt_bytes, &mut || budget.check())?;
        if attempt.kind != AttemptKind::Backup
            || attempt.request_id != manifest.request_id
            || attempt.source_identity != manifest.source_identity
        {
            return Err(BackupError::InvalidPackage);
        }
        managed::validate_sources(&manifest, &attempt)?;
        let pages = root.child("pages")?;
        let blobs = root.child("blobs")?;
        Ok(Self {
            root,
            pages,
            blobs,
            manifest,
            attempt,
            recovery,
        })
    }
    fn verify(&self, key: &[u8; 32], budget: &Budget) -> BackupResult<()> {
        self.root.verify()?;
        let database_before = stamp(&self.root.read("projects.db")?)?;
        let (_, record) = read_file(
            &mut self.root.read("projects.db")?,
            budget.limits.max_database_bytes,
            false,
            budget,
        )?;
        if record != self.manifest.database {
            return Err(BackupError::InvalidPackage);
        }
        let connection = keyed(&self.root.path.join("projects.db"), key, true, budget)?;
        if verify_database(&connection, key, budget)? != self.manifest.schema_version {
            return Err(BackupError::InvalidPackage);
        }
        drop(connection);
        boundary("package_sql_verified", budget)?;
        verify_records(&self.pages, &self.blobs, &self.manifest, key, budget, None)?;
        for (kind, record, v3) in managed::archives(&self.manifest) {
            let (entries, bytes) = workspaces::verify_root(
                &self.root,
                key,
                self.manifest.request_id,
                record,
                budget,
                kind,
                v3,
            )?;
            if v3
                && !self.manifest.managed_roots.iter().any(|root| {
                    root.kind == kind
                        && root.entry_count == entries
                        && root.plaintext_bytes == bytes
                })
            {
                return Err(BackupError::InvalidPackage);
            }
        }
        // Exact envelope bytes and directory sets remain current after expensive reads.
        let fresh = Self::open_kind(&self.root.path, key, budget, self.recovery)?;
        if stamp(&self.root.read("projects.db")?)? != database_before {
            return Err(BackupError::Drift);
        }
        if read_file(
            &mut self.root.read("projects.db")?,
            budget.limits.max_database_bytes,
            false,
            budget,
        )?
        .1 != self.manifest.database
        {
            return Err(BackupError::Drift);
        }
        if fresh.root.id != self.root.id
            || fresh.pages.id != self.pages.id
            || fresh.blobs.id != self.blobs.id
            || fresh.manifest != self.manifest
            || fresh.attempt != self.attempt
        {
            return Err(BackupError::Drift);
        }
        Ok(())
    }
}
pub fn inspect_backup(
    package: impl AsRef<Path>,
    key: &[u8; 32],
    options: BackupOptions,
) -> BackupResult<BackupSummary> {
    let budget = Budget::new(options)?;
    let package = Package::open(package.as_ref(), key, &budget)?;
    package.verify(key, &budget)?;
    Ok(BackupSummary::from(&package.manifest))
}
/// Authenticate an existing attempt without creating or resuming a write owner.
/// `published` is true only when the original complete package currently verifies.
pub fn inspect_backup_attempt(
    attempt_path: impl AsRef<Path>,
    key: &[u8; 32],
    options: BackupOptions,
) -> BackupResult<BackupAttempt> {
    let budget = Budget::new(options)?;
    let root = Directory::open(attempt_path.as_ref())?;
    inspect_attempt_root(root, key, &budget)
}
fn inspect_attempt_root(
    root: Directory,
    key: &[u8; 32],
    budget: &Budget,
) -> BackupResult<BackupAttempt> {
    let original_attempt_bytes = small(&root, "attempt.enc", codec::MAX_SMALL_ENCRYPTED, budget)?;
    let attempt = codec::decode_attempt(key, &original_attempt_bytes, &mut || budget.check())?;
    let exists = match fs::symlink_metadata(&attempt.destination_path) {
        Ok(_) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(error.into()),
    };
    let backup = if exists {
        let recovery = attempt.kind == AttemptKind::Restore;
        let package =
            Package::open_kind(Path::new(&attempt.destination_path), key, budget, recovery)?;
        if recovery {
            let saved = codec::decode_attempt(
                key,
                &small(
                    &package.root,
                    "attempt.enc",
                    codec::MAX_SMALL_ENCRYPTED,
                    budget,
                )?,
                &mut || budget.check(),
            )?;
            if saved != attempt || attempt.source_package != Some(package.manifest.request_id) {
                return Err(BackupError::InvalidPackage);
            }
            regular(&package.root.read("application.lock")?)?;
        } else if package.attempt != attempt {
            return Err(BackupError::InvalidPackage);
        }
        package.verify(key, budget)?;
        // The recovery package's manifest binds the original BACKUP attempt.
        // Bind the original RESTORE identity again after all expensive reads.
        package.root.verify()?;
        if small(
            &package.root,
            "attempt.enc",
            codec::MAX_SMALL_ENCRYPTED,
            budget,
        )? != original_attempt_bytes
        {
            return Err(BackupError::Drift);
        }
        package.root.verify()?;
        Some(BackupSummary::from(&package.manifest))
    } else {
        None
    };
    root.verify()?;
    if small(&root, "attempt.enc", codec::MAX_SMALL_ENCRYPTED, budget)? != original_attempt_bytes {
        return Err(BackupError::Drift);
    }
    Ok(BackupAttempt {
        request_id: attempt.request_id,
        destination: PathBuf::from(attempt.destination_path),
        restoration: attempt.kind == AttemptKind::Restore,
        published: backup.is_some(),
        backup,
    })
}
fn copy_file(
    source: &Directory,
    leaf: &str,
    target: &Directory,
    max: u64,
    budget: &Budget,
) -> BackupResult<FileRecord> {
    let mut source_file = source.read(leaf)?;
    let before = stamp(&source_file)?;
    if before.bytes > max {
        return Err(BackupError::LimitExceeded);
    }
    let mut target_file = target.create(leaf)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    let mut total = 0u64;
    loop {
        budget.check()?;
        let n = source_file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total = total
            .checked_add(n as u64)
            .ok_or(BackupError::LimitExceeded)?;
        if total > max || total > before.bytes {
            return Err(BackupError::Drift);
        }
        target_file.write_all(&buf[..n])?;
        hash.update(&buf[..n]);
    }
    target_file.sync_all()?;
    source.verify()?;
    target.verify()?;
    if stamp(&source_file)? != before
        || total != before.bytes
        || stamp(&source.read(leaf)?)? != before
    {
        return Err(BackupError::Drift);
    }
    Ok(FileRecord {
        bytes: total,
        sha256: hex::encode(hash.finalize()),
    })
}
pub fn restore_backup_to_new(
    package: impl AsRef<Path>,
    destination: impl AsRef<Path>,
    key: &[u8; 32],
    request_id: Uuid,
    options: BackupOptions,
) -> BackupResult<RestoredBackup> {
    let budget = Budget::new(options)?;
    if request_id.is_nil() {
        return Err(BackupError::InvalidPackage);
    }
    let package = Package::open(package.as_ref(), key, &budget)?;
    let destination = Destination::new(destination.as_ref())?;
    restore_open_package(package, destination, key, request_id, &budget, &|| Ok(()))
}
fn restore_open_package(
    package: Package,
    destination: Destination,
    key: &[u8; 32],
    request_id: Uuid,
    budget: &Budget,
    check_access: &dyn Fn() -> BackupResult<()>,
) -> BackupResult<RestoredBackup> {
    check_access()?;
    if destination.path.starts_with(&package.root.path)
        || package.root.path.starts_with(&destination.path)
    {
        return Err(BackupError::InvalidPackage);
    }
    destination.absent()?;
    package.verify(key, budget)?;
    let attempt = Attempt {
        version: 1,
        request_id,
        kind: AttemptKind::Restore,
        source_path: package
            .root
            .path
            .to_str()
            .ok_or(BackupError::InvalidPackage)?
            .to_owned(),
        source_identity: package.root.id.clone(),
        destination_path: destination
            .path
            .to_str()
            .ok_or(BackupError::InvalidPackage)?
            .to_owned(),
        source_package: Some(package.manifest.request_id),
    };
    check_access()?;
    let owner = AttemptOwner::create(destination, &attempt, key, budget)?;
    boundary("restore_attempt_reserved", budget)?;
    // The package DB is a closed SQLite backup with no WAL. Copy exact encrypted
    // bytes; opening the recovered Store/migrating a legacy schema is later work.
    if copy_file(
        &package.root,
        "projects.db",
        &owner.payload,
        budget.limits.max_database_bytes,
        budget,
    )? != package.manifest.database
    {
        return Err(BackupError::InvalidPackage);
    }
    let target_blobs = owner.payload.create_dir("blobs")?;
    verify_records(
        &package.pages,
        &package.blobs,
        &package.manifest,
        key,
        budget,
        Some(&target_blobs),
    )?;
    boundary("restore_data_copied", budget)?;
    package.verify(key, budget)?;
    verify_records(
        &package.pages,
        &target_blobs,
        &package.manifest,
        key,
        budget,
        None,
    )?;
    let (_, final_db) = read_file(
        &mut owner.payload.read("projects.db")?,
        budget.limits.max_database_bytes,
        false,
        budget,
    )?;
    if final_db != package.manifest.database {
        return Err(BackupError::Drift);
    }
    let target_pages = owner.payload.create_dir("pages")?;
    for index in 0..package.manifest.page_count {
        let leaf = format!("{index:08}.enc");
        copy_file(
            &package.pages,
            &leaf,
            &target_pages,
            codec::MAX_PAGE_ENCRYPTED as u64,
            budget,
        )?;
    }
    for (kind, record, _) in managed::archives(&package.manifest) {
        if copy_file(
            &package.root,
            &kind.archive_name(),
            &owner.payload,
            32 << 30,
            budget,
        )? != *record
        {
            return Err(BackupError::Drift);
        }
    }
    let original_attempt = small(
        &package.root,
        if package.recovery {
            "backup-attempt.enc"
        } else {
            "attempt.enc"
        },
        codec::MAX_SMALL_ENCRYPTED,
        budget,
    )?;
    owner
        .payload
        .write("backup-attempt.enc", &original_attempt, budget)?;
    owner.payload.create("application.lock")?.sync_all()?;
    let encoded = codec::encode_manifest(key, &package.manifest, &mut || budget.check())?;
    owner.payload.write("recovery.enc", &encoded, budget)?;
    let directory = owner.publish(budget, |payload| {
        check_access()?;
        package.verify(key, budget)?;
        let saved = Package::open_kind(&payload.path, key, budget, true)?;
        if saved.manifest != package.manifest || saved.attempt != package.attempt {
            return Err(BackupError::Drift);
        }
        saved.verify(key, budget)?;
        check_access()
    })?;
    check_access()?;
    Ok(RestoredBackup {
        request_id,
        backup: BackupSummary::from(&package.manifest),
        directory,
        execution_available: false,
    })
}
fn boundary(_name: &str, budget: &Budget) -> BackupResult<()> {
    #[cfg(test)]
    TEST_HOOK.with(|hook| {
        if let Some(hook) = hook.borrow_mut().as_mut() {
            hook(_name);
        }
    });
    budget.check()
}
#[cfg(test)]
type BackupTestHook = Box<dyn FnMut(&str)>;
#[cfg(test)]
thread_local! { static TEST_HOOK: std::cell::RefCell<Option<BackupTestHook>> = std::cell::RefCell::new(None); }
#[cfg(test)]
#[path = "backup_tests.rs"]
mod tests;
