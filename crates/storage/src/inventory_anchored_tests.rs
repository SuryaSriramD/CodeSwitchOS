use super::*;
use serde_json::json;
const APP_KEY: [u8; 32] = [193; 32];
const PRIMARY: &str = "fixture.activity-head";
const COMPANION: &str = "fixture.registry";
const PROJECT: &str = "00000000-0000-4000-8000-000000000017";
fn fixture() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("anchor.db"), &APP_KEY).unwrap();
    (dir, store)
}
fn save(store: &Store, primary: &str, previous_primary: u64, previous_companion: u64) {
    let mut inventory = CommitInventory::project(PROJECT, 0);
    inventory.companions.insert(
        COMPANION.into(),
        InventoryAttribution {
            ownership: InventoryOwnership {
                application: true,
                projects: vec![],
            },
            resources: vec![],
        },
    );
    store
        .commit_with_inventory(
            primary,
            previous_primary,
            &format!("{primary}:{}", previous_primary + 1),
            &json!({"companionRevision":previous_companion+1}),
            &[],
            &[ProjectionUpdate {
                key: COMPANION.into(),
                expected_revision: previous_companion,
                value: json!({"completeRegistry":[previous_companion+1]}),
            }],
            &[],
            &inventory,
        )
        .unwrap();
}
#[test]
fn anchored_companion_returns_complete_original_current_values_and_distinct_ownership() {
    let (_dir, store) = fixture();
    save(&store, PRIMARY, 0, 0);
    save(&store, PRIMARY, 1, 1);
    let gate = store.dispatch_guard().unwrap();
    let proof = store
        .authenticated_projection_from_latest_primary_with_dispatch(&gate, PRIMARY, COMPANION)
        .unwrap();
    assert_eq!(proof.primary_key(), PRIMARY);
    assert_eq!(proof.companion_key(), COMPANION);
    assert_eq!(proof.anchor().command_id, format!("{PRIMARY}:2"));
    assert_eq!(proof.anchor().projection, json!({"companionRevision":2}));
    assert_eq!(
        proof.projection(),
        &Projection {
            revision: 2,
            value: json!({"completeRegistry":[2]})
        }
    );
    assert_eq!(
        proof.anchor().ownership,
        InventoryOwnership::project(PROJECT)
    );
    assert_eq!(
        proof.ownership(),
        &InventoryOwnership {
            application: true,
            projects: vec![]
        }
    );
    store
        .validate_authenticated_anchored_projection(&gate, &proof)
        .unwrap();
}
#[test]
fn missing_uninventoried_or_unrelated_proof_never_means_empty_companion() {
    let (_dir, store) = fixture();
    assert!(store
        .authenticated_projection_from_latest_primary(PRIMARY, COMPANION)
        .is_err());
    store
        .commit_with_updates(
            PRIMARY,
            0,
            "generic",
            &json!({}),
            &[],
            &[ProjectionUpdate {
                key: COMPANION.into(),
                expected_revision: 0,
                value: json!({}),
            }],
            &[],
        )
        .unwrap();
    assert!(store
        .authenticated_projection_from_latest_primary(PRIMARY, COMPANION)
        .is_err());
    let (_dir, store) = fixture();
    save(&store, PRIMARY, 0, 0);
    assert!(store
        .authenticated_projection_from_latest_primary(PRIMARY, "not-a-companion")
        .is_err());
    assert!(matches!(
        store.authenticated_projection_from_latest_primary(PRIMARY, PRIMARY),
        Err(Error::InvalidInput)
    ));
    save(&store, "another-primary", 0, 1);
    // An older primary is not the global latest authority for a shared companion.
    assert!(store
        .authenticated_projection_from_latest_primary(PRIMARY, COMPANION)
        .is_err());
    assert!(store
        .authenticated_projection_from_latest_primary("another-primary", COMPANION)
        .is_ok());
}
#[test]
fn latest_primary_detects_missing_changed_and_coherently_rolled_back_companion() {
    for mode in 0..5 {
        let (_dir, store) = fixture();
        save(&store, PRIMARY, 0, 0);
        let first = store.load_projection(COMPANION).unwrap().unwrap();
        let mapping: (String, String, String) = store.lock().unwrap().query_row("SELECT content_hash,ownership_json,origin_command_id FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1", [COMPANION], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        save(&store, PRIMARY, 1, 1);
        let c = store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        match mode {
            0 => {
                c.execute(
                    "DELETE FROM projections WHERE projection_key=?1",
                    [COMPANION],
                )
                .unwrap();
            }
            1 => {
                c.execute(
                    "UPDATE projections SET value_json='{}' WHERE projection_key=?1",
                    [COMPANION],
                )
                .unwrap();
            }
            2 => {
                c.execute("DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1", [COMPANION]).unwrap();
            }
            3 => {
                c.execute(
                    "UPDATE projections SET revision=?2,value_json=?3 WHERE projection_key=?1",
                    params![
                        COMPANION,
                        first.revision,
                        serde_json::to_string(&first.value).unwrap()
                    ],
                )
                .unwrap();
                c.execute("UPDATE data_inventory_records SET content_hash=?2,ownership_json=?3,origin_command_id=?4 WHERE record_kind='projection' AND record_id=?1", params![COMPANION,mapping.0,mapping.1,mapping.2]).unwrap();
            }
            _ => {
                c.execute("UPDATE data_inventory_commits SET projection_bindings_json='{}' WHERE command_id=?1", [format!("{PRIMARY}:2")]).unwrap();
            }
        }
        drop(c);
        assert!(
            store
                .authenticated_projection_from_latest_primary(PRIMARY, COMPANION)
                .is_err(),
            "mode {mode}"
        );
    }
}
#[test]
fn recheck_rejects_same_revision_content_tamper_and_normal_later_primary_commit() {
    for tamper in [false, true] {
        let (_dir, store) = fixture();
        save(&store, PRIMARY, 0, 0);
        let proof = store
            .authenticated_projection_from_latest_primary(PRIMARY, COMPANION)
            .unwrap();
        if tamper {
            store
                .lock()
                .unwrap()
                .execute(
                    "UPDATE projections SET value_json='{}' WHERE projection_key=?1",
                    [COMPANION],
                )
                .unwrap();
        } else {
            save(&store, PRIMARY, 1, 1);
        }
        let gate = store.dispatch_guard().unwrap();
        assert!(store
            .validate_authenticated_anchored_projection(&gate, &proof)
            .is_err());
    }
}
#[test]
fn observation_seal_rejects_wrong_store_key_and_forged_native_fields() {
    let (_dir, store) = fixture();
    save(&store, PRIMARY, 0, 0);
    let mut proof = store
        .authenticated_projection_from_latest_primary(PRIMARY, COMPANION)
        .unwrap();
    let other_dir = tempfile::tempdir().unwrap();
    let other = Store::open(other_dir.path().join("other.db"), &[194; 32]).unwrap();
    let gate = other.dispatch_guard().unwrap();
    assert!(other
        .validate_authenticated_anchored_projection(&gate, &proof)
        .is_err());
    drop(gate);
    proof.projection.value = json!({"completeRegistry":[]});
    let gate = store.dispatch_guard().unwrap();
    assert!(store
        .validate_authenticated_anchored_projection(&gate, &proof)
        .is_err());
}
#[test]
fn anchored_reads_remain_one_snapshot_during_concurrent_primary_commits() {
    let (dir, store) = fixture();
    save(&store, PRIMARY, 0, 0);
    let path = dir.path().join("anchor.db");
    let writer = std::thread::spawn(move || {
        let writer = Store::open(path, &APP_KEY).unwrap();
        for prior in 1..12 {
            save(&writer, PRIMARY, prior, prior);
        }
    });
    for _ in 0..30 {
        let proof = store
            .authenticated_projection_from_latest_primary(PRIMARY, COMPANION)
            .unwrap();
        assert_eq!(proof.anchor().result.revision, proof.projection().revision);
        assert_eq!(
            proof.anchor().projection["companionRevision"].as_u64(),
            Some(proof.projection().revision)
        );
        assert_eq!(
            proof.projection().value["completeRegistry"][0].as_u64(),
            Some(proof.projection().revision)
        );
    }
    writer.join().unwrap();
}
#[test]
fn oversized_companion_fails_bounded_read_without_truncating() {
    let (_dir, store) = fixture();
    let mut inventory = CommitInventory::project(PROJECT, 0);
    inventory
        .companions
        .insert(COMPANION.into(), InventoryAttribution::project(PROJECT));
    store
        .commit_with_inventory(
            PRIMARY,
            0,
            "oversized-companion",
            &json!({}),
            &[],
            &[ProjectionUpdate {
                key: COMPANION.into(),
                expected_revision: 0,
                value: json!({"body":"z".repeat(METADATA_BYTES+1)}),
            }],
            &[],
            &inventory,
        )
        .unwrap();
    assert!(store
        .authenticated_projection_from_latest_primary(PRIMARY, COMPANION)
        .is_err());
}

#[test]
fn exact_original_missing_body_with_retained_inventory_is_not_unused() {
    for remove_command_inventory in [false, true] {
        let (_dir, store) = fixture();
        assert!(store
            .authenticated_command_projection(PRIMARY, "never-used")
            .unwrap()
            .is_none());
        save(&store, PRIMARY, 0, 0);
        let command = format!("{PRIMARY}:1");
        {
            let c = store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            c.execute("DELETE FROM commands WHERE command_id=?1", [&command])
                .unwrap();
            if remove_command_inventory {
                c.execute("DELETE FROM data_inventory_records WHERE record_kind='command' AND record_id=?1", [&command]).unwrap();
            }
        }
        assert!(matches!(
            store.authenticated_command_projection(PRIMARY, &command),
            Err(Error::IntegrityFailed)
        ));
        assert!(store
            .authenticated_projection_from_latest_primary(PRIMARY, COMPANION)
            .is_err());
    }
}
