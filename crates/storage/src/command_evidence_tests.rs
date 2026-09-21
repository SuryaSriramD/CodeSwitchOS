//! Exact receipt/event association is historical evidence, not current authority.
use super::*;
use serde_json::json;

const KEY: [u8; 32] = [109; 32];

fn event(project: &str, ordinal: u64) -> NewEvent {
    NewEvent::new(project, "receiptEvidence", json!({"ordinal": ordinal}))
}

#[test]
fn original_receipt_keeps_exact_events_after_interleaved_commits_and_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("command-evidence.db");
    let store = Store::open(&path, &KEY).unwrap();
    let other = Store::open(&path, &KEY).unwrap();
    other
        .commit("other", 0, "before", &json!({}), &[event("other", 0)])
        .unwrap();
    let original = json!({"receipt": "original", "version": 1});
    let requested_events = [event("project-a", 1), event("project-b", 2)];
    let committed = store
        .commit("native", 0, "observed", &original, &requested_events)
        .unwrap();
    let evidence = store
        .load_command_evidence("native", "observed")
        .unwrap()
        .unwrap();
    assert_eq!(evidence.projection, original);
    assert_eq!(evidence.result, committed);
    assert_eq!(evidence.events.len(), 2);
    assert_eq!(
        evidence.events[0].sequence,
        committed.first_sequence.unwrap()
    );
    assert_eq!(
        evidence.events[1].sequence,
        committed.last_sequence.unwrap()
    );
    for (observed, requested) in evidence.events.iter().zip(&requested_events) {
        assert_eq!(observed.project_id, requested.project_id);
        assert_eq!(observed.kind, requested.kind);
        assert_eq!(observed.payload, requested.payload);
        assert!(!Uuid::parse_str(&observed.id).unwrap().is_nil());
    }
    assert_ne!(evidence.events[0].id, evidence.events[1].id);

    other
        .commit("other", 1, "between", &json!({}), &[event("project-a", 3)])
        .unwrap();
    other
        .commit(
            "native",
            1,
            "superseding",
            &json!({"version": 2}),
            &[event("project-b", 4)],
        )
        .unwrap();
    assert!(
        store
            .commit("native", 0, "observed", &original, &requested_events)
            .unwrap()
            .duplicate
    );
    // Outbox acknowledgment is independent of the original immutable events.
    assert!(store.acknowledge_outbox(&evidence.events[0].id).unwrap());
    drop(other);
    drop(store);

    let reopened = Store::open(&path, &KEY).unwrap();
    let recovered = reopened
        .load_command_evidence("native", "observed")
        .unwrap()
        .unwrap();
    assert_eq!(recovered.projection, evidence.projection);
    assert_eq!(recovered.result, committed);
    assert!(!recovered.result.duplicate);
    assert_eq!(recovered.events, evidence.events);
    assert_eq!(
        reopened
            .load_projection("native")
            .unwrap()
            .unwrap()
            .revision,
        2
    );
}

#[test]
fn command_evidence_accepts_zero_events_and_the_complete_maximum_event_batch() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("batches.db"), &KEY).unwrap();
    let empty = store.commit("state", 0, "empty", &json!({}), &[]).unwrap();
    let evidence = store
        .load_command_evidence("state", "empty")
        .unwrap()
        .unwrap();
    assert_eq!(evidence.result, empty);
    assert!(evidence.result.first_sequence.is_none());
    assert!(evidence.result.last_sequence.is_none());
    assert!(evidence.events.is_empty());

    let events: Vec<_> = (0..MAX_PAGE_SIZE)
        .map(|ordinal| event(if ordinal % 2 == 0 { "a" } else { "b" }, ordinal as u64))
        .collect();
    let full = store
        .commit("state", 1, "full", &json!({}), &events)
        .unwrap();
    let evidence = store
        .load_command_evidence("state", "full")
        .unwrap()
        .unwrap();
    assert_eq!(evidence.result, full);
    assert_eq!(evidence.events.len(), MAX_PAGE_SIZE);
    for (index, observed) in evidence.events.iter().enumerate() {
        assert_eq!(
            observed.sequence,
            full.first_sequence.unwrap() + index as u64
        );
        assert_eq!(observed.payload, events[index].payload);
        assert_eq!(observed.project_id, events[index].project_id);
    }
}

#[test]
fn missing_command_is_absent_but_wrong_projection_key_is_rejected() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("identities.db"), &KEY).unwrap();
    store
        .commit("state", 0, "known", &json!({}), &[event("a", 1)])
        .unwrap();
    assert!(store
        .load_command_evidence("state", "missing")
        .unwrap()
        .is_none());
    assert!(matches!(
        store.load_command_evidence("other", "known"),
        Err(Error::IdempotencyConflict)
    ));
    assert!(matches!(
        store.load_command_evidence("", "known"),
        Err(Error::InvalidInput)
    ));
    assert!(matches!(
        store.load_command_evidence("state", ""),
        Err(Error::InvalidInput)
    ));
}

#[test]
fn command_evidence_read_does_not_require_the_dispatch_gate() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("read-only.db");
    let store = Store::open(&path, &KEY).unwrap();
    let other = Store::open(&path, &KEY).unwrap();
    store
        .commit("state", 0, "known", &json!({}), &[event("a", 1)])
        .unwrap();
    let _gate = store.dispatch_guard().unwrap();
    for reader in [&store, &other] {
        let evidence = reader
            .load_command_evidence("state", "known")
            .unwrap()
            .unwrap();
        assert_eq!(evidence.events.len(), 1);
        assert!(reader.lock().unwrap().is_autocommit());
    }
}

#[test]
fn missing_event_inside_receipt_range_is_an_integrity_error_not_partial_evidence() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("missing-event.db"), &KEY).unwrap();
    let result = store
        .commit(
            "state",
            0,
            "known",
            &json!({}),
            &[event("a", 1), event("b", 2), event("a", 3)],
        )
        .unwrap();
    let missing = result.first_sequence.unwrap() + 1;
    // Deliberately corrupt an otherwise valid receipt through the private test connection.
    // Removing the outbox row first respects its FK; the history hole must still be rejected.
    {
        let connection = store.lock().unwrap();
        connection
            .execute("DELETE FROM outbox WHERE event_sequence = ?1", [missing])
            .unwrap();
        connection
            .execute("DELETE FROM events WHERE sequence = ?1", [missing])
            .unwrap();
    }
    assert!(matches!(
        store.load_command_evidence("state", "known"),
        Err(Error::IntegrityFailed)
    ));
}

#[test]
fn malformed_or_oversized_receipt_ranges_fail_closed() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("bad-range.db"), &KEY).unwrap();
    let original = store
        .commit("state", 0, "known", &json!({}), &[event("a", 1)])
        .unwrap();
    for (first, last) in [
        (None, Some(1)),
        (Some(1), None),
        (Some(0), Some(0)),
        (Some(2), Some(1)),
        (Some(1), Some(MAX_PAGE_SIZE as u64 + 1)),
        (Some(i64::MAX as u64 + 1), Some(i64::MAX as u64 + 1)),
        (Some(1), Some(u64::MAX)),
        (Some(u64::MAX), Some(u64::MAX)),
    ] {
        let result = CommitResult {
            first_sequence: first,
            last_sequence: last,
            ..original.clone()
        };
        store
            .lock()
            .unwrap()
            .execute(
                "UPDATE commands SET result_json = ?1 WHERE command_id = ?2",
                rusqlite::params![serde_json::to_string(&result).unwrap(), "known"],
            )
            .unwrap();
        assert!(
            matches!(
                store.load_command_evidence("state", "known"),
                Err(Error::IntegrityFailed)
            ),
            "invalid range {first:?}..{last:?} was not rejected as corrupt evidence"
        );
    }
}
