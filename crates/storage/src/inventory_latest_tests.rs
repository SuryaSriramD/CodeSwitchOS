use super::*;
use serde_json::json;
const P: &str = "00000000-0000-4000-8000-000000000017";
const KEY: [u8; 32] = [117; 32];
const HEAD: &str = "project.lifecycle.v1.00000000-0000-4000-8000-000000000017";
fn save(store: &Store, previous: u64) {
    store
        .commit_with_inventory(
            HEAD,
            previous,
            &format!("lifecycle-{}", previous + 1),
            &json!({"sequence":previous + 1}),
            &[],
            &[],
            &[],
            &CommitInventory::project(P, 0),
        )
        .unwrap();
}
fn fixture() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("latest.db"), &KEY).unwrap();
    (dir, store)
}

#[test]
fn latest_primary_snapshot_distinguishes_legacy_absence_and_authenticated_head() {
    let (_dir, store) = fixture();
    assert!(store
        .authenticated_latest_projection(HEAD)
        .unwrap()
        .is_none());
    save(&store, 0);
    save(&store, 1);
    let proof = store
        .authenticated_latest_projection(HEAD)
        .unwrap()
        .unwrap();
    assert_eq!(proof.command_id, "lifecycle-2");
    assert_eq!(proof.result.revision, 2);
    assert_eq!(proof.projection, json!({"sequence":2}));
    assert_eq!(proof.ownership, InventoryOwnership::project(P));
    assert!(!proof.result.duplicate);
}

#[test]
fn latest_primary_snapshot_rejects_missing_or_rolled_back_mutable_head() {
    for missing in [false, true] {
        let (_dir, store) = fixture();
        save(&store, 0);
        let first = store.load_projection(HEAD).unwrap().unwrap();
        let first_inventory: (String, String, String) = store.lock().unwrap().query_row("SELECT content_hash,ownership_json,origin_command_id FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1", [HEAD], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        save(&store, 1);
        let c = store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        if missing {
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            c.execute("DELETE FROM projections WHERE projection_key=?1", [HEAD])
                .unwrap();
        } else {
            c.execute(
                "UPDATE projections SET revision=?2,value_json=?3 WHERE projection_key=?1",
                params![
                    HEAD,
                    first.revision,
                    serde_json::to_string(&first.value).unwrap()
                ],
            )
            .unwrap();
            // Even a self-consistent older head+inventory cannot hide the newer receipt.
            c.execute("UPDATE data_inventory_records SET content_hash=?2,ownership_json=?3,origin_command_id=?4 WHERE record_kind='projection' AND record_id=?1", params![HEAD,first_inventory.0,first_inventory.1,first_inventory.2]).unwrap();
        }
        drop(c);
        assert!(matches!(
            store.authenticated_latest_projection(HEAD),
            Err(Error::IntegrityFailed)
        ));
    }
}

#[test]
fn latest_primary_snapshot_rejects_removed_receipt_and_retained_or_damaged_inventory() {
    for corruption in 0..5 {
        let (_dir, store) = fixture();
        save(&store, 0);
        save(&store, 1);
        let c = store.lock().unwrap();
        // This deliberately models damaged durable authority, beyond normal FK-protected writes.
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        match corruption {
            0 => {
                c.execute("DELETE FROM commands WHERE command_id='lifecycle-2'", [])
                    .unwrap();
            }
            1 => {
                c.execute("DELETE FROM data_inventory_records WHERE record_kind='command' AND record_id='lifecycle-2'", []).unwrap();
            }
            2 => {
                c.execute("DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1", [HEAD]).unwrap();
            }
            3 => {
                c.execute("UPDATE data_inventory_records SET ownership_json='{}' WHERE record_kind='projection' AND record_id=?1", [HEAD]).unwrap();
            }
            _ => {
                c.execute("DELETE FROM projections WHERE projection_key=?1", [HEAD])
                    .unwrap();
                c.execute("DELETE FROM commands WHERE projection_key=?1", [HEAD])
                    .unwrap();
            }
        }
        drop(c);
        assert!(
            store.authenticated_latest_projection(HEAD).is_err(),
            "corruption {corruption}"
        );
    }
}

#[test]
fn unowned_and_companion_only_heads_never_become_authenticated_primary_state() {
    let (_dir, store) = fixture();
    store
        .commit(
            HEAD,
            0,
            "legacy-explicit-state",
            &json!({"state":"active"}),
            &[],
        )
        .unwrap();
    assert!(store.authenticated_latest_projection(HEAD).is_err());
    let (_dir, store) = fixture();
    let mut inventory = CommitInventory::project(P, 0);
    inventory
        .companions
        .insert(HEAD.into(), InventoryAttribution::project(P));
    store
        .commit_with_inventory(
            "primary",
            0,
            "companion-only",
            &json!({}),
            &[],
            &[ProjectionUpdate {
                key: HEAD.into(),
                expected_revision: 0,
                value: json!({"state":"active"}),
            }],
            &[],
            &inventory,
        )
        .unwrap();
    assert!(matches!(
        store.authenticated_latest_projection(HEAD),
        Err(Error::IntegrityFailed)
    ));
}

#[test]
fn concurrent_primary_commits_cannot_mix_receipt_and_head_snapshots() {
    let (dir, store) = fixture();
    save(&store, 0);
    let path = dir.path().join("latest.db");
    let writer = std::thread::spawn(move || {
        let store = Store::open(path, &KEY).unwrap();
        for previous in 1..25 {
            save(&store, previous);
        }
    });
    for _ in 0..75 {
        let proof = store
            .authenticated_latest_projection(HEAD)
            .unwrap()
            .unwrap();
        assert_eq!(
            proof.projection["sequence"].as_u64(),
            Some(proof.result.revision)
        );
        assert_eq!(
            proof.command_id,
            format!("lifecycle-{}", proof.result.revision)
        );
    }
    writer.join().unwrap();
    assert_eq!(
        store
            .authenticated_latest_projection(HEAD)
            .unwrap()
            .unwrap()
            .result
            .revision,
        25
    );
}

#[test]
fn authenticated_companion_overwrite_does_not_impersonate_latest_primary() {
    let (_dir, store) = fixture();
    save(&store, 0);
    let mut inventory = CommitInventory::project(P, 0);
    inventory
        .companions
        .insert(HEAD.into(), InventoryAttribution::project(P));
    store
        .commit_with_inventory(
            "other-primary",
            0,
            "companion-overwrite",
            &json!({}),
            &[],
            &[ProjectionUpdate {
                key: HEAD.into(),
                expected_revision: 1,
                value: json!({"sequence":2}),
            }],
            &[],
            &inventory,
        )
        .unwrap();
    assert!(store
        .projection_revision_with_ownership(HEAD)
        .unwrap()
        .is_some());
    assert!(matches!(
        store.authenticated_latest_projection(HEAD),
        Err(Error::IntegrityFailed)
    ));
}

#[test]
fn coherent_command_head_overwrite_and_oversized_metadata_fail_closed() {
    for oversized in [false, true] {
        let (_dir, store) = fixture();
        save(&store, 0);
        let value = if oversized {
            json!({"payload":"x".repeat(METADATA_BYTES + 1)})
        } else {
            json!({"sequence":999})
        };
        let json = serde_json::to_string(&value).unwrap();
        let c = store.lock().unwrap();
        c.execute(
            "UPDATE projections SET value_json=?2 WHERE projection_key=?1",
            params![HEAD, json],
        )
        .unwrap();
        c.execute(
            "UPDATE commands SET projection_json=?1 WHERE command_id='lifecycle-1'",
            [&json],
        )
        .unwrap();
        drop(c);
        assert!(store.authenticated_latest_projection(HEAD).is_err());
    }
}
