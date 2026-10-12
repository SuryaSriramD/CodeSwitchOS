//! Original live Store backup ownership. The startup adapter supplies genuine
//! producer quiescence while storage retains its original application/dispatch
//! locks. No path, old package, summary or serialized verdict creates this owner.
use super::*;
use crate::{DispatchGuard, Store};
use rusqlite::OptionalExtension;

#[path = "backup_release_base.rs"]
mod release_base;
pub use release_base::CurrentReleaseBase;

/// Acquired once by native startup and retained for the Store's entire life.
/// There is intentionally no constructor accepting or exporting an arbitrary
/// File. Custody is enforced by encapsulation, not by the supplemental probe.
///
/// ```compile_fail
/// use codeswitch_storage::RetainedApplicationLock;
/// fn release(owner: &RetainedApplicationLock) { let _ = owner.as_file(); }
/// ```
pub struct RetainedApplicationLock {
    custody: std::sync::Arc<ApplicationLockCustody>,
}
struct ApplicationLockCustody {
    root: Directory,
    lock: File,
    identity: Identity,
}
/// Keeps the original acquisition alive for a native job. It cannot acquire a
/// new lock, release the original one, or become an upgrade-source owner.
///
/// ```compile_fail
/// use codeswitch_storage::RetainedApplicationLockLease;
/// use std::os::fd::AsRawFd;
/// fn release(lease: &RetainedApplicationLockLease) { let _ = lease.as_raw_fd(); }
/// ```
pub struct RetainedApplicationLockLease {
    custody: std::sync::Arc<ApplicationLockCustody>,
}
impl RetainedApplicationLockLease {
    pub fn try_clone(&self) -> std::io::Result<Self> {
        Ok(Self {
            custody: self.custody.clone(),
        })
    }
    pub fn root_path(&self) -> &Path {
        &self.custody.root.path
    }
    /// Verifies the retained root and lock identities without exposing or
    /// reasserting the original lock. Paths are selection checks only.
    pub fn verify_root(&self, root: &Path) -> BackupResult<()> {
        let budget = Budget::new(BackupOptions::default())?;
        let requested = Directory::open(root)?;
        self.custody.verify(&budget)?;
        if requested.path != self.custody.root.path || requested.id != self.custody.root.id {
            return Err(BackupError::Drift);
        }
        Ok(())
    }
}
impl RetainedApplicationLock {
    pub fn acquire(root: impl AsRef<Path>) -> BackupResult<Self> {
        let root = Directory::open(root.as_ref())?;
        let budget = Budget::new(BackupOptions::default())?;
        let (lock, identity) = acquire_application_lock(&root, &budget)?;
        Ok(Self {
            custody: std::sync::Arc::new(ApplicationLockCustody {
                root,
                lock,
                identity,
            }),
        })
    }
    pub fn lease(&self) -> std::io::Result<RetainedApplicationLockLease> {
        Ok(RetainedApplicationLockLease {
            custody: self.custody.clone(),
        })
    }
    pub fn root_path(&self) -> &Path {
        &self.custody.root.path
    }
    fn verify(&self, budget: &Budget) -> BackupResult<()> {
        self.custody.verify(budget)
    }
    /// Startup-only migration adapter. The caller retains this original owner
    /// for the Store lifetime. It never exposes/reacquires a raw lock descriptor.
    pub fn open_with_upgrade_backup_observed(
        &self,
        backup_parent: impl AsRef<Path>,
        key: &[u8; 32],
        request: Uuid,
        options: BackupOptions,
        mut observe: impl FnMut(UpgradeStage) -> BackupResult<()>,
    ) -> BackupResult<(Store, Option<UpgradeBackup>)> {
        if request.is_nil() {
            return Err(BackupError::InvalidPackage);
        }
        let budget = Budget::new(options)?;
        budget.check()?;
        observe(UpgradeStage::Inspecting)?;
        self.verify(&budget)?;
        upgrade::open_locked(
            self.custody.root.retained_clone()?,
            self.custody.lock.try_clone()?,
            self.custody.identity.clone(),
            backup_parent.as_ref(),
            key,
            request,
            budget.clone(),
            |stage| {
                self.verify(&budget)?;
                observe(stage)
            },
        )
    }
}
impl ApplicationLockCustody {
    fn verify(&self, budget: &Budget) -> BackupResult<()> {
        verify_application_lock(&self.root, &self.lock, &self.identity, budget)?;
        // Supplemental drift check only: this cannot distinguish a privately
        // injected unlock followed by a competitor acquiring the same inode.
        // Production continuity comes from never exporting the original File.
        let probe = at(
            &self.root.file,
            OsStr::new("application.lock"),
            libc::O_RDWR,
        )?;
        if identity(&regular(&probe)?) != self.identity {
            return Err(BackupError::Drift);
        }
        if unsafe { libc::flock(probe.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            unsafe { libc::flock(probe.as_raw_fd(), libc::LOCK_UN) };
            return Err(BackupError::Drift);
        }
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::WouldBlock {
            return Err(error.into());
        }
        budget.check()
    }
}
/// Borrow actual native startup owners, including both base selection and the
/// chosen generation's lock. These references are not independently sufficient
/// to assert provider/filesystem quiescence.
pub struct UpgradeBackupLocks<'a> {
    pub base: &'a RetainedApplicationLock,
    pub selected: Option<&'a RetainedApplicationLock>,
}
/// One original UUID/destination/deadline and continuously retained source.
/// A failed owner cannot adopt a package created by another process or attempt.
pub struct UpgradeBackupSource<'a> {
    source: OfflineBackupSource,
    store: &'a Store,
    dispatch: &'a DispatchGuard<'a>,
    locks: UpgradeBackupLocks<'a>,
    selection: Option<activation::Selection>,
    request: Uuid,
    destination: Destination,
    source_version: u64,
    native_quiescence: Box<dyn Fn() -> BackupResult<()> + 'a>,
    inspected: Option<InspectedBackup>,
    compatibility: Option<Compatibility>,
}
struct Compatibility {
    conversation_admission: Option<i64>,
    journal: i64,
    indexed: Option<i64>,
    request_claims: Option<i64>,
    canonical_chat_evidence: Option<i64>,
    activated: bool,
    frozen: bool,
}
/// Borrows the live source owner; it cannot be cloned, saved or reconstructed
/// from an inspected package. Every meaningful use must revalidate it.
pub struct VerifiedUpgradeBackup<'source, 'owner> {
    owner: &'source UpgradeBackupSource<'owner>,
}
impl Store {
    /// Native intent bookkeeping must finish before this call. The callback
    /// borrows the real native quiescence owner for this entire source lifetime;
    /// it must not acquire this dispatch lock or call a normal Store mutation.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_upgrade_backup<'a>(
        &'a self,
        dispatch: &'a DispatchGuard<'a>,
        locks: UpgradeBackupLocks<'a>,
        request: Uuid,
        destination: &BackupDestination,
        options: BackupOptions,
        native_quiescence: impl Fn() -> BackupResult<()> + 'a,
    ) -> BackupResult<UpgradeBackupSource<'a>> {
        self.validate_dispatch_guard(dispatch)?;
        if request.is_nil() {
            return Err(BackupError::InvalidPackage);
        }
        let budget = Budget::new(options)?;
        locks.base.verify(&budget)?;
        let selection = activation::selected(&locks.base.custody.root, &self.key, &budget)?;
        let selected = match (&selection, locks.selected) {
            (None, None) => locks.base,
            (Some(value), Some(lock)) => {
                lock.verify(&budget)?;
                let expected = locks
                    .base
                    .custody
                    .root
                    .path
                    .join("restored-stores")
                    .join(value.id.to_string());
                if lock.custody.root.path != expected || lock.custody.root.id != value.root {
                    return Err(BackupError::Drift);
                }
                lock
            }
            _ => return Err(BackupError::Drift),
        };
        let (path, device, inode) = self.dispatch_gate.backup_database_identity(dispatch)?;
        if path != selected.custody.root.path.join("projects.db")
            || identity(&regular(&selected.custody.root.read("projects.db")?)?)
                != (Identity { device, inode })
        {
            return Err(BackupError::Drift);
        }
        let destination = destination.destination.retained_clone()?;
        // Never place a recovery package in either the base store or its
        // selected subtree; the retained destination descriptor still binds it.
        if destination.path.starts_with(&locks.base.custody.root.path)
            || locks.base.custody.root.path.starts_with(&destination.path)
        {
            return Err(BackupError::InvalidPackage);
        }
        destination.absent()?;
        native_quiescence()?;
        let source = OfflineBackupSource::from_locked(
            selected.custody.root.retained_clone()?,
            selected.custody.lock.try_clone()?,
            selected.custody.identity.clone(),
            &self.key,
            budget,
        )?;
        let source_version = version(&source.connection, &source.budget)?;
        let value = UpgradeBackupSource {
            source,
            store: self,
            dispatch,
            locks,
            selection,
            request,
            destination,
            source_version,
            native_quiescence: Box::new(native_quiescence),
            inspected: None,
            compatibility: None,
        };
        value.verify_source()?;
        Ok(value)
    }
}
impl<'owner> UpgradeBackupSource<'owner> {
    pub fn request_id(&self) -> Uuid {
        self.request
    }
    /// A journal reservation must precede the first package attempt. This is
    /// checked on both sides of the journal's original exclusive reservation;
    /// it never renews a failed or completed backup source.
    pub fn validate_external_journal_reservation(
        &self,
        store: &Store,
        dispatch: &DispatchGuard<'_>,
        root: &Path,
    ) -> BackupResult<()> {
        if self.source.attempted
            || self.source.completed.is_some()
            || self.inspected.is_some()
            || self.compatibility.is_some()
        {
            return Err(BackupError::InvalidPackage);
        }
        self.validate_external_journal_root(store, dispatch, root)
    }
    /// Read-only containment check before an external intent journal is reserved.
    /// The journal owner must separately retain/revalidate its own directory;
    /// this check neither reserves it nor creates an installation capability.
    pub fn validate_external_journal_root(
        &self,
        store: &Store,
        dispatch: &DispatchGuard<'_>,
        root: &Path,
    ) -> BackupResult<()> {
        if !std::ptr::eq(store, self.store) || !std::ptr::eq(dispatch, self.dispatch) {
            return Err(BackupError::Drift);
        }
        self.verify_source()?;
        let external = Directory::open(root)?;
        external.verify()?;
        if external.id == self.locks.base.custody.root.id || external.id == self.source.root.id {
            return Err(BackupError::InvalidPackage);
        }
        for reserved in [
            &self.locks.base.custody.root.path,
            &self.source.root.path,
            &self.destination.path,
        ] {
            if external.path.starts_with(reserved) || reserved.starts_with(&external.path) {
                return Err(BackupError::InvalidPackage);
            }
        }
        self.verify_source()?;
        external.verify()
    }
    fn verify_source(&self) -> BackupResult<()> {
        self.store.validate_dispatch_guard(self.dispatch)?;
        self.locks.base.verify(&self.source.budget)?;
        if let Some(lock) = self.locks.selected {
            lock.verify(&self.source.budget)?;
        }
        if activation::selected(
            &self.locks.base.custody.root,
            &self.store.key,
            &self.source.budget,
        )? != self.selection
        {
            return Err(BackupError::Drift);
        }
        let (path, device, inode) = self
            .store
            .dispatch_gate
            .backup_database_identity(self.dispatch)?;
        if path != self.source.root.path.join("projects.db")
            || self.source.database_id != (Identity { device, inode })
        {
            return Err(BackupError::Drift);
        }
        self.source.verify()?;
        self.destination.parent.verify()?;
        if version(&self.source.connection, &self.source.budget)? != self.source_version {
            return Err(BackupError::Drift);
        }
        (self.native_quiescence)()?;
        if version(&self.source.connection, &self.source.budget)? != self.source_version {
            return Err(BackupError::Drift);
        }
        self.source.budget.check()
    }
    /// Creates the exact reserved UUID package once. Retries may only verify
    /// this live owner's completed package; interrupted attempts are historical.
    pub fn create_verified<'source>(
        &'source mut self,
    ) -> BackupResult<VerifiedUpgradeBackup<'source, 'owner>> {
        self.verify_source()?;
        if self.inspected.is_none() {
            let summary = self
                .source
                .write_to(self.request, self.destination.retained_clone()?)?;
            self.verify_source()?;
            let package =
                Package::open(&self.destination.path, &self.store.key, &self.source.budget)?;
            let pin = package_pin(&package, &self.store.key, &self.source.budget)?;
            package.verify(&self.store.key, &self.source.budget)?;
            if package_pin(&package, &self.store.key, &self.source.budget)? != pin
                || summary != BackupSummary::from(&package.manifest)
                || package.manifest.request_id != self.request
                || package.manifest.source_identity != self.source.root.id
                || package.attempt.source_identity != self.source.root.id
                || package.attempt.source_path
                    != self
                        .source
                        .root
                        .path
                        .to_str()
                        .ok_or(BackupError::InvalidPackage)?
                || package.attempt.destination_path
                    != self
                        .destination
                        .path
                        .to_str()
                        .ok_or(BackupError::InvalidPackage)?
                || summary.execution_available
            {
                return Err(BackupError::Drift);
            }
            let connection = keyed(
                &package.root.path.join("projects.db"),
                &self.store.key,
                true,
                &self.source.budget,
            )?;
            crate::verify_schema(&connection, &self.store.key)?;
            let journal = connection.query_row(
                "SELECT version FROM storage_format_versions WHERE format='direct_chat_journal'",
                [],
                |r| r.get::<_, i64>(0),
            )?;
            let indexed=connection.query_row("SELECT version FROM storage_format_versions WHERE format='ordinary_archive_records'",[],|r|r.get::<_,i64>(0)).optional()?;
            let request_claims = connection.query_row(
                "SELECT version FROM storage_format_versions WHERE format='request_claim_archive'",
                [], |r| r.get::<_, i64>(0),
            ).optional()?;
            let canonical_chat_evidence = connection.query_row("SELECT version FROM storage_format_versions WHERE format='canonical_chat_evidence'", [], |r|r.get::<_,i64>(0)).optional()?;
            let frozen = match crate::ordinary_archive::guard_legacy_writes(
                &connection,
                &self.store.key,
                std::iter::once(crate::ordinary_archive::SourceNamespace::Journal.key()),
            ) {
                Ok(()) => false,
                Err(Error::LegacyArchiveSourceFrozen) => true,
                Err(error) => return Err(error.into()),
            };
            let conversation_admission = connection.query_row("SELECT version FROM storage_format_versions WHERE format='conversation_admission'", [], |r|r.get::<_,i64>(0)).optional()?;
            self.compatibility = Some(Compatibility {
                conversation_admission,
                journal,
                indexed,
                request_claims,
                canonical_chat_evidence,
                activated: journal == crate::DIRECT_CHAT_JOURNAL_ACTIVATED_FORMAT,
                frozen,
            });
            self.inspected = Some(InspectedBackup {
                package,
                pin,
                summary,
            });
        }
        self.verify_completed()?;
        Ok(VerifiedUpgradeBackup { owner: self })
    }
    fn verify_completed(&self) -> BackupResult<()> {
        self.verify_source()?;
        let original = self.inspected.as_ref().ok_or(BackupError::InvalidPackage)?;
        let saved = self
            .source
            .completed_source
            .as_ref()
            .ok_or(BackupError::InvalidPackage)?;
        if saved.data_version != self.source_version
            || saved.blob_catalog != blob_catalog(&self.source.blobs, &self.source.budget)?
        {
            return Err(BackupError::Drift);
        }
        let package = original.reopen(&self.store.key, &self.source.budget)?;
        // Reauthenticate original source blob contents against the exact saved
        // package, not just timestamps or a summary with matching counts.
        verify_records(
            &package.pages,
            &self.source.blobs,
            &package.manifest,
            &self.store.key,
            &self.source.budget,
            None,
        )?;
        managed::verify_source(&self.source.root, &saved.managed, &self.source.budget)?;
        self.verify_source()
    }
}
impl VerifiedUpgradeBackup<'_, '_> {
    pub fn request_id(&self) -> Uuid {
        self.owner.request
    }
    pub fn summary(&self) -> &BackupSummary {
        &self
            .owner
            .inspected
            .as_ref()
            .expect("verified owner")
            .summary
    }
    /// Exact package binding observation, never a replacement for this retained
    /// capability. Includes authenticated metadata and physical package identity.
    pub fn package_binding_digest(&self) -> BackupResult<String> {
        self.revalidate()?;
        let original = self
            .owner
            .inspected
            .as_ref()
            .ok_or(BackupError::InvalidPackage)?;
        let mut hash = Sha256::new();
        hash.update(b"CodeSwitchOS/verified-upgrade-package-binding/v1\0");
        hash.update(self.owner.request.as_bytes());
        for bytes in [
            original.pin.path.as_os_str().as_bytes(),
            original.pin.metadata_sha256.as_bytes(),
        ] {
            hash.update((bytes.len() as u64).to_be_bytes());
            hash.update(bytes);
        }
        for identity in [&original.pin.root, &original.pin.pages, &original.pin.blobs] {
            hash.update(identity.device.to_be_bytes());
            hash.update(identity.inode.to_be_bytes());
        }
        self.owner.source.budget.check()?;
        Ok(hex::encode(hash.finalize()))
    }
    pub fn validate_external_journal_root(
        &self,
        store: &Store,
        dispatch: &DispatchGuard<'_>,
        root: &Path,
    ) -> BackupResult<()> {
        self.revalidate_with_dispatch(store, dispatch)?;
        self.owner
            .validate_external_journal_root(store, dispatch, root)
    }
    pub fn journal_format(&self) -> i64 {
        self.owner
            .compatibility
            .as_ref()
            .expect("verified compatibility")
            .journal
    }
    /// Authenticated from the exact keyed package inspected by this live owner.
    pub fn conversation_admission_format(&self) -> Option<i64> {
        self.owner
            .compatibility
            .as_ref()
            .expect("verified compatibility")
            .conversation_admission
    }
    pub fn indexed_record_format(&self) -> Option<i64> {
        self.owner
            .compatibility
            .as_ref()
            .expect("verified compatibility")
            .indexed
    }
    /// Actual keyed package format, captured after schema authentication. The
    /// source/version fence remains held by this original backup owner.
    pub fn request_claim_archive_format(&self) -> Option<i64> {
        self.owner
            .compatibility
            .as_ref()
            .expect("verified compatibility")
            .request_claims
    }
    /// Exact authenticated package marker, not this binary's supported default.
    /// The live source and package pin must still pass normal revalidation.
    pub fn canonical_chat_evidence_format(&self) -> Option<i64> {
        self.owner
            .compatibility
            .as_ref()
            .expect("verified compatibility")
            .canonical_chat_evidence
    }
    pub fn archive_activation_authenticated(&self) -> bool {
        self.owner
            .compatibility
            .as_ref()
            .expect("verified compatibility")
            .activated
    }
    /// A format-2 source can already forbid legacy journal/outbox writes.
    /// Binary compatibility must account for this retained freeze too.
    pub fn archive_migration_frozen(&self) -> bool {
        self.owner
            .compatibility
            .as_ref()
            .expect("verified compatibility")
            .frozen
    }
    /// Any later Store write, including release result bookkeeping, invalidates
    /// this snapshot capability. There is no data-version rebinding method.
    pub fn revalidate(&self) -> BackupResult<()> {
        self.owner.verify_completed()
    }
    pub fn revalidate_with_dispatch(
        &self,
        store: &Store,
        dispatch: &DispatchGuard<'_>,
    ) -> BackupResult<()> {
        if !std::ptr::eq(store, self.owner.store) || !std::ptr::eq(dispatch, self.owner.dispatch) {
            return Err(BackupError::Drift);
        }
        self.revalidate()
    }
}

#[cfg(test)]
#[path = "backup_live_source_tests.rs"]
mod tests;
