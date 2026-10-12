use super::*;
use crate::{RetainedApplicationLock, RetainedApplicationLockLease};
use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};
const KEY: [u8; 32] = [0x9b; 32];
struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    _lock: RetainedApplicationLock,
    lease: RetainedApplicationLockLease,
    store: Store,
    blobs: BlobStore,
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
        let store = Store::open(root.join("projects.db"), &KEY).unwrap();
        let blobs = BlobStore::open(root.join("blobs"), &KEY).unwrap();
        Self {
            _dir: dir,
            root,
            _lock: lock,
            lease,
            store,
            blobs,
        }
    }
    fn creation_and_cohort(&self) -> FreshArchiveBootstrap {
        let gate = self.store.dispatch_guard().unwrap();
        let mut creation = self.store.take_fresh_creation(&gate).unwrap();
        let original = creation.take_archive_bootstrap(&gate, &self.blobs).unwrap();
        assert!(creation.take_archive_bootstrap(&gate, &self.blobs).is_err());
        let base = self
            .store
            .release_base_with_dispatch(&gate, &self.lease)
            .unwrap();
        self.store
            .prepare_release_cohort_enrollment(&gate, base, creation)
            .unwrap()
            .persist(&gate)
            .unwrap();
        original
    }
    fn pending(&self) -> PendingFreshArchiveBootstrap {
        let original = self.creation_and_cohort();
        let gate = self.store.dispatch_guard().unwrap();
        let base = self
            .store
            .release_base_with_dispatch(&gate, &self.lease)
            .unwrap();
        self.store
            .prepare_fresh_archive_bootstrap(&gate, &base, original)
            .unwrap()
    }
    fn counts(&self) -> (u64, u64, u64) {
        self.store.lock().unwrap().query_row("SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM events),(SELECT count(*) FROM request_claim_roots)", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()
    }
    fn raw(&self) -> Connection {
        let c = Connection::open(self.root.join("projects.db")).unwrap();
        crate::configure_keyed(&c, &KEY).unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        c
    }
}
#[test]
fn actual_creation_derivative_and_closed_recipe_recover_only_original_metadata() {
    let f = Fixture::new();
    let mut pending = f.pending();
    let id = pending.original_request_id();
    let gate = f.store.dispatch_guard().unwrap();
    let base = f.store.release_base_with_dispatch(&gate, &f.lease).unwrap();
    assert!(f
        .store
        .read_archive_migration_freeze(&gate)
        .unwrap()
        .is_none());
    let freeze = f
        .store
        .persist_fresh_archive_bootstrap(&gate, &base, &mut pending)
        .unwrap();
    assert_eq!(freeze.manifest.journal.through_revision, 0);
    assert_eq!(freeze.manifest.outbox_stages.through_revision, 0);
    let before = f.counts();
    assert!(f
        .store
        .persist_fresh_archive_bootstrap(&gate, &base, &mut pending)
        .is_err());
    let recovered = f
        .store
        .inspect_fresh_archive_bootstrap(&gate, &base, &f.blobs)
        .unwrap()
        .unwrap();
    assert_eq!(recovered.original_request_id(), id);
    recovered.revalidate(&f.store, &gate, &base).unwrap();
    assert_eq!(f.counts(), before);
    assert!(f
        .store
        .read_archive_activation_with_dispatch(&gate)
        .unwrap()
        .is_none());
    assert_eq!(
        f.store
            .lock()
            .unwrap()
            .query_row(
                "SELECT version FROM storage_format_versions WHERE format='direct_chat_journal'",
                [],
                |r| r.get::<_, u64>(0)
            )
            .unwrap(),
        2
    );
    drop(gate);
    let reopened = Store::open(f.root.join("projects.db"), &KEY).unwrap();
    let gate = reopened.dispatch_guard().unwrap();
    let base = reopened
        .release_base_with_dispatch(&gate, &f.lease)
        .unwrap();
    assert!(reopened.take_fresh_creation(&gate).is_err());
    let cold = reopened
        .inspect_fresh_archive_bootstrap(&gate, &base, &f.blobs)
        .unwrap()
        .unwrap();
    assert_eq!(cold.original_request_id(), id);
    assert_eq!(cold.epoch(), freeze.manifest.epoch);
    cold.revalidate(&reopened, &gate, &base).unwrap();
    assert!(recovered.revalidate(&reopened, &gate, &base).is_err());
    assert_eq!(f.counts(), before);
}
#[test]
fn intent_crash_and_lost_ack_never_allocate_a_second_original() {
    for committed in [false, true] {
        let f = Fixture::new();
        let mut pending = f.pending();
        let original = pending.original_request_id();
        let before = f.counts();
        let gate = f.store.dispatch_guard().unwrap();
        let base = f.store.release_base_with_dispatch(&gate, &f.lease).unwrap();
        assert!(f
            .store
            .persist_fresh_archive_bootstrap_observed(&gate, &base, &mut pending, |at| {
                if at
                    == if committed {
                        observation::CommitBoundary::Committed
                    } else {
                        observation::CommitBoundary::BeforeCommit
                    }
                {
                    Err(Error::InvalidInput)
                } else {
                    Ok(())
                }
            })
            .is_err());
        let after = f.counts();
        assert!(f
            .store
            .persist_fresh_archive_bootstrap(&gate, &base, &mut pending)
            .is_err());
        let recovered = f
            .store
            .inspect_fresh_archive_bootstrap(&gate, &base, &f.blobs)
            .unwrap();
        if committed {
            assert_eq!(recovered.unwrap().original_request_id(), original);
            assert!(after.0 > before.0);
        } else {
            assert!(recovered.is_none());
            assert_eq!(after, before);
        }
        assert_eq!(f.counts(), after);
        assert!(f.store.take_fresh_creation(&gate).is_err());
        assert!(f
            .store
            .read_archive_activation_with_dispatch(&gate)
            .unwrap()
            .is_none());
    }
}
#[test]
fn late_source_or_unknown_physical_entry_refuses_without_freezing_legacy() {
    for physical in [false, true] {
        let f = Fixture::new();
        let mut pending = f.pending();
        if physical {
            fs::write(f.root.join("blobs/unknown"), b"protected orphan").unwrap();
        } else {
            f.store
                .commit("late.source", 0, "late-source", &json!({"v":1}), &[])
                .unwrap();
        }
        let before = f.counts();
        let gate = f.store.dispatch_guard().unwrap();
        let base = f.store.release_base_with_dispatch(&gate, &f.lease).unwrap();
        assert!(f
            .store
            .persist_fresh_archive_bootstrap(&gate, &base, &mut pending)
            .is_err());
        assert!(f
            .store
            .read_archive_migration_freeze(&gate)
            .unwrap()
            .is_none());
        assert_eq!(f.counts(), before);
        if physical {
            assert_eq!(
                fs::read(f.root.join("blobs/unknown")).unwrap(),
                b"protected orphan"
            );
        }
    }
}
#[test]
fn derivative_is_spent_on_failed_physical_proof_and_existing_store_cannot_issue() {
    let f = Fixture::new();
    fs::write(f.root.join("blobs/unknown"), b"protected").unwrap();
    let gate = f.store.dispatch_guard().unwrap();
    let mut creation = f.store.take_fresh_creation(&gate).unwrap();
    assert!(creation.take_archive_bootstrap(&gate, &f.blobs).is_err());
    fs::remove_file(f.root.join("blobs/unknown")).unwrap();
    assert!(creation.take_archive_bootstrap(&gate, &f.blobs).is_err());
    drop(gate);
    let other = Store::open(f.root.join("projects.db"), &KEY).unwrap();
    let gate = other.dispatch_guard().unwrap();
    assert!(other.take_fresh_creation(&gate).is_err());
}
#[test]
fn missing_descriptor_private_witness_or_extra_survivor_never_reconstructs_bootstrap() {
    for damage in 0..4 {
        let f = Fixture::new();
        let mut pending = f.pending();
        let gate = f.store.dispatch_guard().unwrap();
        let base = f.store.release_base_with_dispatch(&gate, &f.lease).unwrap();
        f.store
            .persist_fresh_archive_bootstrap(&gate, &base, &mut pending)
            .unwrap();
        let original = pending.original_request_id();
        let c = f.raw();
        match damage {
            0 => {
                c.execute("UPDATE projections SET value_json=json_remove(value_json,'$.freshBootstrap') WHERE projection_key=?1", [STATE_KEY]).unwrap();
            }
            1 => {
                c.execute(
                    "DELETE FROM commands WHERE command_id=?1",
                    [format!(
                        "execution-continuity:footprint:v1:{}",
                        hex::encode(Sha256::digest(original.to_string().as_bytes()))
                    )],
                )
                .unwrap();
            }
            2 => {
                c.execute("INSERT INTO projections(projection_key,revision,value_json) VALUES('forged.source',1,'{}')", []).unwrap();
            }
            _ => {
                c.execute("UPDATE projections SET value_json=json_set(value_json,'$.freshBootstrap.original',?1) WHERE projection_key=?2", params![Uuid::new_v4().to_string(),STATE_KEY]).unwrap();
            }
        }
        drop(c);
        let before = f.counts();
        assert!(f
            .store
            .inspect_fresh_archive_bootstrap(&gate, &base, &f.blobs)
            .is_err());
        assert_eq!(f.counts(), before);
    }
}
#[test]
fn generic_freeze_preserves_old_bytes_and_has_no_fresh_descriptor() {
    let f = Fixture::new();
    let _ = f.creation_and_cohort();
    let gate = f.store.dispatch_guard().unwrap();
    let freeze = f
        .store
        .begin_archive_migration(&gate, &"a".repeat(64), 0)
        .unwrap();
    let p = f.store.load_projection(STATE_KEY).unwrap().unwrap();
    assert!(p.value.get("freshBootstrap").is_none());
    let decoded: FrozenRecord = serde_json::from_value(p.value.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), p.value);
    assert_eq!(
        f.store.read_archive_migration_freeze(&gate).unwrap(),
        Some(freeze)
    );
    let base = f.store.release_base_with_dispatch(&gate, &f.lease).unwrap();
    assert!(f
        .store
        .inspect_fresh_archive_bootstrap(&gate, &base, &f.blobs)
        .unwrap()
        .is_none());
}

#[test]
fn empty_directory_from_another_copy_cannot_hide_real_application_blobs() {
    let f = Fixture::new();
    fs::write(f.root.join("blobs/retained"), b"protected orphan").unwrap();
    let foreign = BlobStore::open(f.root.join("foreign-blobs"), &KEY).unwrap();
    let gate = f.store.dispatch_guard().unwrap();
    let mut creation = f.store.take_fresh_creation(&gate).unwrap();
    let before = f.counts();
    assert!(creation.take_archive_bootstrap(&gate, &foreign).is_err());
    assert!(creation.take_archive_bootstrap(&gate, &f.blobs).is_err());
    assert_eq!(f.counts(), before);
    assert_eq!(
        fs::read(f.root.join("blobs/retained")).unwrap(),
        b"protected orphan"
    );
}

#[test]
fn fixed_metadata_controls_complete_atomically_and_cold_readback_does_not_activate() {
    let f = Fixture::new();
    let mut pending = f.pending();
    let validation = pending.descriptor.validation_original;
    let accounting = pending.descriptor.accounting_original;
    let gate = f.store.dispatch_guard().unwrap();
    let base = f.store.release_base_with_dispatch(&gate, &f.lease).unwrap();
    f.store
        .persist_fresh_archive_bootstrap(&gate, &base, &mut pending)
        .unwrap();
    let mut recovery = f
        .store
        .inspect_fresh_archive_bootstrap(&gate, &base, &f.blobs)
        .unwrap()
        .unwrap();
    assert!(!recovery.metadata_complete());
    f.store
        .complete_fresh_archive_metadata(&gate, &base, &mut recovery)
        .unwrap();
    assert!(recovery.metadata_complete());
    let c = f.store.lock().unwrap();
    assert_eq!(
        request_claims::historical_root_state(&c, &KEY).unwrap(),
        Some((recovery.epoch(), 3, accounting.to_string()))
    );
    let ids: Vec<String> = c.prepare("SELECT command_id FROM commands WHERE projection_key='ordinary.archive.v1.migration-bodies' ORDER BY CAST(json_extract(result_json,'$.revision') AS INTEGER)").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
    assert_eq!(ids, vec![validation.to_string(), accounting.to_string()]);
    drop(c);
    let before = f.counts();
    assert!(f
        .store
        .complete_fresh_archive_metadata(&gate, &base, &mut recovery)
        .is_err());
    assert!(f
        .store
        .read_archive_activation_with_dispatch(&gate)
        .unwrap()
        .is_none());
    drop(gate);
    let reopened = Store::open(f.root.join("projects.db"), &KEY).unwrap();
    let gate = reopened.dispatch_guard().unwrap();
    let base = reopened
        .release_base_with_dispatch(&gate, &f.lease)
        .unwrap();
    let mut cold = reopened
        .inspect_fresh_archive_bootstrap(&gate, &base, &f.blobs)
        .unwrap()
        .unwrap();
    assert!(cold.metadata_complete());
    reopened
        .complete_fresh_archive_metadata(&gate, &base, &mut cold)
        .unwrap();
    assert_eq!(f.counts(), before);
    assert!(reopened
        .read_archive_activation_with_dispatch(&gate)
        .unwrap()
        .is_none());
}
#[test]
fn partial_metadata_crash_rolls_back_both_controls_and_same_fixed_originals_resume() {
    for committed in [false, true] {
        let f = Fixture::new();
        let mut pending = f.pending();
        let validation = pending.descriptor.validation_original;
        let accounting = pending.descriptor.accounting_original;
        let gate = f.store.dispatch_guard().unwrap();
        let base = f.store.release_base_with_dispatch(&gate, &f.lease).unwrap();
        f.store
            .persist_fresh_archive_bootstrap(&gate, &base, &mut pending)
            .unwrap();
        let mut recovery = f
            .store
            .inspect_fresh_archive_bootstrap(&gate, &base, &f.blobs)
            .unwrap()
            .unwrap();
        let before = f.counts();
        let mut stages = 0;
        assert!(f
            .store
            .complete_fresh_archive_metadata_observed(&gate, &base, &mut recovery, |at| {
                if at == observation::CommitBoundary::ProjectionStaged {
                    stages += 1;
                }
                if (committed && at == observation::CommitBoundary::Committed)
                    || (!committed
                        && at == observation::CommitBoundary::ProjectionStaged
                        && stages == 2)
                {
                    Err(Error::InvalidInput)
                } else {
                    Ok(())
                }
            })
            .is_err());
        let after = f.counts();
        if !committed {
            assert_eq!(after, before);
        } else {
            assert!(after.0 > before.0);
        }
        assert!(f
            .store
            .complete_fresh_archive_metadata(&gate, &base, &mut recovery)
            .is_err());
        assert!(f
            .store
            .read_archive_activation_with_dispatch(&gate)
            .unwrap()
            .is_none());
        drop(gate);
        let reopened = Store::open(f.root.join("projects.db"), &KEY).unwrap();
        let gate = reopened.dispatch_guard().unwrap();
        let base = reopened
            .release_base_with_dispatch(&gate, &f.lease)
            .unwrap();
        let mut cold = reopened
            .inspect_fresh_archive_bootstrap(&gate, &base, &f.blobs)
            .unwrap()
            .unwrap();
        assert_eq!(cold.metadata_complete(), committed);
        assert_eq!(cold.descriptor.validation_original, validation);
        assert_eq!(cold.descriptor.accounting_original, accounting);
        reopened
            .complete_fresh_archive_metadata(&gate, &base, &mut cold)
            .unwrap();
        let finished = f.counts();
        assert_eq!(finished.2, 3);
        if committed {
            assert_eq!(finished, after);
        }
        assert!(reopened
            .read_archive_activation_with_dispatch(&gate)
            .unwrap()
            .is_none());
        let cold = reopened
            .inspect_fresh_archive_bootstrap(&gate, &base, &f.blobs)
            .unwrap()
            .unwrap();
        cold.revalidate(&reopened, &gate, &base).unwrap();
        assert!(cold.metadata_complete());
        assert_eq!(f.counts(), finished);
    }
}
