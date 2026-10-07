use super::super::tests::{fixture, name, PROJECT};
use super::*;
use serde_json::json;
fn original(store: &Store, run: Uuid) {
    let id = format!("direct-chat-writer:{run}:1");
    store
        .commit_with_inventory(
            &name(run.as_u128()),
            0,
            &id,
            &json!({"run":run}),
            &[],
            &[],
            &[],
            &CommitInventory::project(PROJECT, 0),
        )
        .unwrap();
}
#[test]
fn retained_command_proof_alone_cannot_become_complete_native_absence() {
    for keep_commit in [false, true] {
        let (_dir, store) = fixture();
        let run = Uuid::from_u128(1);
        original(&store, run);
        {
            let c = store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            c.execute("DELETE FROM projections", []).unwrap();
            c.execute("DELETE FROM events", []).unwrap();
            c.execute("DELETE FROM commands", []).unwrap();
            c.execute(
                "DELETE FROM data_inventory_records WHERE record_kind!='command'",
                [],
            )
            .unwrap();
            if keep_commit {
                c.execute("DELETE FROM data_inventory_records", []).unwrap();
            } else {
                c.execute("DELETE FROM data_inventory_commits", []).unwrap();
            }
        }
        let gate = store.dispatch_guard().unwrap();
        let observation = store.observe_direct_chat_writer_keys(&gate).unwrap();
        assert_eq!(observation.keys(), [name(1)]);
        assert_eq!(observation.entries().len(), 1);
        assert!(matches!(
            observation.entries()[0].original(),
            NativeCommandEvidence::Unproven
        ));
        assert!(matches!(
            observation.entries()[0].latest(),
            NativeLatestEvidence::Unproven
        ));
        assert!(observation.reservation_events().is_empty());
        assert!(observation.execution_projection().is_none());
        store
            .validate_direct_chat_writer_keys(&gate, &observation)
            .unwrap();
    }
}
#[test]
fn retained_range_jumps_do_not_skip_adjacent_uuid_or_malformed_original() {
    let (_dir, store) = fixture();
    {
        let c = store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        for id in [
            format!("direct-chat-writer:{}:1", Uuid::from_u128(1)),
            format!("direct-chat-writer:{}:999999", Uuid::from_u128(1)),
            format!("direct-chat-writer:{};", Uuid::from_u128(1)),
            format!("direct-chat-writer:{}:1", Uuid::from_u128(2)),
            "direct-chat-writer:malformed".into(),
        ] {
            c.execute("INSERT INTO data_inventory_records(record_kind,record_id,content_hash,ownership_json,origin_command_id) VALUES('command',?1,?2,?3,?1)",params![id,"a".repeat(64),serde_json::to_string(&InventoryOwnership::project(PROJECT)).unwrap()]).unwrap();
        }
    }
    let gate = store.dispatch_guard().unwrap();
    let observation = store.observe_direct_chat_writer_keys(&gate).unwrap();
    assert!(observation.keys().contains(&name(1)));
    assert!(observation.keys().contains(&name(2)));
    assert_eq!(observation.keys().len(), 4);
    assert!(observation
        .entries()
        .iter()
        .all(|entry| matches!(entry.original(), NativeCommandEvidence::Unproven)));
}
#[test]
fn retained_anchor_mutation_and_last_anchor_loss_invalidate_snapshot() {
    for mutation in [false, true] {
        let (_dir, store) = fixture();
        let run = Uuid::from_u128(1);
        original(&store, run);
        let gate = store.dispatch_guard().unwrap();
        let observation = store.observe_direct_chat_writer_keys(&gate).unwrap();
        drop(gate);
        {
            let c = store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            if mutation {
                c.execute(
                    "UPDATE data_inventory_records SET content_hash=?1 WHERE record_kind='command'",
                    ["b".repeat(64)],
                )
                .unwrap();
            } else {
                c.execute("DELETE FROM data_inventory_commits", []).unwrap();
            }
        }
        let gate = store.dispatch_guard().unwrap();
        assert!(store
            .validate_direct_chat_writer_keys(&gate, &observation)
            .is_err());
    }
}
#[test]
fn retained_family_queries_use_bounded_primary_index_seeks() {
    let (_dir, store) = fixture();
    let c = store.lock().unwrap();
    for sql in SOURCES {
        let plan = c
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap()
            .query_map(params![COMMAND_PREFIX, COMMAND_END, COMMAND_PREFIX], |r| {
                r.get::<_, String>(3)
            })
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        assert!(plan.iter().any(|line| line.contains("SEARCH")), "{plan:?}");
        assert!(
            !plan
                .iter()
                .any(|line| line.contains("SCAN") || line.contains("TEMP B-TREE")),
            "{plan:?}"
        );
    }
}

#[test]
fn original_registration_only_and_orphan_association_events_discover_unknown_runs() {
    for keep in 0..4 {
        let (_dir, store) = fixture();
        let run = Uuid::from_u128(9);
        let command = format!("project-run-registration:v1:{run}");
        store
            .commit_with_inventory(
                "project.activity.commit-head.v1",
                0,
                &command,
                &json!({}),
                &[NewEvent::new(
                    format!("project.run.association.v1.{run}"),
                    "projectRunRegistered",
                    json!({"runId":run}),
                )],
                &[],
                &[],
                &CommitInventory::project(PROJECT, 1),
            )
            .unwrap();
        {
            let c = store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            c.execute("DELETE FROM projections", []).unwrap();
            if keep != 0 {
                c.execute("DELETE FROM commands", []).unwrap();
            }
            if keep != 1 {
                c.execute("DELETE FROM data_inventory_records", []).unwrap();
            } else {
                c.execute(
                    "DELETE FROM data_inventory_records WHERE record_kind!='command'",
                    [],
                )
                .unwrap();
            }
            if keep != 2 {
                c.execute("DELETE FROM data_inventory_commits", []).unwrap();
            }
            if keep != 3 {
                c.execute("DELETE FROM events", []).unwrap();
            }
        }
        let gate = store.dispatch_guard().unwrap();
        let observation = store.observe_direct_chat_writer_keys(&gate).unwrap();
        assert_eq!(observation.keys(), [name(9)], "surface{keep}");
        assert!(matches!(
            observation.entries()[0].original(),
            NativeCommandEvidence::Unproven
        ));
        assert!(matches!(
            observation.entries()[0].latest(),
            NativeLatestEvidence::Unproven
        ));
        assert_eq!(
            observation.association_events().len(),
            usize::from(keep == 3)
        );
        if keep == 3 {
            assert!(observation.association_events()[0].ownership().is_none());
        }
    }
}

#[test]
fn numeric_orphan_tail_and_missing_or_malformed_intermediate_prevent_settlement() {
    for mode in 0..3 {
        let (_dir, store) = fixture();
        let run = Uuid::from_u128(1);
        let key = name(1);
        for revision in 1..=10 {
            store
                .commit_with_inventory(
                    &key,
                    revision - 1,
                    &format!("direct-chat-writer:{run}:{revision}"),
                    &json!({"revision":revision}),
                    &[],
                    &[],
                    &[],
                    &CommitInventory::project(PROJECT, 0),
                )
                .unwrap();
        }
        {
            let c = store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            if mode == 0 {
                // Preserve revision10 command inventory while restoring every
                // mutable/current projection locator to authenticated revision9.
                c.execute("UPDATE projections SET revision=9,value_json=(SELECT projection_json FROM commands WHERE command_id=?1) WHERE projection_key=?2",params![format!("direct-chat-writer:{run}:9"),&key]).unwrap();
                let raw: String = c
                    .query_row(
                        "SELECT value_json FROM projections WHERE projection_key=?1",
                        [&key],
                        |r| r.get(0),
                    )
                    .unwrap();
                let hash = projection_hash(&key, 9, &raw);
                c.execute("UPDATE data_inventory_records SET content_hash=?1,origin_command_id=?2 WHERE record_kind='projection' AND record_id=?3",params![hash,format!("direct-chat-writer:{run}:9"),&key]).unwrap();
                c.execute(
                    "DELETE FROM commands WHERE command_id=?1",
                    [format!("direct-chat-writer:{run}:10")],
                )
                .unwrap();
            } else if mode == 1 {
                let id = format!("direct-chat-writer:{run}:5");
                c.execute("DELETE FROM commands WHERE command_id=?1", [&id])
                    .unwrap();
                c.execute("DELETE FROM data_inventory_records WHERE record_kind='command' AND record_id=?1",[&id]).unwrap();
                c.execute(
                    "DELETE FROM data_inventory_commits WHERE command_id=?1",
                    [&id],
                )
                .unwrap();
            } else {
                let id = format!("direct-chat-writer:{run}:5malformed");
                c.execute("INSERT INTO data_inventory_records(record_kind,record_id,content_hash,ownership_json,origin_command_id) VALUES('command',?1,?2,?3,?1)",params![id,"a".repeat(64),serde_json::to_string(&InventoryOwnership::project(PROJECT)).unwrap()]).unwrap();
            }
        }
        assert_eq!(
            store
                .authenticated_latest_projection(&key)
                .unwrap()
                .unwrap()
                .result
                .revision,
            if mode == 0 { 9 } else { 10 }
        );
        let gate = store.dispatch_guard().unwrap();
        let observation = store.observe_direct_chat_writer_keys(&gate).unwrap();
        assert_eq!(observation.keys(), [key]);
        assert!(!observation.entries()[0].retained_family_complete());
        assert!(
            matches!(
                observation.entries()[0].latest(),
                NativeLatestEvidence::Unproven
            ),
            "mode{mode}"
        );
    }
}

#[test]
fn receipt_family_overflow_never_returns_authenticated_latest() {
    let (_dir, store) = fixture();
    let run = Uuid::from_u128(1);
    original(&store, run);
    {
        let mut c = store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        let tx = c.transaction().unwrap();
        for revision in 2..=MAX_WRITERS + 1 {
            let id = format!("direct-chat-writer:{run}:{revision}");
            tx.execute("INSERT INTO data_inventory_records(record_kind,record_id,content_hash,ownership_json,origin_command_id) VALUES('command',?1,?2,?3,?1)",params![id,"a".repeat(64),serde_json::to_string(&InventoryOwnership::project(PROJECT)).unwrap()]).unwrap();
        }
        tx.commit().unwrap();
    }
    let gate = store.dispatch_guard().unwrap();
    match store.observe_direct_chat_writer_keys(&gate) {
        Ok(observation) => {
            assert!(!observation.entries()[0].retained_family_complete());
            assert!(matches!(
                observation.entries()[0].latest(),
                NativeLatestEvidence::Unproven
            ));
        }
        Err(Error::InvalidInput) => {} // Existing shared resource deadline/byte gate also refuses authority.
        Err(error) => panic!("unexpected overflow failure: {error}"),
    }
}
