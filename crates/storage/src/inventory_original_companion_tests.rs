use super::*;
use serde_json::json;
const KEY: [u8; 32] = [231; 32];
const PRIMARY: &str = "fixture.export-preview";
const ORIGINAL: &str = "fixture-export-create";
const PAGE: &str = "fixture.export-selection:0";
const PROJECT: &str = "00000000-0000-4000-8000-000000000017";
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("companion.db"), &KEY).unwrap();
        Self { dir, store }
    }
    fn create(&self, primary: &str, inventoried: bool) {
        let updates = [ProjectionUpdate {
            key: PAGE.into(),
            expected_revision: 0,
            value: json!({"original":"frozen checkpoint"}),
        }];
        if inventoried {
            let mut inventory = CommitInventory::project(PROJECT, 0);
            inventory
                .companions
                .insert(PAGE.into(), InventoryAttribution::project(PROJECT));
            self.store
                .commit_with_inventory(
                    primary,
                    0,
                    ORIGINAL,
                    &json!({"selection":PAGE}),
                    &[],
                    &updates,
                    &[],
                    &inventory,
                )
                .unwrap();
        } else {
            self.store
                .commit_with_updates(
                    primary,
                    0,
                    ORIGINAL,
                    &json!({"selection":PAGE}),
                    &[],
                    &updates,
                    &[],
                )
                .unwrap();
        }
    }
    fn read(&self, primary: &str) -> Result<AuthenticatedOriginalCompanion> {
        let gate = self.store.dispatch_guard()?;
        self.store
            .authenticated_projection_from_original_primary(&gate, primary, ORIGINAL, PAGE)
    }
    fn corrupt(&self, sql: &str, id: &str) {
        let c = rusqlite::Connection::open(self.dir.path().join("companion.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
            .unwrap();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        assert_eq!(c.execute(sql, [id]).unwrap(), 1);
    }
}
fn suffix() -> String {
    hex::encode(Sha256::digest(ORIGINAL.as_bytes()))
}
#[test]
fn exact_original_page_survives_later_parent_and_execution_without_latest_substitution() {
    let f = Fixture::new();
    f.create(PRIMARY, true);
    f.store
        .commit_with_inventory(
            PRIMARY,
            1,
            "later-parent",
            &json!({"state":"ready"}),
            &[],
            &[],
            &[],
            &CommitInventory::project(PROJECT, 0),
        )
        .unwrap();
    f.store
        .commit(
            "execution.authority.v1",
            0,
            "later-execution",
            &json!({"generation":7}),
            &[],
        )
        .unwrap();
    let proof = f.read(PRIMARY).unwrap();
    assert_eq!(proof.original().result.revision, 1);
    assert_eq!(proof.original().projection, json!({"selection":PAGE}));
    assert_eq!(
        proof.projection(),
        &Projection {
            revision: 1,
            value: json!({"original":"frozen checkpoint"})
        }
    );
    assert_eq!(proof.ownership(), &InventoryOwnership::project(PROJECT));
    assert!(f
        .store
        .authenticated_projection_from_latest_primary(PRIMARY, PAGE)
        .is_err());
}
#[test]
fn missing_or_uninventoried_parent_never_means_empty_page() {
    let f = Fixture::new();
    assert!(f.read(PRIMARY).is_err());
    f.create(PRIMARY, false);
    assert!(f.read(PRIMARY).is_err());
}
#[test]
fn exact_original_parent_q_and_full_private_footprint_are_mandatory() {
    for (sql, id) in [
        (
            "DELETE FROM commands WHERE command_id=?1",
            ORIGINAL.to_owned(),
        ),
        (
            "DELETE FROM commands WHERE command_id=?1",
            format!("execution-continuity:receipt:v1:{}", suffix()),
        ),
        (
            "DELETE FROM projections WHERE projection_key=?1",
            format!("execution.continuity.footprint.v1.{}", suffix()),
        ),
        (
            "UPDATE projections SET value_json='{}' WHERE projection_key=?1",
            format!("execution.continuity.footprint.v1.{}", suffix()),
        ),
        (
            "DELETE FROM data_inventory_commits WHERE command_id=?1",
            ORIGINAL.to_owned(),
        ),
    ] {
        let f = Fixture::new();
        f.create(PRIMARY, true);
        f.corrupt(sql, &id);
        assert!(f.read(PRIMARY).is_err(), "corrupt {id}");
    }
}
#[test]
fn missing_changed_or_uninventoried_page_refuses() {
    for sql in [
        "DELETE FROM projections WHERE projection_key=?1",
        "UPDATE projections SET value_json='{}' WHERE projection_key=?1",
        "UPDATE projections SET revision=2 WHERE projection_key=?1",
        "DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",
        "UPDATE data_inventory_records SET origin_command_id='another' WHERE record_kind='projection' AND record_id=?1",
    ] {
        let f=Fixture::new();f.create(PRIMARY,true);f.corrupt(sql,PAGE);assert!(f.read(PRIMARY).is_err());
    }
}
#[test]
fn legitimate_replacement_origin_cannot_be_read_as_the_old_page() {
    let f = Fixture::new();
    f.create(PRIMARY, true);
    let mut inventory = CommitInventory::project(PROJECT, 0);
    inventory
        .companions
        .insert(PAGE.into(), InventoryAttribution::project(PROJECT));
    f.store
        .commit_with_inventory(
            "another-parent",
            0,
            "replacement",
            &json!({}),
            &[],
            &[ProjectionUpdate {
                key: PAGE.into(),
                expected_revision: 1,
                value: json!({"original":"frozen checkpoint"}),
            }],
            &[],
            &inventory,
        )
        .unwrap();
    assert!(f.read(PRIMARY).is_err());
}
#[test]
fn original_changed_execution_snapshot_is_required_but_not_current_authority() {
    for damaged in [false, true] {
        let f = Fixture::new();
        f.create("execution.authority.v1", true);
        f.store
            .commit(
                "execution.authority.v1",
                1,
                "next-execution",
                &json!({"newCore":true}),
                &[],
            )
            .unwrap();
        if damaged {
            f.corrupt(
                "DELETE FROM projections WHERE projection_key=?1",
                &format!("execution.continuity.snapshot.v1.{}", suffix()),
            );
            assert!(f.read("execution.authority.v1").is_err());
        } else {
            assert!(f.read("execution.authority.v1").is_ok());
        }
    }
}
#[test]
fn foreign_primary_page_or_dispatch_cannot_substitute() {
    let f = Fixture::new();
    f.create(PRIMARY, true);
    assert!(f.read("foreign-primary").is_err());
    let other = Fixture::new();
    let gate = other.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .authenticated_projection_from_original_primary(&gate, PRIMARY, ORIGINAL, PAGE)
        .is_err());
    drop(gate);
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .authenticated_projection_from_original_primary(&gate, PRIMARY, ORIGINAL, "missing-page")
        .is_err());
}

#[test]
fn original_event_schema_tamper_cannot_hide_behind_unchanged_payload_and_inventory() {
    let f = Fixture::new();
    let mut inventory = CommitInventory::project(PROJECT, 1);
    inventory
        .companions
        .insert(PAGE.into(), InventoryAttribution::project(PROJECT));
    f.store
        .commit_with_inventory(
            PRIMARY,
            0,
            ORIGINAL,
            &json!({"selection":PAGE}),
            &[NewEvent::new(
                PRIMARY,
                "originalSelection",
                json!({"selected":true}),
            )],
            &[ProjectionUpdate {
                key: PAGE.into(),
                expected_revision: 0,
                value: json!({"original":"frozen checkpoint"}),
            }],
            &[],
            &inventory,
        )
        .unwrap();
    assert!(f.read(PRIMARY).is_ok());
    let id: String = f
        .store
        .lock()
        .unwrap()
        .query_row(
            "SELECT event_id FROM events WHERE kind='originalSelection'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    // Deliberate schema-only corruption on this disposable connection. The
    // production connection and all other fixture corruption keep CHECKs on.
    let c = rusqlite::Connection::open(f.dir.path().join("companion.db")).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
        .unwrap();
    c.pragma_update(None, "ignore_check_constraints", true)
        .unwrap();
    assert_eq!(
        c.execute(
            "UPDATE events SET schema_version=2 WHERE event_id=?1",
            [&id]
        )
        .unwrap(),
        1
    );
    drop(c);
    assert!(f.read(PRIMARY).is_err());
}
