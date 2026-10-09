use super::*;
use crate::commit_engine::legacy_fixture::LegacyFixture;
use std::{
    fs,
    sync::{Arc, Barrier},
};

const KEY: [u8; 32] = [203; 32];

#[test]
fn exclusive_creation_and_original_bootstrap_supply_one_current_open_witness() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fresh.db");
    let store = Store::open(&path, &KEY).unwrap();
    let dispatch = store.dispatch_guard().unwrap();
    let original = store.take_fresh_creation(&dispatch).unwrap();
    assert_eq!(original.original_anchor_digest().len(), 64);
    original
        .validate_for_store_with_dispatch(&store, &dispatch)
        .unwrap();
    assert!(store.take_fresh_creation(&dispatch).is_err());
    drop(original);
    assert!(store.take_fresh_creation(&dispatch).is_err());
    drop(dispatch);
    drop(store);
    let reopened = Store::open(&path, &KEY).unwrap();
    assert!(reopened
        .take_fresh_creation(&reopened.dispatch_guard().unwrap())
        .is_err());
}

#[test]
fn existing_empty_leaf_and_legacy_upgrade_never_supply_current_creation() {
    let dir = tempfile::tempdir().unwrap();
    let empty = dir.path().join("empty.db");
    fs::File::create(&empty).unwrap();
    let store = Store::open(&empty, &KEY).unwrap();
    // Schema-zero history alone still exists but cannot replace exclusive creation.
    assert!(execution_receipts::fresh_creation_anchor(&store.lock().unwrap(), &KEY).is_ok());
    assert!(store
        .take_fresh_creation(&store.dispatch_guard().unwrap())
        .is_err());
    let legacy = dir.path().join("legacy.db");
    drop(LegacyFixture::new(&legacy, &KEY, 8).finish());
    let migrated = Store::open(&legacy, &KEY).unwrap();
    assert!(migrated
        .take_fresh_creation(&migrated.dispatch_guard().unwrap())
        .is_err());
}

#[test]
fn copied_fresh_anchor_is_historical_and_cannot_recreate_creation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("original.db");
    let source = Store::open(&path, &KEY).unwrap();
    let expected =
        execution_receipts::fresh_creation_anchor(&source.lock().unwrap(), &KEY).unwrap();
    drop(source);
    let copied = dir.path().join("copied.db");
    fs::copy(&path, &copied).unwrap();
    let copy = Store::open(&copied, &KEY).unwrap();
    assert_eq!(
        execution_receipts::fresh_creation_anchor(&copy.lock().unwrap(), &KEY).unwrap(),
        expected
    );
    assert!(copy
        .take_fresh_creation(&copy.dispatch_guard().unwrap())
        .is_err());
}

#[test]
fn exact_store_and_current_dispatch_are_required_after_original_take() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("original.db");
    let store = Store::open(&path, &KEY).unwrap();
    let same_path = Store::open(&path, &KEY).unwrap();
    let foreign = Store::open(dir.path().join("foreign.db"), &KEY).unwrap();
    let dispatch = store.dispatch_guard().unwrap();
    let foreign_dispatch = foreign.dispatch_guard().unwrap();
    assert!(store.take_fresh_creation(&foreign_dispatch).is_err());
    let original = store.take_fresh_creation(&dispatch).unwrap();
    assert!(original
        .validate_for_store_with_dispatch(&foreign, &foreign_dispatch)
        .is_err());
    assert!(original
        .validate_for_store_with_dispatch(&store, &foreign_dispatch)
        .is_err());
    drop(dispatch);
    let second_dispatch = same_path.dispatch_guard().unwrap();
    assert!(original
        .validate_for_store_with_dispatch(&same_path, &second_dispatch)
        .is_err());
}

#[test]
fn changed_anchor_consumes_original_opportunity_and_cannot_remint_after_repair() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("original.db"), &KEY).unwrap();
    let dispatch = store.dispatch_guard().unwrap();
    let connection = store.lock().unwrap();
    let before: String = connection.query_row("SELECT value_json FROM projections WHERE projection_key='execution.continuity.anchor.v1'", [], |r| r.get(0)).unwrap();
    assert_eq!(connection.execute("UPDATE projections SET value_json='{}' WHERE projection_key='execution.continuity.anchor.v1'", []).unwrap(), 1);
    drop(connection);
    assert!(store.take_fresh_creation(&dispatch).is_err());
    store.lock().unwrap().execute("UPDATE projections SET value_json=?1 WHERE projection_key='execution.continuity.anchor.v1'", [&before]).unwrap();
    assert!(execution_receipts::fresh_creation_anchor(&store.lock().unwrap(), &KEY).is_ok());
    assert!(store.take_fresh_creation(&dispatch).is_err());
}

#[test]
fn physical_database_replacement_invalidates_original_creation_borrow() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("original.db");
    let store = Store::open(&path, &KEY).unwrap();
    let dispatch = store.dispatch_guard().unwrap();
    let original = store.take_fresh_creation(&dispatch).unwrap();
    fs::rename(&path, dir.path().join("retained-original.db")).unwrap();
    fs::File::create(&path).unwrap();
    assert!(original
        .validate_for_store_with_dispatch(&store, &dispatch)
        .is_err());
}

#[test]
fn competing_first_opens_cannot_both_receive_creation_provenance() {
    // Every child retains the actual directory owner, including on failure.
    // A panic in an earlier joined child must not delete paths beneath siblings.
    let dir = Arc::new(tempfile::tempdir().unwrap());
    let path = dir.path().join("raced.db");
    let start = Arc::new(Barrier::new(4));
    let threads = (0..4)
        .map(|attempt| {
            let path = path.clone();
            let start = Arc::clone(&start);
            let directory = Arc::clone(&dir);
            std::thread::spawn(move || {
                start.wait();
                let opened = Store::open(&path, &KEY).map_err(|error| {
                    format!(
                        "open {attempt}: {error:?}; stage={}; parent={:?}; database={:?}; dispatch={:?}",
                        crate::dispatch_gate::opening_stage(),
                        fs::symlink_metadata(directory.path()).map(|m| m.is_dir()),
                        fs::symlink_metadata(&path).map(|m| m.is_file()),
                        fs::read_dir(directory.path().join(".codeswitch-dispatch")).and_then(
                            |entries| entries
                                .take(16)
                                .map(|entry| entry.map(|e| e.file_name()))
                                .collect::<std::io::Result<Vec<_>>>()
                        )
                    )
                })?;
                let dispatch = opened
                    .dispatch_guard()
                    .map_err(|error| format!("guard {attempt}: {error:?}"))?;
                Ok::<_, String>(opened.take_fresh_creation(&dispatch).is_ok())
            })
        })
        .collect::<Vec<_>>();
    // If a non-creator wins bootstrap before the creator acquires the guard,
    // neither qualifies. A missed creation opportunity is never reconstructed.
    // Join every task before inspecting any failure. Otherwise the first panic
    // detaches the remaining threads and can turn one failure into path loss.
    let results = threads
        .into_iter()
        .map(|thread| thread.join())
        .collect::<Vec<_>>();
    let outcomes = results
        .into_iter()
        .map(|result| result.expect("first-open child panicked"))
        .collect::<Vec<_>>();
    assert!(outcomes.iter().all(|result| result.is_ok()), "{outcomes:?}");
    let count = outcomes
        .into_iter()
        .filter(|result| result.as_ref() == Ok(&true))
        .count();
    assert!(count <= 1);
    let reopened = Store::open(&path, &KEY).unwrap();
    assert!(reopened
        .take_fresh_creation(&reopened.dispatch_guard().unwrap())
        .is_err());
}
