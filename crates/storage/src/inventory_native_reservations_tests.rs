//! Genuine disposable encrypted Store/inventory facts around synthetic payloads.
//! These are storage-capture tests, not native owner/settlement qualification.
use super::*;
const DB_KEY: [u8; 32] = [91; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("state.db"), &DB_KEY).unwrap();
        Self { dir, store }
    }
    fn save(&self, kind: Kind, id: Uuid, revision: u64) -> String {
        let key = format!("{}{id}", kind.primary());
        let command = kind.command_id(id, revision);
        let events = match kind {
            Kind::Check => vec![
                NewEvent::new(
                    format!("integration-check:{id}"),
                    "integrationCheckProgress",
                    serde_json::json!({"request":{"commandId":id},"revision":revision}),
                ),
                NewEvent::new(
                    format!("integration-check:{id}"),
                    "integrationCheckReservation",
                    serde_json::json!({"id":id}),
                ),
                NewEvent::new(
                    "application:check-reservations",
                    "localCheckReserved",
                    serde_json::json!({"id":id}),
                ),
            ],
            Kind::Application => vec![
                NewEvent::new(
                    format!("application:application-run:{id}"),
                    "applicationWriterProgress",
                    serde_json::json!({"id":id}),
                ),
                NewEvent::new(
                    "application:execution",
                    "applicationExecutionAuthorityChanged",
                    serde_json::json!({"source":{"key":key,"commandId":command}}),
                ),
                NewEvent::new(
                    "application:execution",
                    "applicationWriterCompanionSealed",
                    serde_json::json!({"digest":"a".repeat(64)}),
                ),
            ],
        };
        self.store
            .commit_with_inventory(
                &key,
                revision - 1,
                &command,
                &serde_json::json!({"revision":revision}),
                &events,
                &[],
                &[],
                &CommitInventory::project(&id.to_string(), events.len()),
            )
            .unwrap();
        command
    }
    fn capture(&self, kind: Kind) -> NativeReservationKeyObservation {
        let gate = self.store.dispatch_guard().unwrap();
        self.store
            .observe_fixed_reservation_keys(&gate, kind)
            .unwrap()
    }
    fn corrupt(&self, sql: &str) {
        let c = self.store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        c.execute_batch(sql).unwrap();
    }
    fn reopen(self) -> Self {
        let Self { dir, store } = self;
        drop(store);
        let store = Store::open(dir.path().join("state.db"), &DB_KEY).unwrap();
        Self { dir, store }
    }
}

#[test]
fn fixed_domains_capture_three_events_and_numeric_canonical_families() {
    for kind in [Kind::Check, Kind::Application] {
        let f = Fixture::new();
        let id = Uuid::new_v4();
        for revision in 1..=12 {
            f.save(kind, id, revision);
        }
        let observed = f.capture(kind);
        assert!(observed.event_coverage_complete());
        assert_eq!(observed.entries().len(), 1);
        let family = &observed.entries()[0];
        assert!(family.retained_family_complete());
        assert_eq!(family.records().len(), 12);
        assert!(family
            .records()
            .iter()
            .enumerate()
            .all(|(n, r)| r.proof().result.revision == n as u64 + 1));
        assert_eq!(family.records()[0].events().len(), 3);
    }
}

#[test]
fn command_inventory_or_commit_only_original_survives_reopen_as_unproven() {
    for kind in [Kind::Check, Kind::Application] {
        for inventory in [false, true] {
            let f = Fixture::new();
            let id = Uuid::new_v4();
            let command = f.save(kind, id, 1);
            let key = format!("{}{id}", kind.primary());
            f.corrupt(&format!("DELETE FROM events;DELETE FROM commands WHERE command_id='{command}';DELETE FROM projections WHERE projection_key='{key}';DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id='{key}';"));
            if inventory {
                f.corrupt(&format!(
                    "DELETE FROM data_inventory_commits WHERE command_id='{command}'"
                ));
            } else {
                f.corrupt(&format!("DELETE FROM data_inventory_records WHERE record_kind='command' AND record_id='{command}'"));
            }
            let f = f.reopen();
            let capture = f.capture(kind);
            assert_eq!(capture.entries().len(), 1);
            assert_eq!(capture.entries()[0].key(), key);
            assert!(!capture.entries()[0].retained_family_complete());
            assert!(capture.entries()[0].latest().is_none());
        }
    }
}

#[test]
fn event_only_original_never_becomes_an_empty_domain() {
    for kind in [Kind::Check, Kind::Application] {
        let f = Fixture::new();
        let id = Uuid::new_v4();
        let command = f.save(kind, id, 1);
        let key = format!("{}{id}", kind.primary());
        f.corrupt(&format!("DELETE FROM commands WHERE command_id='{command}';DELETE FROM data_inventory_commits WHERE command_id='{command}';DELETE FROM data_inventory_records WHERE origin_command_id='{command}';DELETE FROM projections WHERE projection_key='{key}';"));
        let capture = f.capture(kind);
        assert!(!capture.entries().is_empty());
        assert!(capture
            .entries()
            .iter()
            .all(|entry| !entry.retained_family_complete()));
    }
}

#[test]
fn missing_intermediate_wrong_name_or_orphan_numeric_tail_blocks_complete_family() {
    for kind in [Kind::Check, Kind::Application] {
        for variant in 0..3 {
            let f = Fixture::new();
            let id = Uuid::new_v4();
            for revision in 1..=3 {
                f.save(kind, id, revision);
            }
            match variant {
                0 => f.corrupt(&format!(
                    "DELETE FROM commands WHERE command_id='{}'",
                    kind.command_id(id, 2)
                )),
                1 => {
                    let wrong = format!("{}-noncanonical", kind.command_id(id, 4));
                    let key = format!("{}{id}", kind.primary());
                    f.store
                        .commit_with_inventory(
                            &key,
                            3,
                            &wrong,
                            &serde_json::json!({"revision":4}),
                            &[],
                            &[],
                            &[],
                            &CommitInventory::project(&id.to_string(), 0),
                        )
                        .unwrap();
                }
                _ => {
                    let c = f.store.lock().unwrap();
                    c.pragma_update(None, "foreign_keys", "OFF").unwrap();
                    c.execute("INSERT INTO data_inventory_records(record_kind,record_id,content_hash,ownership_json,origin_command_id) VALUES('command',?1,?2,?3,?1)",params![kind.command_id(id,10),"a".repeat(64),serde_json::to_string(&InventoryOwnership::project(id.to_string())).unwrap()]).unwrap();
                }
            }
            let observed = f.capture(kind);
            assert!(observed
                .entries()
                .iter()
                .any(|entry| !entry.retained_family_complete()));
        }
    }
}

#[test]
fn stop_only_anchor_and_fence_event_discover_missing_application_owner() {
    let f = Fixture::new();
    let run = Uuid::new_v4();
    let command = format!("application-stop:{}", Uuid::new_v4());
    let event = NewEvent::new(
        "application:application-fences",
        "applicationWriterFenced",
        serde_json::json!({"runId":run,"source":{"key":STOP_KEY,"commandId":command}}),
    );
    f.store
        .commit_with_inventory(
            STOP_KEY,
            0,
            &command,
            &serde_json::json!({"stopped":true}),
            &[event],
            &[],
            &[],
            &CommitInventory::project(&run.to_string(), 1),
        )
        .unwrap();
    let observed = f.capture(Kind::Application);
    assert!(observed
        .entries()
        .iter()
        .any(|entry| entry.key() == STOP_KEY));
    assert!(observed.entries().iter().any(|entry| entry.key()
        == format!("{}{run}", Kind::Application.primary())
        && !entry.retained_family_complete()));
    f.corrupt(&format!("DELETE FROM events;DELETE FROM commands WHERE command_id='{command}';DELETE FROM projections WHERE projection_key='{STOP_KEY}';DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id='{STOP_KEY}';"));
    let observed = f.reopen().capture(Kind::Application);
    assert!(observed
        .entries()
        .iter()
        .any(|entry| entry.key() == STOP_KEY && !entry.retained_family_complete()));
}

#[test]
fn exact_store_snapshot_recheck_refuses_foreign_owner_and_retained_loss() {
    let f = Fixture::new();
    let other = Fixture::new();
    let id = Uuid::new_v4();
    let command = f.save(Kind::Check, id, 1);
    let gate = f.store.dispatch_guard().unwrap();
    let original = f.store.observe_check_reservation_keys(&gate).unwrap();
    f.store
        .validate_native_reservation_keys(&gate, &original)
        .unwrap();
    let foreign = other.store.dispatch_guard().unwrap();
    assert!(other
        .store
        .validate_native_reservation_keys(&foreign, &original)
        .is_err());
    f.corrupt(&format!(
        "DELETE FROM data_inventory_commits WHERE command_id='{command}'"
    ));
    assert!(f
        .store
        .validate_native_reservation_keys(&gate, &original)
        .is_err());
}

#[test]
fn changed_event_schema_requires_unproven_native_history() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    f.save(Kind::Check, id, 1);
    // Production NewEvent always emits1; tampering tests the retained-row refusal.
    f.corrupt("PRAGMA ignore_check_constraints=ON; UPDATE events SET schema_version=2 WHERE kind='integrationCheckReservation'; PRAGMA ignore_check_constraints=OFF;");
    assert!(!f.capture(Kind::Check).entries()[0].retained_family_complete());
}

#[test]
fn indexed_event_overflow_is_explicitly_incomplete_not_clipped_to_empty() {
    let f = Fixture::new();
    let run = Uuid::new_v4();
    {
        let mut c = f.store.lock().unwrap();
        let tx = c.transaction().unwrap();
        for n in 0..=MAX_WRITERS {
            tx.execute("INSERT INTO events(event_id,project_id,kind,payload_json,recorded_at,schema_version) VALUES(?1,'application:check-reservations','localCheckReserved',?2,'2026-10-08T00:00:00Z',1)",params![format!("overflow-{n}"),serde_json::json!({"id":run}).to_string()]).unwrap();
        }
        tx.commit().unwrap();
    }
    let gate = f.store.dispatch_guard().unwrap();
    match f.store.observe_check_reservation_keys(&gate) {
        Ok(value) => assert!(!value.event_coverage_complete()),
        Err(Error::InvalidInput) => {} // Aggregate byte/deadline bound also refuses.
        Err(other) => panic!("unexpected capture failure: {other}"),
    }
}
