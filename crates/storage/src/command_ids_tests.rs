use super::*;

#[test]
fn prefix_is_literal_sorted_and_bounded_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ids.db");
    let store = Store::open(&path, &[63; 32]).unwrap();
    for command in ["prefix_%.c", "prefixXX.a", "prefix_%.a", "prefix_%.b"] {
        store
            .commit(command, 0, command, &serde_json::json!({}), &[])
            .unwrap();
    }
    assert_eq!(
        store.command_ids_with_prefix("prefix_%.", 2).unwrap(),
        ["prefix_%.a", "prefix_%.b"]
    );
    assert!(store
        .command_ids_with_prefix("absent:", 128)
        .unwrap()
        .is_empty());
    drop(store);
    let store = Store::open(path, &[63; 32]).unwrap();
    assert_eq!(
        store.command_ids_with_prefix("prefix_%.", 128).unwrap(),
        ["prefix_%.a", "prefix_%.b", "prefix_%.c"]
    );
}

#[test]
fn preserved_receipts_remain_visible_without_a_projection_and_reads_do_not_write() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("ids.db"), &[63; 32]).unwrap();
    store
        .commit(
            "state",
            0,
            "experiment-workspace:orphan:1",
            &serde_json::json!({}),
            &[],
        )
        .unwrap();
    {
        // Deliberately corrupt only this synthetic database. Normal Store
        // mutations cannot delete a projection referenced by an immutable receipt.
        let connection = store.lock().unwrap();
        connection
            .pragma_update(None, "foreign_keys", "OFF")
            .unwrap();
        connection
            .execute("DELETE FROM projections WHERE projection_key = 'state'", [])
            .unwrap();
        connection
            .pragma_update(None, "foreign_keys", "ON")
            .unwrap();
    }
    let before = store.lock().unwrap().total_changes();
    assert_eq!(
        store
            .command_ids_with_prefix("experiment-workspace:", 9)
            .unwrap(),
        ["experiment-workspace:orphan:1"]
    );
    assert_eq!(store.lock().unwrap().total_changes(), before);
    assert!(store
        .load_command_evidence("state", "experiment-workspace:orphan:1")
        .unwrap()
        .is_some());
}

#[test]
fn unsafe_prefixes_and_unbounded_limits_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("ids.db"), &[63; 32]).unwrap();
    for prefix in ["", "white space", "line\nbreak", "nonasciié", "\u{7f}"] {
        assert!(matches!(
            store.command_ids_with_prefix(prefix, 1),
            Err(Error::InvalidInput)
        ));
    }
    for limit in [0, 129, usize::MAX] {
        assert!(matches!(
            store.command_ids_with_prefix("valid:", limit),
            Err(Error::InvalidInput)
        ));
    }
}

#[test]
fn command_pages_cover_full_history_and_pin_the_original_upper_revision() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pages.db");
    let key = [64; 32];
    let store = Store::open(&path, &key).unwrap();
    for revision in 0..140 {
        // Lexical command order deliberately differs from committed revision.
        store
            .commit(
                "history_%",
                revision,
                &format!("command-{:03}", 140 - revision),
                &serde_json::json!({"revision": revision + 1}),
                &[],
            )
            .unwrap();
    }
    store
        .commit("other", 0, "other-command", &serde_json::json!({}), &[])
        .unwrap();
    let changes = store.lock().unwrap().total_changes();
    let first = store.command_ids_page("history_%", None, None, 31).unwrap();
    assert_eq!(first.through_revision, Some(140));
    assert!(first.has_more);
    assert_eq!(first.entries[0].command_id, "command-140");
    assert_eq!(store.lock().unwrap().total_changes(), changes);
    let other = Store::open(&path, &key).unwrap();
    other
        .commit(
            "history_%",
            140,
            "later-command",
            &serde_json::json!({"revision": 141}),
            &[],
        )
        .unwrap();
    drop(other);
    drop(store);
    let store = Store::open(&path, &key).unwrap();
    let changes = store.lock().unwrap().total_changes();
    let mut all = first.entries;
    loop {
        let page = store
            .command_ids_page(
                "history_%",
                Some(all.last().unwrap().revision),
                first.through_revision,
                31,
            )
            .unwrap();
        assert_eq!(page.through_revision, Some(140));
        assert!(page.entries.len() <= 31);
        all.extend(page.entries);
        if !page.has_more {
            break;
        }
    }
    assert_eq!(all.len(), 140);
    for (index, entry) in all.iter().enumerate() {
        assert_eq!(entry.revision, index as u64 + 1);
        let evidence = store
            .load_command_evidence("history_%", &entry.command_id)
            .unwrap()
            .unwrap();
        assert_eq!(evidence.result.revision, entry.revision);
        assert_eq!(evidence.projection["revision"], entry.revision);
    }
    let last = store
        .command_ids_page("history_%", Some(140), Some(140), 128)
        .unwrap();
    assert!(last.entries.is_empty());
    assert!(!last.has_more);
    assert_eq!(last.through_revision, Some(140));
    assert_eq!(
        store
            .command_ids_page("history_%", None, None, 1)
            .unwrap()
            .through_revision,
        Some(141)
    );
    assert_eq!(store.lock().unwrap().total_changes(), changes);
}

#[test]
fn command_pages_allow_companion_revision_gaps_and_absent_current_heads() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("pages.db"), &[65; 32]).unwrap();
    store
        .commit(
            "history",
            0,
            "first",
            &serde_json::json!({"first": true}),
            &[],
        )
        .unwrap();
    store
        .commit_with_updates(
            "companion",
            0,
            "companion-command",
            &serde_json::json!({}),
            &[],
            &[ProjectionUpdate {
                key: "history".into(),
                expected_revision: 1,
                value: serde_json::json!({"companion": true}),
            }],
            &[],
        )
        .unwrap();
    store
        .commit(
            "history",
            2,
            "third",
            &serde_json::json!({"third": true}),
            &[],
        )
        .unwrap();
    {
        let connection = store.lock().unwrap();
        connection
            .pragma_update(None, "foreign_keys", "OFF")
            .unwrap();
        connection
            .execute(
                "DELETE FROM projections WHERE projection_key = 'history'",
                [],
            )
            .unwrap();
        connection
            .pragma_update(None, "foreign_keys", "ON")
            .unwrap();
    }
    let page = store.command_ids_page("history", None, None, 128).unwrap();
    assert_eq!(
        page.entries
            .iter()
            .map(|entry| entry.revision)
            .collect::<Vec<_>>(),
        [1, 3]
    );
    assert_eq!(page.through_revision, Some(3));
    assert!(!page.has_more);
    assert!(store
        .load_command_evidence("history", &page.entries[1].command_id)
        .unwrap()
        .is_some());
    let empty = store.command_ids_page("missing", None, None, 128).unwrap();
    assert!(empty.entries.is_empty());
    assert_eq!(empty.through_revision, None);
    assert!(!empty.has_more);
}

#[test]
fn command_pages_reject_invalid_bounds_and_tied_or_malformed_revisions() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("pages.db"), &[66; 32]).unwrap();
    store
        .commit("history", 0, "first", &serde_json::json!({}), &[])
        .unwrap();
    store
        .commit("history", 1, "second", &serde_json::json!({}), &[])
        .unwrap();
    for (after, upper, limit) in [
        (None, None, 0),
        (None, None, 129),
        (Some(1), None, 1),
        (Some(0), Some(2), 1),
        (None, Some(0), 1),
        (Some(3), Some(2), 1),
        (None, Some(u64::MAX), 1),
    ] {
        assert!(matches!(
            store.command_ids_page("history", after, upper, limit),
            Err(Error::InvalidInput)
        ));
    }
    assert!(matches!(
        store.command_ids_page("", None, None, 1),
        Err(Error::InvalidInput)
    ));
    store.lock().unwrap().execute("INSERT INTO commands SELECT 'tied',projection_key,request_hash,result_json,projection_json,recorded_at FROM commands WHERE command_id='first'", []).unwrap();
    // The extra row proves a tie even when it straddles a one-item page boundary.
    assert!(matches!(
        store.command_ids_page("history", None, None, 1),
        Err(Error::IntegrityFailed)
    ));
    store
        .lock()
        .unwrap()
        .execute("DELETE FROM commands WHERE command_id='tied'", [])
        .unwrap();
    for revision in ["0", "-1", "null", "\"1\"", "1.5"] {
        store.lock().unwrap().execute("UPDATE commands SET result_json=json_set(result_json,'$.revision',json(?1)) WHERE command_id='first'", [revision]).unwrap();
        assert!(
            matches!(
                store.command_ids_page("history", None, None, 128),
                Err(Error::IntegrityFailed)
            ),
            "accepted revision {revision}"
        );
    }
}

#[test]
fn command_page_continuation_uses_existing_revision_index_without_payload_scan() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("pages.db"), &[67; 32]).unwrap();
    let connection = store.lock().unwrap();
    let plan = connection.prepare("EXPLAIN QUERY PLAN SELECT command_id, CAST(json_extract(result_json, '$.revision') AS INTEGER), json_type(result_json, '$.revision') FROM commands INDEXED BY commands_projection_revision WHERE projection_key = ?1 AND CAST(json_extract(result_json, '$.revision') AS INTEGER) > ?2 AND CAST(json_extract(result_json, '$.revision') AS INTEGER) <= ?3 ORDER BY CAST(json_extract(result_json, '$.revision') AS INTEGER) LIMIT ?4").unwrap().query_map(params!["history", 1, 1000, 129], |row| row.get::<_, String>(3)).unwrap().collect::<std::result::Result<Vec<_>, _>>().unwrap();
    assert!(plan
        .iter()
        .any(|line| line.contains("commands_projection_revision") && line.contains("SEARCH")));
    assert!(!plan.iter().any(|line| line.contains("TEMP B-TREE")));
}
