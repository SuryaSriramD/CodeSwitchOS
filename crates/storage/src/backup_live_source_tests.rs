use super::*;
use crate::{BlobStore, CommitResult};
use serde_json::json;
const KEY: [u8; 32] = [219; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    blobs: BlobStore,
    lock: RetainedApplicationLock,
    destination: BackupDestination,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let parent = Directory::open(dir.path()).unwrap();
        let source = parent.create_dir("source").unwrap();
        let backups = parent.create_dir("backups").unwrap();
        let lock = RetainedApplicationLock::acquire(&source.path).unwrap();
        let store = Store::open(source.path.join("projects.db"), &KEY).unwrap();
        let blobs = BlobStore::open(source.path.join("blobs"), &KEY).unwrap();
        // Original installer bookkeeping is part of the captured source, not a
        // success write silently allowed after the snapshot.
        store
            .commit(
                "upgrade-intent",
                0,
                "original-upgrade-intent",
                &json!({"prepared":true}),
                &[],
            )
            .unwrap();
        let destination =
            BackupDestination::open_existing_parent(backups.path.join("original-package")).unwrap();
        Self {
            dir,
            store,
            blobs,
            lock,
            destination,
        }
    }
    fn prepare<'a>(
        &'a self,
        gate: &'a DispatchGuard<'a>,
        request: Uuid,
    ) -> BackupResult<UpgradeBackupSource<'a>> {
        self.store.prepare_upgrade_backup(
            gate,
            UpgradeBackupLocks {
                base: &self.lock,
                selected: None,
            },
            request,
            &self.destination,
            BackupOptions::default(),
            || Ok(()),
        )
    }
    fn mutate(&self, gate: &DispatchGuard<'_>) -> crate::Result<CommitResult> {
        self.store.commit_with_updates_with_dispatch(
            gate,
            "upgrade-intent",
            1,
            "post-snapshot-result",
            &json!({"prepared":true,"result":true}),
            &[],
            &[],
            &[],
        )
    }
}
#[test]
fn original_store_source_creates_and_revalidates_one_exact_borrowed_package() {
    let f = Fixture::new();
    f.blobs.put(b"original recovery content").unwrap();
    let gate = f.store.dispatch_guard().unwrap();
    let request = Uuid::new_v4();
    let mut source = f.prepare(&gate, request).unwrap();
    let verified = source.create_verified().unwrap();
    assert_eq!(verified.request_id(), request);
    assert_eq!(verified.summary().request_id, request);
    assert_eq!(
        verified.summary().schema_version,
        crate::supported_schema_version() as u64
    );
    assert_eq!(
        verified.journal_format(),
        crate::DIRECT_CHAT_JOURNAL_DEFAULT_FORMAT
    );
    assert_eq!(
        verified.indexed_record_format(),
        Some(i64::from(crate::ordinary_archive::INDEXED_RECORD_FORMAT))
    );
    assert!(!verified.archive_activation_authenticated());
    assert!(!verified.archive_migration_frozen());
    assert!(!verified.summary().execution_available);
    verified.revalidate_with_dispatch(&f.store, &gate).unwrap();
    assert!(f.destination.path().is_dir());
}
#[test]
fn opaque_application_lock_rejects_competitors_and_detects_explicit_unlock_without_reacquiring() {
    let f = Fixture::new();
    assert!(matches!(
        RetainedApplicationLock::acquire(f.lock.root_path()),
        Err(BackupError::Busy)
    ));
    let gate = f.store.dispatch_guard().unwrap();
    assert_eq!(
        unsafe { libc::flock(f.lock.as_file().as_raw_fd(), libc::LOCK_UN) },
        0
    );
    assert!(matches!(
        f.prepare(&gate, Uuid::new_v4()),
        Err(BackupError::Drift)
    ));
    let _competitor = RetainedApplicationLock::acquire(f.lock.root_path()).unwrap();
    assert!(!f.destination.path().exists());
}
#[test]
fn wrong_store_or_retained_lock_refuses_before_any_destination_effect() {
    let f = Fixture::new();
    let other = Fixture::new();
    let foreign = other.store.dispatch_guard().unwrap();
    assert!(f.prepare(&foreign, Uuid::new_v4()).is_err());
    drop(foreign);
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .prepare_upgrade_backup(
            &gate,
            UpgradeBackupLocks {
                base: &other.lock,
                selected: None
            },
            Uuid::new_v4(),
            &f.destination,
            BackupOptions::default(),
            || Ok(())
        )
        .is_err());
    assert!(!f.destination.path().exists());
}
#[test]
fn store_write_after_preparation_refuses_before_copy_and_never_rebinds_snapshot() {
    let f = Fixture::new();
    let gate = f.store.dispatch_guard().unwrap();
    let mut source = f.prepare(&gate, Uuid::new_v4()).unwrap();
    f.mutate(&gate).unwrap();
    assert!(matches!(source.create_verified(), Err(BackupError::Drift)));
    assert!(!f.destination.path().exists());
}
#[test]
fn even_original_release_success_bookkeeping_invalidates_verified_source() {
    let f = Fixture::new();
    let gate = f.store.dispatch_guard().unwrap();
    let mut source = f.prepare(&gate, Uuid::new_v4()).unwrap();
    let verified = source.create_verified().unwrap();
    f.mutate(&gate).unwrap();
    assert!(matches!(verified.revalidate(), Err(BackupError::Drift)));
    assert!(f.destination.path().is_dir());
}
#[test]
fn native_quiescence_revocation_and_stop_are_sticky_before_effects() {
    for cancelled in [false, true] {
        let f = Fixture::new();
        let gate = f.store.dispatch_guard().unwrap();
        let quiescent = std::cell::Cell::new(true);
        let stop = BackupStop::new();
        let mut source = f
            .store
            .prepare_upgrade_backup(
                &gate,
                UpgradeBackupLocks {
                    base: &f.lock,
                    selected: None,
                },
                Uuid::new_v4(),
                &f.destination,
                BackupOptions {
                    stop: stop.clone(),
                    ..Default::default()
                },
                || {
                    if quiescent.get() {
                        Ok(())
                    } else {
                        Err(BackupError::Drift)
                    }
                },
            )
            .unwrap();
        if cancelled {
            stop.cancel();
        } else {
            quiescent.set(false);
        }
        assert!(source.create_verified().is_err());
        assert!(!f.destination.path().exists());
    }
}
#[test]
fn same_live_owner_recovers_completed_reply_but_new_owner_cannot_adopt_package() {
    let f = Fixture::new();
    let gate = f.store.dispatch_guard().unwrap();
    let request = Uuid::new_v4();
    let mut source = f.prepare(&gate, request).unwrap();
    let summary = source.create_verified().unwrap().summary().clone();
    let original = stamp(&File::open(f.destination.path().join("manifest.enc")).unwrap()).unwrap();
    {
        let retried = source.create_verified().unwrap();
        assert_eq!(retried.summary(), &summary);
        assert_eq!(
            stamp(&File::open(f.destination.path().join("manifest.enc")).unwrap()).unwrap(),
            original
        );
    }
    drop(source);
    assert!(matches!(
        f.prepare(&gate, request),
        Err(BackupError::DestinationExists)
    ));
}
#[test]
fn package_or_source_blob_and_managed_namespace_drift_revokes_borrowed_capability() {
    for corruption in 0..3 {
        let f = Fixture::new();
        let blob = f.blobs.put(b"captured source blob").unwrap();
        let gate = f.store.dispatch_guard().unwrap();
        let mut source = f.prepare(&gate, Uuid::new_v4()).unwrap();
        let verified = source.create_verified().unwrap();
        match corruption {
            0 => fs::write(
                f.destination.path().join("manifest.enc"),
                b"changed original manifest",
            )
            .unwrap(),
            1 => fs::write(
                f.lock
                    .root_path()
                    .join("blobs")
                    .join(format!("{}.blob", blob.hash)),
                b"changed ciphertext",
            )
            .unwrap(),
            _ => {
                Directory::open(f.lock.root_path())
                    .unwrap()
                    .create_dir("workspaces")
                    .unwrap();
            }
        }
        assert!(verified.revalidate().is_err());
    }
}
#[test]
fn replaced_database_or_destination_parent_never_becomes_the_original_source() {
    for database in [false, true] {
        let f = Fixture::new();
        let gate = f.store.dispatch_guard().unwrap();
        let mut source = f.prepare(&gate, Uuid::new_v4()).unwrap();
        if database {
            let path = f.lock.root_path().join("projects.db");
            fs::rename(&path, f.lock.root_path().join("original.db")).unwrap();
            File::create(&path).unwrap();
        } else {
            fs::rename(
                f.dir.path().join("backups"),
                f.dir.path().join("original-backups"),
            )
            .unwrap();
            Directory::open(f.dir.path())
                .unwrap()
                .create_dir("backups")
                .unwrap();
        }
        assert!(source.create_verified().is_err());
        assert!(!f.destination.path().exists());
    }
}

#[test]
fn selected_generation_requires_both_original_locks_and_unchanged_authenticated_selection() {
    let f = Fixture::new();
    let root = Directory::open(f.lock.root_path()).unwrap();
    let stores = root.create_dir("restored-stores").unwrap();
    let id = Uuid::new_v4();
    let selected = stores.create_dir(&id.to_string()).unwrap();
    f.store
        .backup_to(selected.path.join("projects.db"))
        .unwrap();
    BlobStore::open(selected.path.join("blobs"), &KEY).unwrap();
    let selected_lock = RetainedApplicationLock::acquire(&selected.path).unwrap();
    let store = Store::open(selected.path.join("projects.db"), &KEY).unwrap();
    let selection:activation::Selection=serde_json::from_value(json!({"version":1,"id":id.to_string(),"previous":null,"source_package":Uuid::new_v4().to_string(),"root":selected.id,"managed_workspaces":false})).unwrap();
    let budget = Budget::new(BackupOptions::default()).unwrap();
    let encoded = codec::encode_activation(&KEY, &selection, &mut || budget.check()).unwrap();
    selected.write("activation.enc", &encoded, &budget).unwrap();
    root.write("active-store.enc", &encoded, &budget).unwrap();
    let gate = store.dispatch_guard().unwrap();
    assert!(store
        .prepare_upgrade_backup(
            &gate,
            UpgradeBackupLocks {
                base: &f.lock,
                selected: None
            },
            Uuid::new_v4(),
            &f.destination,
            BackupOptions::default(),
            || Ok(())
        )
        .is_err());
    let mut source = store
        .prepare_upgrade_backup(
            &gate,
            UpgradeBackupLocks {
                base: &f.lock,
                selected: Some(&selected_lock),
            },
            Uuid::new_v4(),
            &f.destination,
            BackupOptions::default(),
            || Ok(()),
        )
        .unwrap();
    let verified = source.create_verified().unwrap();
    verified.revalidate_with_dispatch(&store, &gate).unwrap();
    assert!(verified.revalidate_with_dispatch(&f.store, &gate).is_err());
    fs::remove_file(root.path.join("active-store.enc")).unwrap();
    assert!(verified.revalidate().is_err());
}
#[test]
fn verified_package_distinguishes_frozen_legacy_sources_from_activated_archive() {
    let f = Fixture::new();
    let gate = f.store.dispatch_guard().unwrap();
    f.store
        .begin_archive_migration(&gate, &"a".repeat(64), 0)
        .unwrap();
    let mut source = f.prepare(&gate, Uuid::new_v4()).unwrap();
    let verified = source.create_verified().unwrap();
    assert!(verified.archive_migration_frozen());
    assert!(!verified.archive_activation_authenticated());
    assert_eq!(
        verified.journal_format(),
        crate::DIRECT_CHAT_JOURNAL_DEFAULT_FORMAT
    );
    verified.revalidate().unwrap();
}
