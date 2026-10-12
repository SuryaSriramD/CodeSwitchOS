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
    let bytes = vec![b'y'; 1024 * 1024];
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
    let started = std::time::Instant::now();
    for index in 0..4 {
        authenticated_body(&blobs, &reference).unwrap_or_else(|error| {
            panic!(
                "actual body read {} refused: {error}; elapsed_ms={}, cumulative_ciphertext_bytes={}",
                index + 1,
                started.elapsed().as_millis(),
                (index + 1) as u64 * (reference.size + 36),
            )
        });
    }
    for _ in 0..41 {
        store
            .load_projection("read-budget.fixture")
            .unwrap()
            .unwrap();
    }
    // Four actual 1 MiB body reads + 41 actual 700 KB SQL values fit; the
    // 42nd crosses the unchanged shared 32 MiB ceiling. Use SQL for most of
    // this counter fixture's bytes so debug AES work does not consume its
    // unchanged five-second deadline before exercising mixed accounting.
    // The separate large-body fixture retains its three real 8 MiB reads.
    assert!(store.load_projection("read-budget.fixture").is_err());
    assert!(budget.check().is_err());
}

#[test]
fn exact_lower_body_limit_refuses_before_opening_a_missing_larger_original() {
    let dir = tempfile::tempdir().unwrap();
    let key = [193; 32];
    let blobs = BlobStore::open(dir.path().join("blobs"), &key).unwrap();
    let original = blobs.put(b"exact bounded source").unwrap();
    assert_eq!(
        authenticated_body_bounded(&blobs, &original, original.size).unwrap(),
        b"exact bounded source"
    );
    std::fs::remove_file(
        dir.path()
            .join("blobs")
            .join(format!("{}.blob", original.hash)),
    )
    .unwrap();
    assert!(matches!(
        authenticated_body_bounded(&blobs, &original, original.size - 1),
        Err(Error::InvalidInput)
    ));
    assert!(
        matches!(authenticated_body_bounded(&blobs, &original, original.size), Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound)
    );
    assert!(matches!(
        authenticated_body_bounded(&blobs, &original, MAX_BODY_BYTES + 1),
        Err(Error::InvalidInput)
    ));
}
