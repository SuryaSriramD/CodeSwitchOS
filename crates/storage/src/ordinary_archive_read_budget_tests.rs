use super::*;

#[test]
fn repeated_actual_body_reads_charge_before_the_next_file_open() {
    let dir = tempfile::tempdir().unwrap();
    let key = [191; 32];
    let store = Store::open(dir.path().join("store.db"), &key).unwrap();
    let blobs = BlobStore::open(dir.path().join("blobs"), &key).unwrap();
    let bytes = vec![b'x'; MAX_BODY_BYTES as usize];
    let reference = blobs.put(&bytes).unwrap();
    drop(bytes);
    let gate = store.dispatch_guard().unwrap();
    let budget = store.evidence_read_budget(&gate).unwrap();
    for _ in 0..3 {
        assert_eq!(
            authenticated_body(&blobs, &reference).unwrap().len() as u64,
            reference.size
        );
    }
    // Three actual reads fit. The fourth ciphertext exceeds 32 MiB including
    // envelopes, so it must refuse before discovering the deleted fixture file.
    std::fs::remove_file(
        dir.path()
            .join("blobs")
            .join(format!("{}.blob", reference.hash)),
    )
    .unwrap();
    assert!(matches!(
        authenticated_body(&blobs, &reference),
        Err(Error::InvalidInput)
    ));
    assert!(budget.check().is_err());
    drop(budget);
    assert!(
        matches!(authenticated_body(&blobs, &reference), Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound)
    );
}

#[test]
fn actual_sql_text_and_body_reads_spend_one_shared_budget() {
    let dir = tempfile::tempdir().unwrap();
    let key = [192; 32];
    let store = Store::open(dir.path().join("store.db"), &key).unwrap();
    let blobs = BlobStore::open(dir.path().join("blobs"), &key).unwrap();
    let bytes = vec![b'y'; 7 * 1024 * 1024];
    let reference = blobs.put(&bytes).unwrap();
    drop(bytes);
    // Current SQL text is read through the same pre-copy scope, even without
    // metadata inventory. This fixture only exercises accounting, not authority.
    store
        .commit(
            "read-budget.fixture",
            0,
            "read-budget.fixture",
            &serde_json::json!({"value":"x".repeat(700_000)}),
            &[],
        )
        .unwrap();
    let gate = store.dispatch_guard().unwrap();
    let budget = store.evidence_read_budget(&gate).unwrap();
    for _ in 0..4 {
        authenticated_body(&blobs, &reference).unwrap();
    }
    for _ in 0..5 {
        store
            .load_projection("read-budget.fixture")
            .unwrap()
            .unwrap();
    }
    // 28 MiB body reads + 3.5 MB SQL text leave less than the sixth SQL value.
    assert!(store.load_projection("read-budget.fixture").is_err());
    assert!(budget.check().is_err());
}
