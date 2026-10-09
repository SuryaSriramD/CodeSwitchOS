//! Current native base selection, not installation novelty or restore authority.
//! A coherent manual transplant of the whole database into an otherwise clean
//! base cannot be detected here. Cohort semantics are deliberately per retained
//! encryption key/profile, never globally unique installation semantics.
use super::*;

const BASE_ENTRIES: usize = 4096;

/// Borrows the actual open Store and original startup lock lease. It cannot be
/// constructed from a path, selection JSON, historical receipt or Boolean.
/// Native callers must supply their original base lease, not acquire a new lock
/// to manufacture startup provenance. No writer/quiescence assertion is made.
pub struct CurrentReleaseBase<'store, 'lease> {
    store: &'store Store,
    lease: &'lease RetainedApplicationLockLease,
    database: Identity,
}

impl Store {
    pub fn release_base_with_dispatch<'store, 'lease>(
        &'store self,
        dispatch: &DispatchGuard<'_>,
        lease: &'lease RetainedApplicationLockLease,
    ) -> BackupResult<CurrentReleaseBase<'store, 'lease>> {
        self.validate_dispatch_guard(dispatch)?;
        let (_, device, inode) = self.dispatch_gate.backup_database_identity(dispatch)?;
        let base = CurrentReleaseBase {
            store: self,
            lease,
            database: Identity { device, inode },
        };
        base.revalidate_with_dispatch(self, dispatch)?;
        Ok(base)
    }
}

impl CurrentReleaseBase<'_, '_> {
    pub fn revalidate_with_dispatch(
        &self,
        store: &Store,
        dispatch: &DispatchGuard<'_>,
    ) -> BackupResult<()> {
        if !std::ptr::eq(store, self.store) {
            return Err(BackupError::Drift);
        }
        store.validate_dispatch_guard(dispatch)?;
        let budget = Budget::new(BackupOptions::default())?;
        self.lease.custody.verify(&budget)?;
        let root = &self.lease.custody.root;
        // Authenticate a present selection rather than interpreting a bad
        // envelope as absence. Any restored selection remains quarantined.
        if activation::selected(root, &store.key, &budget)?.is_some() {
            return Err(BackupError::Drift);
        }
        // A deleted active pointer cannot hide retained restore/selection
        // evidence. Even an empty or malformed survivor requires recovery.
        let names = root.names(BASE_ENTRIES, &budget)?;
        if names.iter().any(|name| {
            matches!(
                name.as_str(),
                "restored-stores" | "activation.enc" | "active-store.enc"
            ) || name.starts_with(".active-store-")
        }) {
            return Err(BackupError::Drift);
        }
        let (path, device, inode) = store.dispatch_gate.backup_database_identity(dispatch)?;
        if path != root.path.join("projects.db")
            || self.database != (Identity { device, inode })
            || identity(&regular(&root.read("projects.db")?)?) != self.database
        {
            return Err(BackupError::Drift);
        }
        self.lease.custody.verify(&budget)?;
        // Re-observe the whole bounded selection namespace after the actual
        // database descriptor check, with the original dispatch still held.
        if root.names(BASE_ENTRIES, &budget)? != names
            || activation::selected(root, &store.key, &budget)?.is_some()
        {
            return Err(BackupError::Drift);
        }
        store.validate_dispatch_guard(dispatch)?;
        budget.check()
    }
}
