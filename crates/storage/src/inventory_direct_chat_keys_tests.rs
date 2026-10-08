use super::*;
use serde_json::json;
const APP_KEY: [u8; 32] = [211; 32];
pub(super) const PROJECT: &str = "00000000-0000-4000-8000-000000000017";
pub(super) fn fixture() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("keys.db"), &APP_KEY).unwrap();
    (dir, store)
}
pub(super) fn name(n: u128) -> String {
    format!("{PREFIX}{}", Uuid::from_u128(n))
}
fn save(store: &Store, key: &str, previous: u64, inventoried: bool) {
    let command = format!("{key}:{}", previous + 1);
    let value = json!({"sequence":previous+1});
    if inventoried {
        store
            .commit_with_inventory(
                key,
                previous,
                &command,
                &value,
                &[],
                &[],
                &[],
                &CommitInventory::project(PROJECT, 0),
            )
            .unwrap();
    } else {
        store.commit(key, previous, &command, &value, &[]).unwrap();
    }
}
#[test]
fn union_retains_command_only_projection_only_inventory_only_and_uninventoried_candidates() {
    let (_dir, store) = fixture();
    let wanted = [name(1), name(2), name(3), name(4)];
    for (n, key) in wanted.iter().enumerate() {
        save(&store, key, 0, n == 2);
    }
    store
        .commit("other-domain", 0, "irrelevant", &json!({}), &[])
        .unwrap();
    {
        let c = store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        c.execute(
            "DELETE FROM projections WHERE projection_key=?1",
            [&wanted[0]],
        )
        .unwrap();
        c.execute("DELETE FROM commands WHERE projection_key=?1", [&wanted[1]])
            .unwrap();
        c.execute("DELETE FROM commands WHERE projection_key=?1", [&wanted[2]])
            .unwrap();
        c.execute(
            "DELETE FROM projections WHERE projection_key=?1",
            [&wanted[2]],
        )
        .unwrap();
    }
    let gate = store.dispatch_guard().unwrap();
    let observation = store.observe_direct_chat_writer_keys(&gate).unwrap();
    assert_eq!(observation.keys(), wanted);
    store
        .validate_direct_chat_writer_keys(&gate, &observation)
        .unwrap();
    assert!(store.authenticated_latest_projection(&wanted[3]).is_err()); // Observed is not authenticated ownership.
}
#[test]
fn full_recheck_detects_new_key_same_revision_tamper_and_lost_original_receipt() {
    for mode in 0..4 {
        let (_dir, store) = fixture();
        let key = name(1);
        save(&store, &key, 0, true);
        save(&store, &key, 1, true);
        let gate = store.dispatch_guard().unwrap();
        let observation = store.observe_direct_chat_writer_keys(&gate).unwrap();
        drop(gate);
        if mode == 0 {
            save(&store, &name(2), 0, false);
        } else {
            let c = store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            match mode {
                1 => {
                    c.execute(
                        "UPDATE projections SET value_json='{}' WHERE projection_key=?1",
                        [&key],
                    )
                    .unwrap();
                }
                2 => {
                    c.execute(
                        "DELETE FROM commands WHERE command_id=?1",
                        [format!("{key}:1")],
                    )
                    .unwrap();
                }
                _ => {
                    c.execute("UPDATE data_inventory_commits SET projection_bindings_json='{}' WHERE command_id=?1",[format!("{key}:2")]).unwrap();
                }
            }
        }
        let gate = store.dispatch_guard().unwrap();
        assert!(store
            .validate_direct_chat_writer_keys(&gate, &observation)
            .is_err());
    }
}
#[test]
fn keyed_observation_rejects_omitted_candidate_and_wrong_key_store() {
    let (_dir, store) = fixture();
    save(&store, &name(1), 0, false);
    let gate = store.dispatch_guard().unwrap();
    let mut observation = store.observe_direct_chat_writer_keys(&gate).unwrap();
    observation.keys.clear();
    assert!(store
        .validate_direct_chat_writer_keys(&gate, &observation)
        .is_err());
    drop(gate);
    let gate = store.dispatch_guard().unwrap();
    let observation = store.observe_direct_chat_writer_keys(&gate).unwrap();
    drop(gate);
    let dir = tempfile::tempdir().unwrap();
    let other = Store::open(dir.path().join("other.db"), &[212; 32]).unwrap();
    let gate = other.dispatch_guard().unwrap();
    assert!(other
        .validate_direct_chat_writer_keys(&gate, &observation)
        .is_err());
}
#[test]
fn fixed_writer_bound_refuses_the_extra_key_without_truncation() {
    let (_dir, store) = fixture();
    {
        let mut c = store.lock().unwrap();
        let tx = c.transaction().unwrap();
        for n in 1..=MAX_WRITERS + 1 {
            tx.execute(
                "INSERT INTO projections(projection_key,revision,value_json) VALUES(?1,1,'{}')",
                [name(n as u128)],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    let gate = store.dispatch_guard().unwrap();
    assert!(matches!(
        store.observe_direct_chat_writer_keys(&gate),
        Err(Error::InvalidInput)
    ));
}
#[test]
fn every_union_source_uses_bounded_index_seek_without_distinct_or_sort_scan() {
    let (_dir, store) = fixture();
    let c = store.lock().unwrap();
    for sql in KEY_QUERIES {
        let plan = c
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap()
            .query_map(params![PREFIX, END, ""], |r| r.get::<_, String>(3))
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
fn empty_observation_is_exact_candidate_absence_and_read_only() {
    let (_dir, store) = fixture();
    let before = store
        .lock()
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM commands WHERE command_id='execution-continuity:anchor:v1'",
            [],
            |r| r.get::<_, u64>(0),
        )
        .unwrap();
    assert_eq!(before, 1);
    let gate = store.dispatch_guard().unwrap();
    let observation = store.observe_direct_chat_writer_keys(&gate).unwrap();
    assert!(observation.keys().is_empty());
    store
        .validate_direct_chat_writer_keys(&gate, &observation)
        .unwrap();
    assert_eq!(
        store
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM commands", [], |r| r.get::<_, u64>(0))
            .unwrap(),
        before
    );
}
