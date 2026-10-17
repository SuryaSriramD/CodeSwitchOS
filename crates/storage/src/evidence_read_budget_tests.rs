use super::*;
use serde_json::json;
use std::panic::{catch_unwind, AssertUnwindSafe};

fn fixture() -> (tempfile::TempDir, Store) {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("evidence.db"), &[218; 32]).unwrap();
    (directory, store)
}
fn length(store: &Store) -> i32 {
    store
        .connection
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .limit(Limit::SQLITE_LIMIT_LENGTH)
        .unwrap()
}
fn busy_timeout(store: &Store) -> u64 {
    store
        .connection
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .pragma_query_value(None, "busy_timeout", |row| row.get(0))
        .unwrap()
}

#[test]
fn scope_is_exact_non_nested_and_restores_existing_limit() {
    let (_directory, store) = fixture();
    let (_foreign_directory, foreign) = fixture();
    store
        .commit("read", 0, "original", &json!({"value":1}), &[])
        .unwrap();
    let dispatch = store.dispatch_guard().unwrap();
    let foreign_dispatch = foreign.dispatch_guard().unwrap();
    assert!(store.evidence_read_budget(&foreign_dispatch).is_err());
    let before = length(&store);
    let prior_busy = busy_timeout(&store);
    {
        let budget = store.evidence_read_budget(&dispatch).unwrap();
        assert_eq!(length(&store), before.min(ROW_BYTES as i32));
        assert_eq!(busy_timeout(&store), 1);
        assert!(store.evidence_read_budget(&dispatch).is_err());
        assert!(foreign.evidence_read_budget(&foreign_dispatch).is_err());
        assert!(foreign.load_projection("read").is_err());
        assert_eq!(
            store.load_projection("read").unwrap().unwrap().value,
            json!({"value":1})
        );
        budget.check().unwrap();
    }
    assert_eq!(length(&store), before);
    assert_eq!(busy_timeout(&store), prior_busy);
    assert!(foreign.load_projection("read").unwrap().is_none());
    store
        .evidence_read_budget(&dispatch)
        .unwrap()
        .check()
        .unwrap();
}

#[test]
fn aggregate_text_is_charged_before_allocation_and_exhaustion_is_sticky() {
    let (_directory, store) = fixture();
    let dispatch = store.dispatch_guard().unwrap();
    let budget = store.evidence_read_budget(&dispatch).unwrap();
    let connection = store.lock().unwrap();
    let value = "a".repeat(ROW_BYTES / 2);
    for _ in 0..(READ_BYTES / value.len()) {
        let row = connection
            .query_row("SELECT ?1", [&value], |row| text(row, 0))
            .unwrap();
        assert_eq!(row.len(), value.len());
    }
    assert_eq!(budget.budget.bytes.load(Ordering::Relaxed), READ_BYTES);
    assert!(connection
        .query_row("SELECT 'x'", [], |row| text(row, 0))
        .is_err());
    assert_eq!(budget.budget.bytes.load(Ordering::Relaxed), READ_BYTES);
    assert!(budget.check().is_err());
    drop(connection);
    drop(budget);
    assert_eq!(
        store
            .lock()
            .unwrap()
            .query_row("SELECT 'x'", [], |row| text(row, 0))
            .unwrap(),
        "x"
    );
}

#[test]
fn progress_handler_interrupts_vm_work_and_is_removed_after_failure() {
    let (_directory, store) = fixture();
    let dispatch = store.dispatch_guard().unwrap();
    let budget = store.evidence_read_budget(&dispatch).unwrap();
    let connection = store.lock().unwrap();
    // Exhaust the real fixed reader budget deterministically while retaining
    // this connection; SQL must be interrupted inside its VM, not only by a
    // subsequent Store::lock or a post-query elapsed-time check.
    assert!(charge(READ_BYTES + 1).is_err());
    let error = connection.query_row(
        "WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x<100000) SELECT sum(x) FROM n",
        [], |row| row.get::<_,i64>(0),
    ).unwrap_err();
    assert_eq!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::OperationInterrupted)
    );
    drop(connection);
    drop(budget);
    assert_eq!(store.lock().unwrap().query_row(
        "WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x<10000) SELECT sum(x) FROM n",
        [], |row| row.get::<_,i64>(0),
    ).unwrap(), 50_005_000);
}

#[test]
fn deadline_and_oversized_single_text_are_sticky_without_time_sleep() {
    let budget = Budget {
        deadline: Instant::now(),
        bytes: AtomicUsize::new(0),
        interrupted: AtomicBool::new(false),
    };
    assert!(budget.expired());
    assert!(!budget.charge(0));
    let budget = Budget {
        deadline: Instant::now() + READ_TIME,
        bytes: AtomicUsize::new(0),
        interrupted: AtomicBool::new(false),
    };
    assert!(!budget.charge(ROW_BYTES + 1));
    assert!(!budget.charge(1));
    assert_eq!(budget.bytes.load(Ordering::Relaxed), 0);
}

#[test]
fn expired_connection_wait_refuses_without_waiting_for_a_held_mutex() {
    let (_directory, store) = fixture();
    let _connection = store.connection.lock().unwrap();
    let budget = Budget {
        deadline: Instant::now(),
        bytes: AtomicUsize::new(0),
        interrupted: AtomicBool::new(false),
    };
    assert!(matches!(
        lock_with_budget(&store, &budget),
        Err(Error::InvalidInput)
    ));
}

#[test]
fn corrupt_later_head_cannot_allocate_before_exact_observation_validation() {
    let (_directory, store) = fixture();
    let batch = Uuid::new_v4();
    let key = format!("integration.check.batch.v1.{batch}");
    store
        .commit(
            &key,
            0,
            &format!("integration-check:{batch}:003"),
            &json!({"phase":"observed"}),
            &[],
        )
        .unwrap();
    let oversized = json!({"phase":"finished","corrupt":"x".repeat(ROW_BYTES + 1)}).to_string();
    store
        .lock()
        .unwrap()
        .execute(
            "UPDATE projections SET value_json=?1 WHERE projection_key=?2",
            params![oversized, key],
        )
        .unwrap();
    // Demonstrate the underlying row exists and the ordinary read semantics
    // are unchanged. Only the exact bounded scope refuses its allocation.
    assert!(store.load_projection(&key).unwrap().is_some());
    let dispatch = store.dispatch_guard().unwrap();
    {
        let budget = store.evidence_read_budget(&dispatch).unwrap();
        assert!(store.load_projection(&key).is_err());
        assert_eq!(budget.budget.bytes.load(Ordering::Relaxed), 0);
    }
    assert!(store
        .load_command_projection(&key, &format!("integration-check:{batch}:003"))
        .unwrap()
        .is_some());
}

#[test]
fn corrupt_earlier_event_and_command_are_bounded_before_legacy_ledger_parse() {
    let (_directory, store) = fixture();
    let batch = Uuid::new_v4();
    let key = format!("integration.check.batch.v1.{batch}");
    let command = format!("integration-check:{batch}:001");
    let stream = format!("integration-check:{batch}");
    let result = store
        .commit(
            &key,
            0,
            &command,
            &json!({"phase":"reserved"}),
            &[NewEvent::new(
                &stream,
                "integrationCheckProgress",
                json!({"phase":"reserved"}),
            )],
        )
        .unwrap();
    let oversized = json!({"corrupt":"x".repeat(ROW_BYTES + 1)}).to_string();
    store
        .lock()
        .unwrap()
        .execute(
            "UPDATE events SET payload_json=?1 WHERE sequence=?2",
            params![oversized, result.first_sequence.unwrap()],
        )
        .unwrap();
    let dispatch = store.dispatch_guard().unwrap();
    {
        let _budget = store.evidence_read_budget(&dispatch).unwrap();
        assert!(store.replay(&stream, 0, 137).is_err());
        assert!(store.load_command_evidence(&key, &command).is_err());
    }
    store
        .lock()
        .unwrap()
        .execute(
            "UPDATE commands SET projection_json=?1 WHERE command_id=?2",
            params![oversized, command],
        )
        .unwrap();
    {
        let _budget = store.evidence_read_budget(&dispatch).unwrap();
        assert!(store.load_command_projection(&key, &command).is_err());
        assert!(store.load_command_evidence(&key, &command).is_err());
    }
}

#[test]
fn inventory_text_participates_in_same_aggregate_budget() {
    let (_directory, store) = fixture();
    store
        .commit_with_inventory(
            "inventory-read",
            0,
            "inventory-original",
            &json!({"a":1}),
            &[],
            &[],
            &[],
            &CommitInventory::project(&Uuid::new_v4().to_string(), 0),
        )
        .unwrap();
    let dispatch = store.dispatch_guard().unwrap();
    let budget = store.evidence_read_budget(&dispatch).unwrap();
    assert!(store
        .authenticated_command_projection("inventory-read", "inventory-original")
        .unwrap()
        .is_some());
    assert!(budget.budget.bytes.load(Ordering::Relaxed) > 0);
    let remaining = READ_BYTES - budget.budget.bytes.load(Ordering::Relaxed);
    for _ in 0..remaining / ROW_BYTES {
        charge(ROW_BYTES).unwrap();
    }
    charge(remaining % ROW_BYTES).unwrap();
    assert!(store
        .authenticated_command_projection("inventory-read", "inventory-original")
        .is_err());
    assert!(budget.check().is_err());
}

#[test]
fn panic_restores_settings_even_when_connection_mutex_is_poisoned() {
    let (_directory, store) = fixture();
    let dispatch = store.dispatch_guard().unwrap();
    let before = length(&store);
    let prior_busy = busy_timeout(&store);
    let panicked = catch_unwind(AssertUnwindSafe(|| {
        let _budget = store.evidence_read_budget(&dispatch).unwrap();
        let _connection = store.connection.lock().unwrap();
        panic!("fixture unwind while native evidence connection is held");
    }));
    assert!(panicked.is_err());
    assert_eq!(length(&store), before);
    assert_eq!(busy_timeout(&store), prior_busy);
    assert!(ACTIVE.with(|active| active.borrow().is_none()));
    assert!(matches!(
        store.load_projection("absent"),
        Err(Error::LockPoisoned)
    ));
    let connection = store.connection.lock().unwrap_err().into_inner();
    assert_eq!(
        connection
            .query_row(
                "SELECT length(zeroblob(?1))",
                [ROW_BYTES as i64 + 1],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        ROW_BYTES as i64 + 1
    );
}

#[test]
fn unchanged_read_scope_detects_same_connection_and_external_writes_stickily() {
    for external in [false, true] {
        let (directory, store) = fixture();
        store
            .commit("read", 0, "original", &json!({"value":1}), &[])
            .unwrap();
        let peer = Store::open(directory.path().join("evidence.db"), &[218; 32]).unwrap();
        let dispatch = store.dispatch_guard().unwrap();
        let budget = store.evidence_read_budget(&dispatch).unwrap();
        budget.check_unchanged().unwrap();
        let target = if external { &peer } else { &store };
        // A real write through the existing connection, bypassing only the
        // public dispatch gate so the unchanged-source check sees this race.
        // Updating the row preserves the original command foreign key.
        assert_eq!(
            target
                .connection
                .lock()
                .unwrap()
                .execute(
                    "UPDATE projections SET revision=revision+1 WHERE projection_key='read'",
                    [],
                )
                .unwrap(),
            1
        );
        assert!(budget.check_unchanged().is_err());
        assert!(budget.check().is_err());
        assert!(store.load_projection("read").is_err());
        drop(budget);
        assert_eq!(store.load_projection("read").unwrap().unwrap().revision, 2);
    }
}
