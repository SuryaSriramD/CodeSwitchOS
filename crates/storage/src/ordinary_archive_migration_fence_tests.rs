use super::*;
use serde_json::json;
use std::sync::{Arc, Barrier};
const APP_KEY: [u8; 32] = [191; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("freeze.db"), &APP_KEY).unwrap();
        Self { dir, store }
    }
    fn freeze(&self) -> ArchiveMigrationFreeze {
        let gate = self.store.dispatch_guard().unwrap();
        self.store
            .begin_archive_migration(&gate, &"a".repeat(64), 0)
            .unwrap()
    }
    fn seed(&self, namespace: SourceNamespace) -> Value {
        let value = json!({"conversations":[]});
        let owner = application();
        self.store
            .commit_with_inventory(
                namespace.key(),
                0,
                namespace.key(),
                &value,
                &[],
                &[],
                &[],
                &CommitInventory {
                    primary: owner.clone(),
                    command: owner,
                    companions: Default::default(),
                    events: vec![],
                },
            )
            .unwrap();
        value
    }
    fn new_write(&self, namespace: SourceNamespace) -> Result<CommitResult> {
        self.store.commit(
            namespace.key(),
            1,
            "new-source-command",
            &json!({"conversations":[],"proposals":{}}),
            &[],
        )
    }
}
#[test]
fn frozen_sources_refuse_new_generic_primary_and_inventoried_companion_writes() {
    for namespace in [SourceNamespace::Journal, SourceNamespace::OutboxStages] {
        let f = Fixture::new();
        let original = f.seed(namespace);
        f.freeze();
        assert!(matches!(
            f.new_write(namespace),
            Err(Error::LegacyArchiveSourceFrozen)
        ));
        let owner = application();
        let inventory = CommitInventory {
            primary: owner.clone(),
            command: owner.clone(),
            companions: [(namespace.key().to_owned(), owner.clone())]
                .into_iter()
                .collect(),
            events: vec![owner],
        };
        let updates = [ProjectionUpdate {
            key: namespace.key().into(),
            expected_revision: 1,
            value: json!({"changed":true}),
        }];
        let events = [NewEvent::new(
            "application",
            "attemptedFrozenWrite",
            json!({}),
        )];
        assert!(matches!(
            f.store.commit_with_inventory(
                "unrelated-primary",
                0,
                "companion-attempt",
                &json!({}),
                &events,
                &updates,
                &[],
                &inventory
            ),
            Err(Error::LegacyArchiveSourceFrozen)
        ));
        assert!(f
            .store
            .load_projection("unrelated-primary")
            .unwrap()
            .is_none());
        let c = f.store.lock().unwrap();
        let staged: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM events WHERE kind='attemptedFrozenWrite') OR EXISTS(SELECT 1 FROM commands WHERE command_id='companion-attempt')", [], |r| r.get(0)).unwrap();
        assert!(!staged);
        drop(c);
        assert_eq!(
            f.store
                .load_projection(namespace.key())
                .unwrap()
                .unwrap()
                .value,
            original
        );
        f.store
            .commit("unrelated-primary", 0, "unrelated-allowed", &json!({}), &[])
            .unwrap();
    }
}
#[test]
fn frozen_empty_source_cannot_be_created_as_primary_or_generic_companion() {
    let f = Fixture::new();
    f.freeze();
    for namespace in [SourceNamespace::Journal, SourceNamespace::OutboxStages] {
        assert!(matches!(
            f.store
                .commit(namespace.key(), 0, namespace.key(), &json!({}), &[]),
            Err(Error::LegacyArchiveSourceFrozen)
        ));
        let updates = [ProjectionUpdate {
            key: namespace.key().into(),
            expected_revision: 0,
            value: json!({}),
        }];
        assert!(matches!(
            f.store.commit_observed(
                "generic-primary",
                0,
                "generic-companion",
                &json!({}),
                &[],
                &updates,
                &[],
                |_| Ok(())
            ),
            Err(Error::LegacyArchiveSourceFrozen)
        ));
        assert!(f.store.load_projection(namespace.key()).unwrap().is_none());
        assert!(f
            .store
            .load_projection("generic-primary")
            .unwrap()
            .is_none());
    }
}
#[test]
fn exact_original_recovery_after_freeze_is_read_only_and_fingerprint_stays_unchanged() {
    for namespace in [SourceNamespace::Journal, SourceNamespace::OutboxStages] {
        let f = Fixture::new();
        let value = f.seed(namespace);
        let fingerprint: String = f
            .store
            .lock()
            .unwrap()
            .query_row(
                "SELECT request_hash FROM commands WHERE command_id=?1",
                [namespace.key()],
                |r| r.get(0),
            )
            .unwrap();
        f.freeze();
        let before: u64 = f
            .store
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM commands", [], |r| r.get(0))
            .unwrap();
        let owner = application();
        let receipt = f
            .store
            .commit_with_inventory(
                namespace.key(),
                0,
                namespace.key(),
                &value,
                &[],
                &[],
                &[],
                &CommitInventory {
                    primary: owner.clone(),
                    command: owner,
                    companions: Default::default(),
                    events: vec![],
                },
            )
            .unwrap();
        assert!(receipt.duplicate);
        let c = f.store.lock().unwrap();
        assert_eq!(
            c.query_row("SELECT COUNT(*) FROM commands", [], |r| r.get::<_, u64>(0))
                .unwrap(),
            before
        );
        assert_eq!(
            c.query_row(
                "SELECT request_hash FROM commands WHERE command_id=?1",
                [namespace.key()],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            fingerprint
        );
        drop(c);
        assert!(matches!(
            f.store.commit(
                namespace.key(),
                0,
                namespace.key(),
                &json!({"changed":true}),
                &[]
            ),
            Err(Error::IdempotencyConflict)
        ));
        assert!(matches!(
            f.new_write(namespace),
            Err(Error::LegacyArchiveSourceFrozen)
        ));
    }
}
#[test]
fn source_lost_ack_recovers_original_after_freeze_without_replaying_writes() {
    let f = Fixture::new();
    let value = json!({"conversations":[]});
    // Actual legacy journal saves have no events. Source capture deliberately
    // refuses event-bearing receipts rather than broadening migration inputs.
    let events = [];
    assert!(matches!(
        f.store.commit_observed(
            SourceNamespace::Journal.key(),
            0,
            "lost-source-ack",
            &value,
            &events,
            &[],
            &[],
            |boundary| {
                if boundary == observation::CommitBoundary::Committed {
                    Err(Error::InvalidInput)
                } else {
                    Ok(())
                }
            }
        ),
        Err(Error::InvalidInput)
    ));
    f.freeze();
    let counts = || {
        f.store
            .lock()
            .unwrap()
            .query_row(
                "SELECT (SELECT COUNT(*) FROM commands), (SELECT COUNT(*) FROM events)",
                [],
                |r| Ok((r.get::<_, u64>(0)?, r.get::<_, u64>(1)?)),
            )
            .unwrap()
    };
    let before = counts();
    let receipt = f
        .store
        .commit(
            SourceNamespace::Journal.key(),
            0,
            "lost-source-ack",
            &value,
            &events,
        )
        .unwrap();
    assert!(receipt.duplicate);
    assert_eq!(counts(), before);
    assert_eq!(
        f.store
            .load_projection(SourceNamespace::Journal.key())
            .unwrap()
            .unwrap()
            .revision,
        1
    );
    assert!(matches!(
        f.new_write(SourceNamespace::Journal),
        Err(Error::LegacyArchiveSourceFrozen)
    ));
}
#[test]
fn freeze_crashes_are_atomic_and_lost_ack_keeps_durable_write_fence_after_reopen() {
    use observation::CommitBoundary::*;
    for point in [
        TransactionOpened,
        EventStaged,
        EventsStaged,
        ProjectionStaged,
        BeforeCommit,
        Committed,
    ] {
        let f = Fixture::new();
        f.seed(SourceNamespace::Journal);
        let gate = f.store.dispatch_guard().unwrap();
        assert!(matches!(
            f.store
                .begin_archive_migration_observed(&gate, &"a".repeat(64), 0, |boundary| {
                    if boundary == point {
                        Err(Error::InvalidInput)
                    } else {
                        Ok(())
                    }
                }),
            Err(Error::InvalidInput)
        ));
        drop(gate);
        let reopened = Store::open(f.dir.path().join("freeze.db"), &APP_KEY).unwrap();
        let gate = reopened.dispatch_guard().unwrap();
        let frozen = reopened.read_archive_migration_freeze(&gate).unwrap();
        assert_eq!(frozen.is_some(), point == Committed);
        if let Some(original) = frozen {
            assert_eq!(
                reopened
                    .begin_archive_migration(&gate, &"a".repeat(64), 0)
                    .unwrap(),
                original
            );
        }
        drop(gate);
        let write = reopened.commit(
            SourceNamespace::Journal.key(),
            1,
            "after-freeze-fault",
            &json!({"conversations":[]}),
            &[],
        );
        if point == Committed {
            assert!(matches!(write, Err(Error::LegacyArchiveSourceFrozen)));
        } else {
            assert!(!write.unwrap().duplicate);
        }
    }
}
#[test]
fn missing_corrupt_or_rolled_back_freeze_and_root_never_unfreeze_sources() {
    for mode in 0..6 {
        let f = Fixture::new();
        f.seed(SourceNamespace::Journal);
        f.freeze();
        {
            let c = f.store.lock().unwrap();
            c.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
            match mode {
                0 => {
                    c.execute(
                        "DELETE FROM projections WHERE projection_key=?1",
                        [STATE_KEY],
                    )
                    .unwrap();
                }
                1 => {
                    c.execute(
                        "UPDATE projections SET value_json='{}' WHERE projection_key=?1",
                        [STATE_KEY],
                    )
                    .unwrap();
                }
                2 => {
                    c.execute(
                        "UPDATE projections SET revision=2 WHERE projection_key=?1",
                        [STATE_KEY],
                    )
                    .unwrap();
                }
                3 => {
                    c.execute("DELETE FROM commands WHERE projection_key=?1", [STATE_KEY])
                        .unwrap();
                    c.execute(
                        "DELETE FROM projections WHERE projection_key=?1",
                        [STATE_KEY],
                    )
                    .unwrap();
                    c.execute("DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1", [STATE_KEY]).unwrap();
                }
                4 => {
                    c.execute("DELETE FROM request_claim_roots", []).unwrap();
                }
                _ => {
                    c.execute(
                        "UPDATE request_claim_head SET revision=0,commit_digest=NULL",
                        [],
                    )
                    .unwrap();
                }
            }
        }
        assert!(f.new_write(SourceNamespace::Journal).is_err());
        assert!(f
            .store
            .commit(
                SourceNamespace::OutboxStages.key(),
                0,
                "tampered-outbox",
                &json!({}),
                &[]
            )
            .is_err());
        assert!(f.store.lock().unwrap().query_row("SELECT NOT EXISTS(SELECT 1 FROM commands WHERE command_id IN ('new-source-command','tampered-outbox'))", [], |r| r.get::<_, bool>(0)).unwrap());
    }
}
#[test]
fn concurrent_freeze_and_source_write_have_one_serial_order_without_post_freeze_advance() {
    let f = Fixture::new();
    f.seed(SourceNamespace::Journal);
    let writer = Store::open(f.dir.path().join("freeze.db"), &APP_KEY).unwrap();
    let freezer = Store::open(f.dir.path().join("freeze.db"), &APP_KEY).unwrap();
    let barrier = Arc::new(Barrier::new(2));
    let (written, frozen) = std::thread::scope(|scope| {
        let writer_barrier = Arc::clone(&barrier);
        let write = scope.spawn(move || {
            writer_barrier.wait();
            writer.commit(
                SourceNamespace::Journal.key(),
                1,
                "racing-source",
                &json!({"conversations":[]}),
                &[],
            )
        });
        let freeze = scope.spawn(move || {
            barrier.wait();
            let gate = freezer.dispatch_guard().unwrap();
            freezer
                .begin_archive_migration(&gate, &"a".repeat(64), 0)
                .unwrap()
        });
        (write.join().unwrap(), freeze.join().unwrap())
    });
    match written {
        Ok(receipt) => {
            assert_eq!(receipt.revision, 2);
            assert_eq!(frozen.manifest.journal.through_revision, 2);
        }
        Err(Error::LegacyArchiveSourceFrozen) => {
            assert_eq!(frozen.manifest.journal.through_revision, 1)
        }
        Err(error) => panic!("unexpected racing write error: {error}"),
    }
    assert_eq!(
        f.store
            .load_projection(SourceNamespace::Journal.key())
            .unwrap()
            .unwrap()
            .revision,
        frozen.manifest.journal.through_revision
    );
    assert!(matches!(
        f.store.commit(
            SourceNamespace::Journal.key(),
            frozen.manifest.journal.through_revision,
            "post-race-write",
            &json!({}),
            &[]
        ),
        Err(Error::LegacyArchiveSourceFrozen)
    ));
}
