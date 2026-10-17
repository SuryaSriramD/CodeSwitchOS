//! Real disposable metadata roots only. No backup package, installed app,
//! signing, network or production enrollment is invoked by these fixtures.
use super::*;
use codeswitch_storage::RetainedApplicationLock;
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};

const KEY: [u8; 32] = [0x75; 32];
struct Fixture {
    _directory: tempfile::TempDir,
    root: PathBuf,
    _owner: RetainedApplicationLock,
    locks: ApplicationLockLease,
    store: Store,
    control: StartupControl,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let root = directory.path().canonicalize().unwrap();
        let owner = RetainedApplicationLock::acquire(&root).unwrap();
        // The exact original lease is retained before opening this Store.
        let locks = ApplicationLockLease::Retained {
            selected: None,
            base: owner.lease().unwrap(),
        };
        let store = Store::open(root.join("projects.db"), &KEY).unwrap();
        let control = StartupControl::new();
        control
            .stage(super::super::StartupStage::OpeningStore)
            .unwrap();
        Self {
            _directory: directory,
            root,
            _owner: owner,
            locks,
            store,
            control,
        }
    }
    fn observe(&self) -> Observation {
        *self.control.release_cohort.lock().unwrap()
    }
    fn initialize(&self) {
        self.control.retain_release_cohort(&self.store, &self.locks);
    }
    fn count(&self) -> i64 {
        let c = rusqlite::Connection::open(self.root.join("projects.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", "75".repeat(32)))
            .unwrap();
        c.query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
            .unwrap()
    }
}

#[test]
fn original_preopen_base_enrolls_once_and_retains_exact_request() {
    let f = Fixture::new();
    f.initialize();
    let first = f.observe();
    assert_eq!(first.stage, Stage::Recorded);
    let count = f.count();
    f.initialize();
    assert_eq!(f.count(), count);
    assert_eq!(f.observe(), first);
    let guard = f.store.dispatch_guard().unwrap();
    let stored = f.store.inspect_release_cohort(&guard).unwrap();
    assert_eq!(Some(stored.request_id), first.request);
    assert!(stored.historical && !stored.installation_available);
    assert!(f.store.take_fresh_creation(&guard).is_err());
}

#[test]
fn lost_commit_reply_reads_exact_original_without_another_write() {
    let f = Fixture::new();
    FAULT.set(2);
    f.initialize();
    assert_eq!(f.observe().stage, Stage::RecoveredOriginal);
    let original = f.observe();
    let count = f.count();
    f.initialize();
    assert_eq!(f.observe(), original);
    assert_eq!(f.count(), count);
    let guard = f.store.dispatch_guard().unwrap();
    assert_eq!(
        Some(f.store.inspect_release_cohort(&guard).unwrap().request_id),
        original.request
    );
}

#[test]
fn absent_after_uncertain_attempt_cannot_reroll_or_retry() {
    let f = Fixture::new();
    let before = f.count();
    FAULT.set(1);
    f.initialize();
    let original = f.observe();
    assert_eq!(original.stage, Stage::RecoveryRequired);
    assert!(original.request.is_some());
    f.initialize();
    assert_eq!(f.observe(), original);
    assert_eq!(f.count(), before);
    let guard = f.store.dispatch_guard().unwrap();
    assert!(f.store.inspect_release_cohort(&guard).is_err());
    assert!(f.store.take_fresh_creation(&guard).is_err());
}

#[test]
fn panic_after_commit_retains_original_uuid_and_poison_never_reenrolls() {
    let f = Fixture::new();
    FAULT.set(3);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f.initialize())).is_err());
    let state = *f.control.release_cohort.lock().unwrap_err().into_inner();
    assert_eq!(state.stage, Stage::RecoveryRequired);
    let count = f.count();
    f.initialize();
    assert_eq!(f.count(), count);
    let guard = f.store.dispatch_guard().unwrap();
    assert_eq!(
        state.request,
        Some(f.store.inspect_release_cohort(&guard).unwrap().request_id)
    );
    assert!(f.store.take_fresh_creation(&guard).is_err());
}

#[test]
fn reopened_unenrolled_base_cannot_enroll_but_existing_original_is_historical() {
    for enrolled in [false, true] {
        let mut f = Fixture::new();
        if enrolled {
            f.initialize();
        }
        let previous = f.observe();
        let before = f.count();
        // Reopen the same original locked base. The old Store is dropped as
        // part of assignment; no new application lease is acquired.
        f.store = Store::open(f.root.join("projects.db"), &KEY).unwrap();
        f.control = StartupControl::new();
        f.control
            .stage(super::super::StartupStage::OpeningStore)
            .unwrap();
        f.initialize();
        assert_eq!(f.count(), before);
        if enrolled {
            assert_eq!(f.observe().stage, Stage::ExistingObserved);
            assert_eq!(f.observe().request, previous.request);
        } else {
            assert_eq!(f.observe().stage, Stage::Unavailable);
            assert_eq!(f.observe().request, None);
        }
    }
}

#[test]
fn selected_lease_or_retained_restore_marker_refuses_even_existing_enrollment() {
    for selected in [false, true] {
        let mut f = Fixture::new();
        f.initialize();
        let before = f.count();
        f.control = StartupControl::new();
        if selected {
            f.locks = ApplicationLockLease::Retained {
                selected: Some(f._owner.lease().unwrap()),
                base: f._owner.lease().unwrap(),
            };
        } else {
            fs::create_dir(f.root.join("restored-stores")).unwrap();
        }
        f.initialize();
        assert_eq!(f.observe().stage, Stage::Unavailable);
        assert_eq!(f.observe().request, None);
        assert_eq!(f.count(), before);
    }
}

#[test]
fn preexisting_empty_database_leaf_never_counts_as_current_open_creation() {
    let mut f = Fixture::new();
    let other = f.root.join("preexisting");
    fs::create_dir(&other).unwrap();
    fs::set_permissions(&other, fs::Permissions::from_mode(0o700)).unwrap();
    let owner = RetainedApplicationLock::acquire(&other).unwrap();
    let locks = ApplicationLockLease::Retained {
        selected: None,
        base: owner.lease().unwrap(),
    };
    fs::File::create(other.join("projects.db")).unwrap();
    let store = Store::open(other.join("projects.db"), &KEY).unwrap();
    f.control.retain_release_cohort(&store, &locks);
    assert_eq!(f.observe().stage, Stage::Unavailable);
    let guard = store.dispatch_guard().unwrap();
    assert!(store.inspect_release_cohort(&guard).is_err());
    // Keep the original fixture intact; it was never substituted into the call.
    f.control = StartupControl::new();
    f.initialize();
    assert_eq!(f.observe().stage, Stage::Recorded);
}

#[test]
fn stopped_startup_and_foreign_lock_never_consume_a_fresh_enrollment() {
    let f = Fixture::new();
    let before = f.count();
    f.control.stop_token().cancel();
    f.initialize();
    assert_eq!(f.observe().stage, Stage::Unavailable);
    assert_eq!(f.count(), before);
    let other = Fixture::new();
    let control = StartupControl::new();
    control.retain_release_cohort(&f.store, &other.locks);
    assert_eq!(
        control.release_cohort.lock().unwrap().stage,
        Stage::Unavailable
    );
    assert_eq!(f.count(), before);
    let guard = f.store.dispatch_guard().unwrap();
    assert!(f.store.take_fresh_creation(&guard).is_ok());
}

#[test]
fn actual_startup_creation_cohort_and_blob_join_prepares_without_freezing_consumers() {
    for lost_ack in [false, true] {
        let f = Fixture::new();
        let blobs = BlobStore::open(f.root.join("blobs"), &KEY).unwrap();
        if lost_ack {
            FAULT.set(2);
        }
        let prepared = f
            .control
            .retain_release_cohort_and_prepare_archive(&f.store, &f.locks, &blobs)
            .unwrap();
        assert_eq!(
            f.observe().archive_original,
            Some(prepared.original_request_id())
        );
        assert_eq!(
            f.observe().stage,
            if lost_ack {
                Stage::RecoveredOriginal
            } else {
                Stage::Recorded
            }
        );
        let before = f.count();
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f
            .store
            .read_archive_migration_freeze(&gate)
            .unwrap()
            .is_none());
        assert!(f
            .store
            .read_archive_activation_with_dispatch(&gate)
            .unwrap()
            .is_none());
        drop(gate);
        assert!(f
            .control
            .retain_release_cohort_and_prepare_archive(&f.store, &f.locks, &blobs)
            .is_none());
        drop(prepared);
        assert_eq!(f.count(), before);
    }
}
#[test]
fn failed_or_reopened_cohort_and_unknown_blobs_cannot_prepare_new_archive_original() {
    for cause in 0..3 {
        let mut f = Fixture::new();
        let blobs = BlobStore::open(f.root.join("blobs"), &KEY).unwrap();
        match cause {
            0 => FAULT.set(1),
            1 => {
                f.initialize();
                f.store = Store::open(f.root.join("projects.db"), &KEY).unwrap();
                f.control = StartupControl::new();
            }
            _ => fs::write(f.root.join("blobs/retained"), b"protected").unwrap(),
        }
        assert!(f
            .control
            .retain_release_cohort_and_prepare_archive(&f.store, &f.locks, &blobs)
            .is_none());
        assert_eq!(f.observe().archive_original, None);
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f
            .store
            .read_archive_migration_freeze(&gate)
            .unwrap()
            .is_none());
        if cause == 2 {
            assert_eq!(f.observe().stage, Stage::Recorded);
            assert_eq!(
                fs::read(f.root.join("blobs/retained")).unwrap(),
                b"protected"
            );
        }
    }
}
