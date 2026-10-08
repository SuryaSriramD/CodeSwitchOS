//! Desktop migration gate: hold the original application lock while taking and
//! independently authenticating a full recovery package before Store::open.
use super::*;
use crate::Store;
use std::os::unix::fs::DirBuilderExt;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpgradeBackup {
    pub source_schema: u64,
    pub target_schema: u64,
    pub package: PathBuf,
    pub summary: BackupSummary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpgradeStage {
    Inspecting,
    BackingUp,
    VerifyingBackup,
    OpeningStore,
    Migrating,
}

/// Opens an application store without silently migrating existing data. The
/// caller retains its base/selected-store locks for the resulting Store's life.
/// A new startup attempt has a new request ID; failed packages are never reused,
/// overwritten or removed. This function grants no execution authority.
pub fn open_with_upgrade_backup(
    root_path: impl AsRef<Path>,
    backup_parent: impl AsRef<Path>,
    key: &[u8; 32],
    application_lock: &File,
    request_id: Uuid,
    options: BackupOptions,
) -> BackupResult<(Store, Option<UpgradeBackup>)> {
    open_with_upgrade_backup_observed(
        root_path,
        backup_parent,
        key,
        application_lock,
        request_id,
        options,
        |_| Ok(()),
    )
}

/// The observer runs before each named step. OpeningStore and Migrating are
/// the final cancellation boundary; returning an error prevents Store::open.
/// It must not access the database or release the original application lock.
pub fn open_with_upgrade_backup_observed(
    root_path: impl AsRef<Path>,
    backup_parent: impl AsRef<Path>,
    key: &[u8; 32],
    application_lock: &File,
    request_id: Uuid,
    options: BackupOptions,
    mut observe: impl FnMut(UpgradeStage) -> BackupResult<()>,
) -> BackupResult<(Store, Option<UpgradeBackup>)> {
    if request_id.is_nil() {
        return Err(BackupError::InvalidPackage);
    }
    let budget = Budget::new(options)?;
    budget.check()?;
    observe(UpgradeStage::Inspecting)?;
    let root = Directory::open(root_path.as_ref())?;
    let lock = application_lock.try_clone()?;
    let lock_id = identity(&regular(&lock)?);
    verify_application_lock(&root, &lock, &lock_id, &budget)?;
    // Reassert exclusivity on the retained open-file description. A foreign
    // descriptor/path must not act as a token claiming the caller owns the lock.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(BackupError::Busy);
    }
    open_locked(
        root,
        lock,
        lock_id,
        backup_parent.as_ref(),
        key,
        request_id,
        budget,
        observe,
    )
}

// Only storage can bridge an original typed custody owner to the existing
// snapshot engine. Callers cannot supply a boolean or File as typed custody.
#[allow(clippy::too_many_arguments)]
pub(super) fn open_locked(
    root: Directory,
    lock: File,
    lock_id: Identity,
    backup_parent: &Path,
    key: &[u8; 32],
    request_id: Uuid,
    budget: Budget,
    mut observe: impl FnMut(UpgradeStage) -> BackupResult<()>,
) -> BackupResult<(Store, Option<UpgradeBackup>)> {
    let database = root.path.join("projects.db");
    let schema = match root.read("projects.db") {
        Err(BackupError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
        Ok(_) => {
            let connection = keyed(&database, key, true, &budget)?;
            crate::verify_schema(&connection, key)?;
            Some(connection.query_row("PRAGMA user_version", [], |row| row.get::<_, u64>(0))?)
        }
    };
    let target_schema = crate::SCHEMA_VERSION as u64;
    if schema.is_none() || schema == Some(target_schema) {
        root.verify()?;
        budget.check()?;
        observe(UpgradeStage::OpeningStore)?;
        let store = Store::open(&database, key)?;
        return Ok((store, None));
    }
    // OfflineBackupSource verifies database integrity, ciphertext, original
    // directory identities and coverage of every supported managed-copy root.
    observe(UpgradeStage::BackingUp)?;
    let mut source = OfflineBackupSource::from_locked(root, lock, lock_id, key, budget.clone())?;
    let requested_parent = backup_parent;
    let parent_leaf = requested_parent
        .file_name()
        .ok_or(BackupError::InvalidPackage)?;
    let parent_path = fs::canonicalize(
        requested_parent
            .parent()
            .ok_or(BackupError::InvalidPackage)?,
    )?
    .join(parent_leaf);
    if parent_path.starts_with(&source.root.path) || source.root.path.starts_with(&parent_path) {
        return Err(BackupError::InvalidPackage);
    }
    match fs::DirBuilder::new().mode(0o700).create(&parent_path) {
        Ok(()) => {
            // Persist the new parent entry before any source migration.
            OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(parent_path.parent().ok_or(BackupError::InvalidPackage)?)?
                .sync_all()?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    // Existing parents must already satisfy private-directory ownership/mode;
    // never chmod a caller's existing directory or follow a symlink.
    let parent = Directory::open(&parent_path)?;
    parent.verify()?;
    let package = parent.path.join(format!(
        "schema-{}-to-{}-{}",
        source.schema, target_schema, request_id
    ));
    let summary = source.write_package(request_id, &package)?;
    parent.verify()?;
    observe(UpgradeStage::VerifyingBackup)?;
    let independently_opened = Package::open(&package, key, &budget)?;
    independently_opened.verify(key, &budget)?;
    if BackupSummary::from(&independently_opened.manifest) != summary
        || summary.schema_version != source.schema
        || summary.execution_available
    {
        return Err(BackupError::InvalidPackage);
    }
    source.verify()?;
    budget.check()?;
    // Source locks and authenticated package remain held while the migration
    // transaction runs. A migration failure keeps the package for recovery.
    observe(UpgradeStage::Migrating)?;
    let store = Store::open(&database, key)?;
    store.integrity_check()?;
    source.verify()?;
    parent.verify()?;
    Ok((
        store,
        Some(UpgradeBackup {
            source_schema: source.schema,
            target_schema,
            package,
            summary,
        }),
    ))
}

#[cfg(test)]
#[path = "backup_upgrade_tests.rs"]
mod tests;
