use super::*;

fn append(store: &Store, start: usize, count: usize) {
    for (batch, offset) in (start..start + count).step_by(512).enumerate() {
        let end = (offset + 512).min(start + count);
        let events = (offset..end)
            .map(|index| {
                NewEvent::new(
                    RESERVATIONS,
                    "pagingFixture",
                    serde_json::json!({"index":index}),
                )
            })
            .collect::<Vec<_>>();
        let revision = store
            .load_projection("reservation-paging-fixture")
            .unwrap()
            .map_or(0, |head| head.revision);
        store
            .commit(
                "reservation-paging-fixture",
                revision,
                &format!("reservation-page:{start}:{batch}"),
                &serde_json::json!({"through":end}),
                &events,
            )
            .unwrap();
    }
}
#[test]
fn reservation_sequence_pages_preserve_all_1001_rows() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("store.db"), &[87; 32]).unwrap();
    append(&store, 0, 1001);
    assert_eq!(
        store.replay(RESERVATIONS, 0, MAX_RUNS + 1).unwrap().len(),
        1000
    );
    let events = reservation_events(&store).unwrap();
    assert_eq!(events.len(), 1001);
    for (index, event) in events.iter().enumerate() {
        assert_eq!(event.payload["index"], serde_json::json!(index));
        assert_eq!(event.sequence, index as u64 + 1);
    }
}
#[test]
fn reservation_limit_accepts_4096_and_refuses_4097_without_clipping() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("store.db"), &[88; 32]).unwrap();
    append(&store, 0, 4096);
    assert_eq!(reservation_events(&store).unwrap().len(), MAX_RUNS);
    append(&store, 4096, 1);
    let before = store.load_projection("reservation-paging-fixture").unwrap();
    assert!(reservation_events(&store).is_err());
    assert_eq!(
        store.load_projection("reservation-paging-fixture").unwrap(),
        before
    );
    let tail = store.replay(RESERVATIONS, 4096, 2).unwrap();
    assert_eq!(tail.len(), 1);
    assert_eq!(tail[0].payload["index"], serde_json::json!(4096));
}
