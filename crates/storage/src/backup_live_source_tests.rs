use super::*;
use crate::{BlobStore, CommitResult};
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
fn private_temp() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}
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
        let dir = private_temp();
        let parent = Directory::open(&fs::canonicalize(dir.path()).unwrap()).unwrap();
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
    assert_eq!(verified.conversation_admission_format(), Some(1));
    assert_eq!(
        verified.journal_format(),
        crate::DIRECT_CHAT_JOURNAL_DEFAULT_FORMAT
    );
    assert_eq!(
        verified.indexed_record_format(),
        Some(i64::from(crate::ordinary_archive::INDEXED_RECORD_FORMAT))
    );
    assert_eq!(verified.canonical_chat_evidence_format(), Some(1));
    assert!(!verified.archive_activation_authenticated());
    assert_eq!(verified.request_claim_archive_format(), Some(1));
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
        unsafe { libc::flock(f.lock.custody.lock.as_raw_fd(), libc::LOCK_UN) },
        0
    );
    assert!(matches!(
        f.prepare(&gate, Uuid::new_v4()),
        Err(BackupError::Drift)
    ));
    let _competitor = RetainedApplicationLock::acquire(f.lock.root_path()).unwrap();
    assert!(!f.destination.path().exists());
}
// Deliberately violates the private custody invariant to document why the
// supplemental probe is not a kernel proof of uninterrupted ownership. No
// production owner/lease API provides the descriptor needed for this injection.
#[test]
fn private_unlock_then_competitor_exposes_probe_limit_not_supported_custody() {
    let f = Fixture::new();
    assert_eq!(
        unsafe { libc::flock(f.lock.custody.lock.as_raw_fd(), libc::LOCK_UN) },
        0
    );
    let _competitor = RetainedApplicationLock::acquire(f.lock.root_path()).unwrap();
    f.lock
        .verify(&Budget::new(BackupOptions::default()).unwrap())
        .unwrap();
    assert!(!f.destination.path().exists());
}
#[test]
fn typed_job_leases_keep_original_custody_until_last_lease_drops() {
    let dir = private_temp();
    let owner = RetainedApplicationLock::acquire(dir.path()).unwrap();
    let first = owner.lease().unwrap();
    let second = first.try_clone().unwrap();
    drop(owner);
    first.verify_root(dir.path()).unwrap();
    assert!(matches!(
        RetainedApplicationLock::acquire(dir.path()),
        Err(BackupError::Busy)
    ));
    drop(first);
    second.verify_root(dir.path()).unwrap();
    assert!(matches!(
        RetainedApplicationLock::acquire(dir.path()),
        Err(BackupError::Busy)
    ));
    drop(second);
    RetainedApplicationLock::acquire(dir.path()).unwrap();
}
#[test]
fn typed_lease_rejects_foreign_root_and_replaced_lock_path() {
    let f = Fixture::new();
    let other = Fixture::new();
    let lease = f.lock.lease().unwrap();
    assert!(matches!(
        lease.verify_root(other.lock.root_path()),
        Err(BackupError::Drift)
    ));
    let path = f.lock.root_path().join("application.lock");
    fs::rename(&path, f.lock.root_path().join("original.lock")).unwrap();
    let replacement = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    assert!(matches!(
        lease.verify_root(f.lock.root_path()),
        Err(BackupError::Drift)
    ));
    drop(replacement);
}
#[test]
fn typed_startup_adapter_opens_only_retained_root_and_preserves_job_custody() {
    let dir = private_temp();
    let root = Directory::open(&fs::canonicalize(dir.path()).unwrap())
        .unwrap()
        .create_dir("source")
        .unwrap();
    let owner = RetainedApplicationLock::acquire(&root.path).unwrap();
    let lease = owner.lease().unwrap();
    let mut stages = Vec::new();
    let (store, receipt) = owner
        .open_with_upgrade_backup_observed(
            dir.path().join("backups"),
            &KEY,
            Uuid::new_v4(),
            BackupOptions::default(),
            |stage| {
                stages.push(stage);
                Ok(())
            },
        )
        .unwrap();
    assert!(receipt.is_none());
    assert_eq!(
        stages,
        vec![UpgradeStage::Inspecting, UpgradeStage::OpeningStore]
    );
    store.integrity_check().unwrap();
    assert!(!dir.path().join("backups").exists());
    drop(store);
    drop(owner);
    lease.verify_root(&root.path).unwrap();
    assert!(matches!(
        RetainedApplicationLock::acquire(&root.path),
        Err(BackupError::Busy)
    ));
}
#[test]
fn typed_startup_adapter_authenticates_legacy_backup_and_observer_cancellation() {
    let dir = private_temp();
    let root = Directory::open(&fs::canonicalize(dir.path()).unwrap())
        .unwrap()
        .create_dir("source")
        .unwrap();
    let owner = RetainedApplicationLock::acquire(&root.path).unwrap();
    let legacy = crate::commit_engine::legacy_fixture::LegacyFixture::new(
        &root.path.join("projects.db"),
        &KEY,
        3,
    );
    crate::BlobStore::open(root.path.join("blobs"), &KEY).unwrap();
    drop(legacy.finish());
    let mut stages = Vec::new();
    let (store, receipt) = owner
        .open_with_upgrade_backup_observed(
            dir.path().join("backups"),
            &KEY,
            Uuid::new_v4(),
            BackupOptions::default(),
            |stage| {
                stages.push(stage);
                Ok(())
            },
        )
        .unwrap();
    assert!(receipt.is_some());
    assert_eq!(
        stages,
        vec![
            UpgradeStage::Inspecting,
            UpgradeStage::BackingUp,
            UpgradeStage::VerifyingBackup,
            UpgradeStage::Migrating
        ]
    );
    store.integrity_check().unwrap();
    drop(store);
    let cancelled = owner.open_with_upgrade_backup_observed(
        dir.path().join("backups"),
        &KEY,
        Uuid::new_v4(),
        BackupOptions::default(),
        |stage| {
            if stage == UpgradeStage::OpeningStore {
                Err(BackupError::Interrupted)
            } else {
                Ok(())
            }
        },
    );
    assert!(matches!(cancelled, Err(BackupError::Interrupted)));
    owner.lease().unwrap().verify_root(&root.path).unwrap();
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
    // Version-1 activation recovers inherited root aliases from the original
    // authenticated recovery manifest/backup attempt. Build a real restored
    // generation rather than claiming that a DB/blob copy has that provenance.
    let package_id = Uuid::new_v4();
    {
        let gate = f.store.dispatch_guard().unwrap();
        let mut source = f.prepare(&gate, package_id).unwrap();
        assert_eq!(source.create_verified().unwrap().request_id(), package_id);
    }
    let root = Directory::open(f.lock.root_path()).unwrap();
    let stores = root.create_dir("restored-stores").unwrap();
    let id = Uuid::new_v4();
    let restored = restore_backup_to_new(
        f.destination.path(),
        stores.path.join(id.to_string()),
        &KEY,
        Uuid::new_v4(),
        BackupOptions::default(),
    )
    .unwrap();
    assert_eq!(restored.backup.request_id, package_id);
    let selected = Directory::open(&restored.directory).unwrap();
    assert!(selected.path.join("recovery.enc").is_file());
    assert!(selected.path.join("backup-attempt.enc").is_file());
    let destination = BackupDestination::open_existing_parent(
        f.dir.path().join("backups").join("selected-package"),
    )
    .unwrap();
    let selected_lock = RetainedApplicationLock::acquire(&selected.path).unwrap();
    let store = Store::open(selected.path.join("projects.db"), &KEY).unwrap();
    let selection:activation::Selection=serde_json::from_value(json!({"version":1,"id":id.to_string(),"previous":null,"source_package":package_id.to_string(),"root":selected.id,"managed_workspaces":false})).unwrap();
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
            &destination,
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
            &destination,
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

#[test]
fn external_journal_root_cannot_overlap_source_or_package_and_does_not_create_package() {
    let f = Fixture::new();
    let gate = f.store.dispatch_guard().unwrap();
    let source = f.prepare(&gate, Uuid::new_v4()).unwrap();
    let external = Directory::open(f.dir.path())
        .unwrap()
        .create_dir("external-journal")
        .unwrap();
    source
        .validate_external_journal_root(&f.store, &gate, &external.path)
        .unwrap();
    for path in [
        f.dir.path().to_path_buf(),
        f.lock.root_path().to_path_buf(),
        f.lock.root_path().join("blobs"),
        f.dir.path().join("backups"),
    ] {
        assert!(source
            .validate_external_journal_root(&f.store, &gate, &path)
            .is_err());
    }
    let alias = f.dir.path().join("external-alias");
    std::os::unix::fs::symlink(&external.path, &alias).unwrap();
    assert!(source
        .validate_external_journal_root(&f.store, &gate, &alias)
        .is_err());
    assert!(!f.destination.path().exists());
}
#[test]
fn external_journal_validation_requires_exact_source_guard_and_retained_directory() {
    let f = Fixture::new();
    let other = Fixture::new();
    let gate = f.store.dispatch_guard().unwrap();
    let foreign = other.store.dispatch_guard().unwrap();
    let source = f.prepare(&gate, Uuid::new_v4()).unwrap();
    let external = Directory::open(f.dir.path())
        .unwrap()
        .create_dir("external-journal")
        .unwrap();
    assert!(source
        .validate_external_journal_root(&other.store, &foreign, &external.path)
        .is_err());
    fs::set_permissions(&external.path, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(source
        .validate_external_journal_root(&f.store, &gate, &external.path)
        .is_err());
    assert!(!f.destination.path().exists());
}
#[test]
fn external_intent_file_preserves_source_snapshot_but_package_digest_never_masks_store_write() {
    let f = Fixture::new();
    let gate = f.store.dispatch_guard().unwrap();
    let mut source = f.prepare(&gate, Uuid::new_v4()).unwrap();
    let external = Directory::open(f.dir.path())
        .unwrap()
        .create_dir("external-journal")
        .unwrap();
    source
        .validate_external_journal_reservation(&f.store, &gate, &external.path)
        .unwrap();
    external
        .create("original-intent")
        .unwrap()
        .write_all(b"external original intent")
        .unwrap();
    let verified = source.create_verified().unwrap();
    assert!(verified
        .owner
        .validate_external_journal_reservation(&f.store, &gate, &external.path)
        .is_err());
    let digest = verified.package_binding_digest().unwrap();
    assert_eq!(digest.len(), 64);
    assert_eq!(verified.package_binding_digest().unwrap(), digest);
    verified
        .validate_external_journal_root(&f.store, &gate, &external.path)
        .unwrap();
    external
        .create("published-intent")
        .unwrap()
        .write_all(b"external original publication")
        .unwrap();
    assert_eq!(verified.package_binding_digest().unwrap(), digest);
    assert!(verified
        .validate_external_journal_root(&f.store, &gate, f.destination.path())
        .is_err());
    f.mutate(&gate).unwrap();
    assert!(verified.package_binding_digest().is_err());
}

#[test]
fn actual_native_format_two_is_in_the_authenticated_borrowed_upgrade_package() {
    let f = Fixture::new();
    crate::canonical_chat_evidence::tests::publish_fixture(&f.store);
    let gate = f.store.dispatch_guard().unwrap();
    let mut source = f.prepare(&gate, Uuid::new_v4()).unwrap();
    let verified = source.create_verified().unwrap();
    assert_eq!(verified.canonical_chat_evidence_format(), Some(2));
    verified.revalidate_with_dispatch(&f.store, &gate).unwrap();
}
