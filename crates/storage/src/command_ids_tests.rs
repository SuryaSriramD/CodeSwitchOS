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
