//! Disposable metadata-only fixtures. No backup package, installed bundle,
//! native enrollment caller, keychain, download or installation is exercised.
use super::*;
use crate::{RetainedApplicationLock, RetainedApplicationLockLease};
use rusqlite::params;
use serde_json::json;
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::PathBuf,
};

const MATERIAL: [u8; 32] = [0x74; 32];
struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    store: Store,
    _lock: RetainedApplicationLock,
    lease: RetainedApplicationLockLease,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let root = dir.path().canonicalize().unwrap();
        let lock = RetainedApplicationLock::acquire(&root).unwrap();
        let lease = lock.lease().unwrap();
        let store = Store::open(root.join("projects.db"), &MATERIAL).unwrap();
        Self {
            _dir: dir,
            root,
            store,
            _lock: lock,
            lease,
        }
    }
    fn prepare(&self, guard: &DispatchGuard<'_>) -> ReleaseCohortEnrollment<'_, '_> {
        let base = self
            .store
            .release_base_with_dispatch(guard, &self.lease)
            .unwrap();
        let creation = self.store.take_fresh_creation(guard).unwrap();
        self.store
            .prepare_release_cohort_enrollment(guard, base, creation)
            .unwrap()
    }
    fn enroll(&self) -> ReleaseCohortObservation {
        let guard = self.store.dispatch_guard().unwrap();
        self.prepare(&guard).persist(&guard).unwrap()
    }
    fn raw(&self) -> Connection {
        let c = Connection::open(self.root.join("projects.db")).unwrap();
        crate::configure_keyed(&c, &MATERIAL).unwrap();
        // Corruption is confined to this independent fixture connection.
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        c
    }
    fn current(&self) -> Result<Uuid> {
        let guard = self.store.dispatch_guard()?;
        let base = self
            .store
            .release_base_with_dispatch(&guard, &self.lease)
            .map_err(|_| Error::IntegrityFailed)?;
        self.store
            .current_release_cohort(&guard, base)?
            .cohort_id_with_dispatch(&self.store, &guard)
    }
}
fn command_count(store: &Store) -> u64 {
    store
        .lock()
        .unwrap()
        .query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn actual_fresh_creation_enrolls_one_original_with_authenticated_current_borrow() {
    let f = Fixture::new();
    let guard = f.store.dispatch_guard().unwrap();
    let mut original = f.prepare(&guard);
    let request = original.request_id();
    assert!(original.inspect_original(&guard).is_err());
    let receipt = original.persist(&guard).unwrap();
    assert_eq!(receipt.request_id, request);
    assert_eq!(receipt.cohort_id, cohort_id(&MATERIAL).unwrap());
    assert!(receipt.historical && !receipt.installation_available);
    assert_eq!(original.inspect_original(&guard).unwrap(), receipt);
    let count = command_count(&f.store);
    assert!(original.persist(&guard).is_err());
    assert_eq!(command_count(&f.store), count);
    assert!(f.store.take_fresh_creation(&guard).is_err());
    let base = f
        .store
        .release_base_with_dispatch(&guard, &f.lease)
        .unwrap();
    let current = f.store.current_release_cohort(&guard, base).unwrap();
    assert_eq!(
        current.cohort_id_with_dispatch(&f.store, &guard).unwrap(),
        receipt.cohort_id
    );
}

#[test]
fn recreated_metadata_with_same_key_never_randomly_rerolls_cohort() {
    let first = Fixture::new().enroll();
    let second = Fixture::new().enroll();
    assert_eq!(first.cohort_id, second.cohort_id);
    assert_ne!(first.request_id, second.request_id);
    assert_ne!(first.cohort_id, cohort_id(&[0x75; 32]).unwrap());
    assert_eq!(first.cohort_id.get_version_num(), 8);
}

#[test]
fn reopened_enrollment_is_historical_until_joined_to_actual_locked_base() {
    let f = Fixture::new();
    let receipt = f.enroll();
    let reopened = Store::open(f.root.join("projects.db"), &MATERIAL).unwrap();
    let guard = reopened.dispatch_guard().unwrap();
    assert!(reopened.take_fresh_creation(&guard).is_err());
    assert_eq!(reopened.inspect_release_cohort(&guard).unwrap(), receipt);
    let base = reopened
        .release_base_with_dispatch(&guard, &f.lease)
        .unwrap();
    let current = reopened.current_release_cohort(&guard, base).unwrap();
    assert_eq!(
        current.cohort_id_with_dispatch(&reopened, &guard).unwrap(),
        receipt.cohort_id
    );
    assert!(current.cohort_id_with_dispatch(&f.store, &guard).is_err());
}

#[test]
fn reopened_missing_enrollment_and_lost_creation_witness_never_offer_new_enrollment() {
    let f = Fixture::new();
    {
        let guard = f.store.dispatch_guard().unwrap();
        drop(f.prepare(&guard));
        assert!(f.store.take_fresh_creation(&guard).is_err());
        assert!(f.store.inspect_release_cohort(&guard).is_err());
    }
    let reopened = Store::open(f.root.join("projects.db"), &MATERIAL).unwrap();
    let guard = reopened.dispatch_guard().unwrap();
    assert!(reopened.take_fresh_creation(&guard).is_err());
    let base = reopened
        .release_base_with_dispatch(&guard, &f.lease)
        .unwrap();
    assert!(reopened.current_release_cohort(&guard, base).is_err());
}

#[test]
fn before_commit_fault_stays_spent_with_no_readback_authority() {
    let f = Fixture::new();
    let guard = f.store.dispatch_guard().unwrap();
    let mut original = f.prepare(&guard);
    let count = command_count(&f.store);
    FAULT.set(1);
    assert!(original.persist(&guard).is_err());
    assert!(original.inspect_original(&guard).is_err());
    assert!(original.persist(&guard).is_err());
    assert!(f.store.take_fresh_creation(&guard).is_err());
    assert_eq!(command_count(&f.store), count);
}

#[test]
fn lost_commit_ack_allows_only_exact_original_read_without_another_write() {
    let f = Fixture::new();
    let guard = f.store.dispatch_guard().unwrap();
    let mut original = f.prepare(&guard);
    FAULT.set(2);
    assert!(original.persist(&guard).is_err());
    let count = command_count(&f.store);
    let recovered = original.inspect_original(&guard).unwrap();
    assert_eq!(recovered.request_id, original.request_id());
    assert!(recovered.historical && !recovered.installation_available);
    assert!(original.persist(&guard).is_err());
    assert_eq!(original.inspect_original(&guard).unwrap(), recovered);
    assert_eq!(command_count(&f.store), count);
}

#[test]
fn foreign_store_guard_and_original_lock_cannot_substitute_for_base_custody() {
    let a = Fixture::new();
    let b = Fixture::new();
    let ga = a.store.dispatch_guard().unwrap();
    let gb = b.store.dispatch_guard().unwrap();
    assert!(a.store.release_base_with_dispatch(&gb, &a.lease).is_err());
    assert!(a.store.release_base_with_dispatch(&ga, &b.lease).is_err());
    let base = a.store.release_base_with_dispatch(&ga, &a.lease).unwrap();
    assert!(base.revalidate_with_dispatch(&b.store, &gb).is_err());
    let creation = a.store.take_fresh_creation(&ga).unwrap();
    assert!(b
        .store
        .prepare_release_cohort_enrollment(&gb, base, creation)
        .is_err());
}

#[test]
fn every_retained_restore_marker_blocks_current_base_even_without_active_pointer() {
    for name in [
        "activation.enc",
        "active-store.enc",
        "restored-stores",
        ".active-store-unfinished.enc",
    ] {
        let f = Fixture::new();
        f.enroll();
        let guard = f.store.dispatch_guard().unwrap();
        let base = f
            .store
            .release_base_with_dispatch(&guard, &f.lease)
            .unwrap();
        let current = f.store.current_release_cohort(&guard, base).unwrap();
        if name == "restored-stores" {
            fs::create_dir(f.root.join(name)).unwrap();
        } else {
            fs::write(f.root.join(name), b"retained unproven selection").unwrap();
        }
        assert!(
            current.revalidate_with_dispatch(&f.store, &guard).is_err(),
            "{name}"
        );
        assert!(
            f.store
                .release_base_with_dispatch(&guard, &f.lease)
                .is_err(),
            "{name}"
        );
        // The surviving immutable cohort is history, not current selection.
        assert!(f.store.inspect_release_cohort(&guard).unwrap().historical);
    }
}

#[test]
fn authenticated_restored_selection_and_selected_root_cannot_masquerade_as_base() {
    let f = Fixture::new();
    f.enroll();
    let id = Uuid::new_v4();
    let selected = f.root.join("restored-stores").join(id.to_string());
    fs::create_dir(f.root.join("restored-stores")).unwrap();
    fs::create_dir(&selected).unwrap();
    for path in [f.root.join("restored-stores"), selected.clone()] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let meta = fs::metadata(&selected).unwrap();
    let value = json!({
        "version":2,"id":id,"previous":null,"source_package":Uuid::new_v4(),
        "root":{"device":meta.dev(),"inode":meta.ino()},"managed_workspaces":false
    });
    let bytes = crate::backup_codec::encode_activation(&MATERIAL, &value, &mut || Ok(())).unwrap();
    for path in [
        selected.join("activation.enc"),
        f.root.join("active-store.enc"),
    ] {
        fs::write(&path, &bytes).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert_eq!(
        crate::active_store_path(&f.root, &MATERIAL).unwrap(),
        selected
    );
    assert!(f.current().is_err());
    fs::remove_file(f.root.join("active-store.enc")).unwrap();
    assert!(f.current().is_err()); // independent surviving restore evidence
                                   // No copy or restore runs: this is only a disposable selected-root marker.
    let selected_lock = RetainedApplicationLock::acquire(&selected).unwrap();
    let lease = selected_lock.lease().unwrap();
    let store = Store::open(selected.join("projects.db"), &MATERIAL).unwrap();
    let guard = store.dispatch_guard().unwrap();
    assert!(store.release_base_with_dispatch(&guard, &lease).is_err());
}

#[test]
fn changed_database_leaf_cannot_rebind_current_base_to_same_key_copy() {
    let f = Fixture::new();
    f.enroll();
    let guard = f.store.dispatch_guard().unwrap();
    let base = f
        .store
        .release_base_with_dispatch(&guard, &f.lease)
        .unwrap();
    fs::rename(f.root.join("projects.db"), f.root.join("original.db")).unwrap();
    fs::write(
        f.root.join("projects.db"),
        b"not the original held database",
    )
    .unwrap();
    assert!(base.revalidate_with_dispatch(&f.store, &guard).is_err());
}

#[test]
fn missing_head_or_original_and_retained_only_anchors_are_never_current() {
    for mode in 0..4 {
        let f = Fixture::new();
        f.enroll();
        let raw = f.raw();
        raw.execute("DELETE FROM projections WHERE projection_key=?1", [KEY])
            .unwrap();
        raw.execute(
            "DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",
            [KEY],
        )
        .unwrap();
        if mode > 0 {
            raw.execute("DELETE FROM commands WHERE command_id=?1", [COMMAND])
                .unwrap();
        }
        if mode == 2 {
            raw.execute(
                "DELETE FROM data_inventory_records WHERE record_kind='command' AND record_id=?1",
                [COMMAND],
            )
            .unwrap();
        }
        if mode == 3 {
            raw.execute(
                "DELETE FROM data_inventory_commits WHERE command_id=?1",
                [COMMAND],
            )
            .unwrap();
        }
        drop(raw);
        assert!(f.current().is_err());
        // Reopening can refuse integrity early or later at this exact read; it
        // must never recreate a current cohort or current-open creation owner.
        let reopened = Store::open(f.root.join("projects.db"), &MATERIAL);
        if let Ok(reopened) = reopened {
            let guard = reopened.dispatch_guard().unwrap();
            assert!(reopened.take_fresh_creation(&guard).is_err());
            assert!(reopened.inspect_release_cohort(&guard).is_err());
        }
    }
}

#[test]
fn intact_enrollment_does_not_hide_missing_q_or_private_write_footprint() {
    for footprint in [false, true] {
        let f = Fixture::new();
        f.enroll();
        let raw = f.raw();
        let command: String = if footprint {
            raw.query_row("SELECT command_id FROM commands WHERE projection_key LIKE 'execution.continuity.footprint.v1.%' AND projection_json LIKE '%release.cohort.enrollment.v1%'", [], |r| r.get(0)).unwrap()
        } else {
            raw.query_row("SELECT command_id FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')=?1", [COMMAND], |r| r.get(0)).unwrap()
        };
        raw.execute("DELETE FROM commands WHERE command_id=?1", [&command])
            .unwrap();
        assert_eq!(
            raw.query_row(
                "SELECT count(*) FROM commands WHERE command_id=?1",
                [COMMAND],
                |r| r.get::<_, u64>(0)
            )
            .unwrap(),
            1
        );
        drop(raw);
        assert!(f.current().is_err());
    }
}

#[test]
fn modified_cohort_or_original_event_never_becomes_native_current_input() {
    for event in [false, true] {
        let f = Fixture::new();
        f.enroll();
        let raw = f.raw();
        if event {
            raw.execute(
                "UPDATE events SET payload_json=?1 WHERE kind='releaseCohortEnrolled'",
                ["{}"],
            )
            .unwrap();
        } else {
            raw.execute("UPDATE projections SET value_json=json_set(value_json,'$.cohortId',?1) WHERE projection_key=?2", params![Uuid::new_v4().to_string(), KEY]).unwrap();
        }
        drop(raw);
        assert!(f.current().is_err());
    }
}

#[test]
fn later_unrelated_originals_do_not_rewrite_or_invalidate_exact_enrollment_receipt() {
    let f = Fixture::new();
    let first = f.enroll();
    f.store
        .commit(
            "fixture.unrelated",
            0,
            "fixture-later-original",
            &json!({"unrelated":true}),
            &[],
        )
        .unwrap();
    assert_eq!(f.current().unwrap(), first.cohort_id);
    let guard = f.store.dispatch_guard().unwrap();
    let count = command_count(&f.store);
    assert_eq!(f.store.inspect_release_cohort(&guard).unwrap(), first);
    assert_eq!(command_count(&f.store), count);
}
