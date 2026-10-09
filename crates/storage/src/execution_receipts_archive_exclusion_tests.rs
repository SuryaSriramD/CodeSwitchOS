use super::*;
use serde_json::json;
const KEY: [u8; 32] = [212; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("exclusion.db"), &KEY).unwrap();
        Self { dir, store }
    }
    fn original(&self, changed: bool) {
        self.store
            .commit(
                if changed {
                    EXECUTION
                } else {
                    "unrelated.original.v1"
                },
                0,
                "original",
                &json!({"generation":1}),
                &[NewEvent::new(
                    "application",
                    "originalEvent",
                    json!({"exact":"retained"}),
                )],
            )
            .unwrap();
    }
    fn read(&self) -> Result<Option<String>> {
        let connection = self.store.lock()?;
        authenticated_archive_exclusion(&connection, &KEY, "original", &mut |_| Ok(()))
    }
    fn corrupt(&self, sql: &str, id: &str) {
        let c = rusqlite::Connection::open(self.dir.path().join("exclusion.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
            .unwrap();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        assert_eq!(c.execute(sql, [id]).unwrap(), 1);
    }
    fn count(&self) -> u64 {
        self.store
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM commands", [], |r| r.get(0))
            .unwrap()
    }
}
#[test]
fn exact_uninventoried_changed_and_unchanged_originals_have_read_only_exclusion() {
    for changed in [false, true] {
        let f = Fixture::new();
        f.original(changed);
        assert!(f
            .store
            .authenticated_command_projection(
                if changed {
                    EXECUTION
                } else {
                    "unrelated.original.v1"
                },
                "original"
            )
            .is_err());
        let before = f.count();
        let commitment = f.read().unwrap().unwrap();
        assert!(hash(&commitment));
        assert_eq!(f.read().unwrap(), Some(commitment));
        assert_eq!(f.count(), before);
    }
}
#[test]
fn missing_or_changed_protected_q_cannot_exclude_original() {
    for sql in [
        "DELETE FROM commands WHERE command_id=?1",
        "UPDATE commands SET projection_json='{}' WHERE command_id=?1",
    ] {
        let f = Fixture::new();
        f.original(false);
        f.corrupt(sql, &receipt_command("original"));
        assert!(f.read().is_err());
    }
}
#[test]
fn missing_private_footprint_or_changed_execution_source_remains_unproven() {
    for changed in [false, true] {
        for sql in [
            "DELETE FROM projections WHERE projection_key=?1",
            "UPDATE projections SET value_json='{}' WHERE projection_key=?1",
        ] {
            let f = Fixture::new();
            f.original(changed);
            let name = if changed {
                content_key("original")
            } else {
                footprint::key("original")
            };
            f.corrupt(sql, &name);
            assert!(f.read().is_err());
        }
    }
}
#[test]
fn changed_original_key_body_or_event_never_uses_retained_old_q() {
    for sql in [
        "UPDATE commands SET projection_key='another-primary' WHERE command_id=?1",
        "UPDATE commands SET projection_json='{}' WHERE command_id=?1",
    ] {
        let f = Fixture::new();
        f.original(false);
        f.corrupt(sql, "original");
        assert!(f.read().is_err());
    }
    let f = Fixture::new();
    f.original(false);
    let event: String = f
        .store
        .lock()
        .unwrap()
        .query_row(
            "SELECT event_id FROM events WHERE kind='originalEvent'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    f.corrupt(
        "UPDATE events SET payload_json='{}' WHERE event_id=?1",
        &event,
    );
    assert!(f.read().is_err());
}
#[test]
fn archive_primary_and_source_families_never_receive_exclusion() {
    for name in [
        "ordinary.archive.v1.request.original",
        "ordinary.archive.future.record",
        "desktop.direct-chat-journal.v1",
        "ordinary-chat.outbox-stage.v2",
    ] {
        let f = Fixture::new();
        f.store
            .commit(name, 0, "original", &json!({}), &[])
            .unwrap();
        assert!(f.read().unwrap().is_none());
    }
}
#[test]
fn foreign_primary_archive_companion_survives_lost_mutable_head() {
    let f = Fixture::new();
    let companion = "ordinary.archive.v1.metadata.unknown";
    f.store
        .commit_with_updates(
            "unrelated.original.v1",
            0,
            "original",
            &json!({}),
            &[],
            &[ProjectionUpdate {
                key: companion.into(),
                expected_revision: 0,
                value: json!({"original":true}),
            }],
            &[],
        )
        .unwrap();
    assert!(f.read().unwrap().is_none());
    f.corrupt("DELETE FROM projections WHERE projection_key=?1", companion);
    assert!(f.read().unwrap().is_none());
}
#[test]
fn archive_publication_event_cannot_hide_behind_unrelated_primary() {
    let f = Fixture::new();
    f.store
        .commit(
            "unrelated.original.v1",
            0,
            "original",
            &json!({}),
            &[NewEvent::new(
                "application",
                "ordinary.archive.publication.v1",
                json!({}),
            )],
        )
        .unwrap();
    assert!(f.read().unwrap().is_none());
}
#[test]
fn failed_inventory_proof_is_not_masked_by_continuity() {
    let f = Fixture::new();
    f.store
        .commit_with_inventory(
            "unrelated.original.v1",
            0,
            "original",
            &json!({}),
            &[],
            &[],
            &[],
            &inventory(),
        )
        .unwrap();
    f.corrupt("UPDATE data_inventory_records SET content_hash='0000000000000000000000000000000000000000000000000000000000000000' WHERE record_kind='command' AND record_id=?1","original");
    assert!(f.read().unwrap().is_none());
}
#[test]
fn independent_raw_original_without_q_cannot_gain_exclusion_from_current_name() {
    let f = Fixture::new();
    let mut c = f.store.lock().unwrap();
    let tx = c.transaction().unwrap();
    let value = json!({});
    let p = PreparedCommit::new_internal(
        "unrelated.original.v1",
        0,
        "original",
        &value,
        &[],
        &[],
        &[],
        None,
        0,
        false,
    )
    .unwrap();
    p.apply(&tx, &KEY, &mut |_| Ok(())).unwrap();
    tx.commit().unwrap();
    drop(c);
    assert!(f.read().is_err());
}
#[test]
fn global_budget_refusal_precedes_large_source_interpretation() {
    let f = Fixture::new();
    f.original(true);
    let mut bytes = 0usize;
    let result =
        authenticated_archive_exclusion(&f.store.lock().unwrap(), &KEY, "original", &mut |n| {
            bytes = bytes.checked_add(n).ok_or(Error::InvalidInput)?;
            if bytes > 64 {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        });
    assert!(matches!(result, Err(Error::InvalidInput)));
}

#[test]
fn genuine_pre_schema_nine_membership_does_not_attest_unrecorded_write_set() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.db");
    let legacy = crate::commit_engine::legacy_fixture::LegacyFixture::new(&path, &KEY, 8);
    legacy.commit("unrelated.original.v1", 0, "original", &json!({}), &[]);
    drop(legacy.finish());
    let store = Store::open(&path, &KEY).unwrap();
    assert!(authenticated_archive_exclusion(
        &store.lock().unwrap(),
        &KEY,
        "original",
        &mut |_| Ok(())
    )
    .is_err());
}
