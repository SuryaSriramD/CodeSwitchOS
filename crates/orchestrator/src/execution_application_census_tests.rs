//! Actual private application bookkeeping in disposable encrypted Stores.
//! No native Apply/copy/process/backup/installer or filesystem effects.
use super::*;
use codeswitch_storage::NativeReservationKeyObservation;

struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    session: CoreSession,
    id: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("state.db"), &[93; 32]).unwrap();
        let session = ExecutionAuthority::new(&store)
            .begin_core("application-census-native", 0)
            .unwrap()
            .session;
        let id = Uuid::new_v4();
        let reservation = Reservation {
            id,
            dispatch_id: Uuid::new_v4(),
            project_id: Uuid::new_v4(),
            candidate_id: Uuid::new_v4(),
            operation_id: Uuid::new_v4(),
            manifest_digest: "a".repeat(64),
            immutable_digest: "b".repeat(64),
            scope: PhysicalScope::observe(dir.path()).unwrap(),
        };
        let first = Self {
            dir,
            store,
            session,
            id,
        };
        let journal = first.journal(1, false);
        first.commit(
            reserve(&first.store, &first.session, reservation, &journal).unwrap(),
            &journal,
        );
        first
    }
    fn journal(&self, revision: u64, terminal_text: bool) -> Journal {
        Journal::step(self.id,revision,serde_json::json!({"runId":self.id,"revision":revision,"phase":if terminal_text {"finished"} else {"pending"}})).unwrap()
    }
    fn commit(&self, companion: Companion, journal: &Journal) {
        let inventory = companion.inventory_for_journal(None);
        let companion = companion.with_inventory(inventory).unwrap();
        let gate = self.store.dispatch_guard().unwrap();
        companion.commit(&self.store, &gate, journal).unwrap();
    }
    fn captured(&self) -> NativeReservationKeyObservation {
        let gate = self.store.dispatch_guard().unwrap();
        self.store
            .observe_application_reservation_keys(&gate)
            .unwrap()
    }
    fn observed(&self) -> Result<Vec<HeldReservationObservation>> {
        let gate = self.store.dispatch_guard().unwrap();
        let captured = self
            .store
            .observe_application_reservation_keys(&gate)
            .map_err(persistence)?;
        let snapshot = ExecutionAuthority::new(&self.store).snapshot()?;
        authenticate(&captured, &snapshot)
    }
    fn claim(&self) {
        let j = self.journal(2, false);
        self.commit(
            super::super::claim(&self.store, &self.session, self.id, 0, &"a".repeat(64), &j)
                .unwrap(),
            &j,
        );
    }
    fn result(&self, unknown: bool) {
        let j = self.journal(3, true);
        self.commit(
            super::super::observe(
                &self.store,
                &self.session,
                self.id,
                0,
                &"a".repeat(64),
                &"b".repeat(64),
                unknown,
                &j,
            )
            .unwrap(),
            &j,
        );
    }
    fn sql(&self, sql: &str) {
        let db = rusqlite::Connection::open(self.dir.path().join("state.db")).unwrap();
        db.pragma_update(None, "key", format!("x'{}'", "5d".repeat(32)))
            .unwrap();
        db.pragma_update(None, "foreign_keys", "OFF").unwrap();
        db.execute_batch(sql).unwrap();
    }
}

#[test]
fn terminal_application_journal_never_means_writer_release() {
    let f = Fixture::new();
    assert_eq!(f.observed().unwrap()[0].state, HeldReservationState::Held);
    f.claim();
    f.result(false);
    assert_eq!(f.observed().unwrap()[0].state, HeldReservationState::Held);
    assert_eq!(
        f.store
            .load_projection(&journal_key(f.id))
            .unwrap()
            .unwrap()
            .value["phase"],
        "finished"
    );
    assert_eq!(
        ExecutionAuthority::new(&f.store)
            .snapshot()
            .unwrap()
            .application_runs[&f.id]
            .lease
            .state,
        LeaseState::Held
    );
}

#[test]
fn uncertain_result_and_original_stop_stay_recovery_required() {
    let f = Fixture::new();
    f.claim();
    f.result(true);
    assert_eq!(
        f.observed().unwrap()[0].state,
        HeldReservationState::RecoveryRequired
    );
    let f = Fixture::new();
    f.claim();
    let stop = Journal::stop(Uuid::new_v4(), 1, serde_json::json!({"stop":"original"})).unwrap();
    f.commit(
        fence_one(&f.store, &f.session, &stop, f.id)
            .unwrap()
            .unwrap(),
        &stop,
    );
    // An original result may still be recorded after Stop; no negative control
    // or completed observation is converted into settlement.
    f.result(false);
    assert_eq!(
        f.observed().unwrap()[0].state,
        HeldReservationState::RecoveryRequired
    );
}

#[test]
fn orphan_original_family_and_missing_middle_cannot_match_empty_or_newer_state() {
    let f = Fixture::new();
    let mut empty = ExecutionAuthority::new(&f.store).snapshot().unwrap();
    empty.application_runs.clear();
    assert!(authenticate(&f.captured(), &empty).is_err());
    f.claim();
    f.result(false);
    f.sql(&format!(
        "DELETE FROM commands WHERE command_id='application-journal:{}:000000002'",
        f.id
    ));
    assert!(authenticate(&f.captured(), &empty).is_err());
    let Fixture {
        dir,
        store,
        session,
        id,
    } = f;
    drop(store);
    let f = Fixture {
        store: Store::open(dir.path().join("state.db"), &[93; 32]).unwrap(),
        dir,
        session,
        id,
    };
    assert!(!f.captured().entries()[0].retained_family_complete());
}

#[test]
fn forged_released_current_owner_and_future_event_schema_are_refused() {
    let f = Fixture::new();
    f.claim();
    f.result(false);
    let captured = f.captured();
    let mut state = ExecutionAuthority::new(&f.store).snapshot().unwrap();
    state.application_runs.get_mut(&f.id).unwrap().lease.state = LeaseState::Released;
    assert!(authenticate(&captured, &state).is_err());
    f.sql("PRAGMA ignore_check_constraints=ON; UPDATE events SET schema_version=2 WHERE kind='applicationWriterProgress'; PRAGMA ignore_check_constraints=OFF;");
    assert!(f.observed().is_err());
}
