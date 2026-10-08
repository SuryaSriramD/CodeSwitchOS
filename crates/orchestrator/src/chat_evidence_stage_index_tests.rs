use super::super::tests::Fixture;
use super::*;

// These fixtures qualify ordering/exact reads only. The private constructed
// index cannot activate a store or stand in for StageIndex::read's proof.
fn original(f: &Fixture, key: &str, revision: u64) -> Uuid {
    let request = f.request();
    let stage = Stage {
        format: 1,
        command_id: request.command_id,
        input_digest: digest(&request).unwrap(),
        descriptor_digest: digest(&sanitize(&request).unwrap()).unwrap(),
        identity: request.identity,
        event_ids: request
            .observations
            .iter()
            .map(|item| item.event_id)
            .collect(),
    };
    f.service
        .store
        .commit_with_inventory(
            key,
            revision,
            &stage_key(stage.command_id),
            &json!(stage),
            &[],
            &[],
            &[],
            &application_inventory(),
        )
        .unwrap();
    stage.command_id
}
fn tamper(f: &Fixture, sql: &str, command: Uuid) {
    let c = rusqlite::Connection::open(f.dir.path().join("store.db")).unwrap();
    c.pragma_update(
        None,
        "key",
        "x'4343434343434343434343434343434343434343434343434343434343434343'",
    )
    .unwrap();
    c.pragma_update(None, "foreign_keys", "OFF").unwrap();
    c.execute(sql, [stage_key(command)]).unwrap();
}
#[test]
fn global_order_pages_cross_the_original_prefix_without_relabeling_receipts() {
    let f = Fixture::new();
    let ids = [
        original(&f, INDEX, 0),
        original(&f, INDEX, 1),
        original(&f, LIVE, 0),
        original(&f, LIVE, 1),
        original(&f, LIVE, 2),
    ];
    let head = StageIndex {
        legacy: 2,
        live: 3,
        activated: true,
    };
    assert_eq!(head.through().unwrap(), 5);
    assert_eq!(head.append_head(), (LIVE, 3));
    let page = head.page(&f.service, 1, 5, 3).unwrap();
    assert_eq!(
        page.iter()
            .map(|item| item.global_revision)
            .collect::<Vec<_>>(),
        [2, 3, 4]
    );
    assert_eq!(
        page.iter()
            .map(|item| item.stage.command_id)
            .collect::<Vec<_>>(),
        ids[1..4]
    );
    let rest = head.page(&f.service, 4, 5, 3).unwrap();
    assert_eq!(rest[0].stage.command_id, ids[4]);
    assert_eq!(
        f.service
            .store
            .authenticated_command_projection(LIVE, &stage_key(ids[2]))
            .unwrap()
            .unwrap()
            .result
            .revision,
        1
    );
}
#[test]
fn a_captured_prefix_excludes_new_arrivals_in_either_segment() {
    let f = Fixture::new();
    original(&f, INDEX, 0);
    let first = original(&f, LIVE, 0);
    let head = StageIndex {
        legacy: 1,
        live: 1,
        activated: true,
    };
    let later = original(&f, LIVE, 1);
    assert_eq!(
        head.page(&f.service, 1, 2, 16).unwrap()[0].stage.command_id,
        first
    );
    assert!(head.original(&f.service, later).is_err());
    assert!(head.page(&f.service, 1, 3, 16).is_err());
}
#[test]
fn missing_middle_receipt_cannot_be_skipped_at_the_segment_boundary() {
    let f = Fixture::new();
    original(&f, INDEX, 0);
    let missing = original(&f, INDEX, 1);
    original(&f, LIVE, 0);
    tamper(&f, "DELETE FROM commands WHERE command_id=?1", missing);
    let head = StageIndex {
        legacy: 2,
        live: 1,
        activated: true,
    };
    assert!(head.page(&f.service, 0, 3, 16).is_err());
    assert!(head.original(&f.service, missing).is_err());
}
#[test]
fn missing_live_original_is_recovery_required_and_never_an_unused_id() {
    let f = Fixture::new();
    let missing = original(&f, LIVE, 0);
    tamper(&f, "DELETE FROM commands WHERE command_id=?1", missing);
    let head = StageIndex {
        legacy: 0,
        live: 1,
        activated: true,
    };
    assert!(head.original(&f.service, missing).is_err());
    assert!(head.page(&f.service, 0, 1, 16).is_err());
}
#[test]
fn an_original_in_another_namespace_is_not_retried_as_fresh_staging() {
    let f = Fixture::new();
    let foreign = original(&f, "another-stage-owner", 0);
    let head = StageIndex {
        legacy: 0,
        live: 0,
        activated: true,
    };
    assert!(head.original(&f.service, foreign).is_err());
    assert!(head.original(&f.service, Uuid::new_v4()).unwrap().is_none());
}
#[test]
fn live_receipts_without_native_activation_do_not_enable_a_new_segment() {
    let f = Fixture::new();
    original(&f, LIVE, 0);
    let gate = f.service.store.dispatch_guard().unwrap();
    assert!(StageIndex::read(&f.service, &gate).is_err());
}
#[test]
fn missing_head_with_retained_original_is_not_an_empty_queue() {
    let f = Fixture::new();
    original(&f, INDEX, 0);
    let c = rusqlite::Connection::open(f.dir.path().join("store.db")).unwrap();
    c.pragma_update(
        None,
        "key",
        "x'4343434343434343434343434343434343434343434343434343434343434343'",
    )
    .unwrap();
    c.pragma_update(None, "foreign_keys", "OFF").unwrap();
    c.execute("DELETE FROM projections WHERE projection_key=?1", [INDEX])
        .unwrap();
    let gate = f.service.store.dispatch_guard().unwrap();
    assert!(StageIndex::read(&f.service, &gate).is_err());
}
#[test]
fn combined_revision_overflow_is_rejected_without_wrapping() {
    let head = StageIndex {
        legacy: i64::MAX as u64,
        live: 1,
        activated: true,
    };
    assert!(head.through().is_err());
}
