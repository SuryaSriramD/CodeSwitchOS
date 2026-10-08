//! Reuses the existing synthetic integration preparation fixture. These tests
//! reserve native check bookkeeping but never launch the approved check child.
use super::*;
use crate::execution::reservations::HeldReservationState;

fn with_reserved(check: impl FnOnce(&Fixture, Uuid)) {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    checks.advance().unwrap();
    assert!(!checks.progress().process_retained);
    check(&f, request.command_id);
    assert!(!checks.progress().process_retained);
}

#[test]
fn actual_reserved_check_census_refuses_empty_or_released_current_owner() {
    with_reserved(|f, id| {
        let store = &f.service.store;
        let gate = store.dispatch_guard().unwrap();
        let captured = store.observe_check_reservation_keys(&gate).unwrap();
        let mut state = ExecutionAuthority::new(store).snapshot().unwrap();
        let result =
            crate::integration_checks::census::authenticate(store, &captured, &state).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].run_id, id);
        assert_eq!(result[0].state, HeldReservationState::Held);
        state.check_runs.get_mut(&id).unwrap().lease.state = crate::execution::LeaseState::Released;
        assert!(crate::integration_checks::census::authenticate(store, &captured, &state).is_err());
        state.check_runs.clear();
        assert!(crate::integration_checks::census::authenticate(store, &captured, &state).is_err());
    });
}

#[test]
fn actual_original_check_remains_recovery_required_after_new_core() {
    with_reserved(|f, id| {
        let store = &f.service.store;
        let authority = ExecutionAuthority::new(store);
        let before = authority.snapshot().unwrap();
        authority
            .begin_core("census-check-restart", before.revision)
            .unwrap();
        let gate = store.dispatch_guard().unwrap();
        let captured = store.observe_check_reservation_keys(&gate).unwrap();
        let state = authority.snapshot().unwrap();
        let result =
            crate::integration_checks::census::authenticate(store, &captured, &state).unwrap();
        assert_eq!(result[0].run_id, id);
        assert_eq!(result[0].state, HeldReservationState::RecoveryRequired);
    });
}

#[test]
fn original_check_inventory_survives_missing_body_events_head_and_reopen() {
    with_reserved(|f, id| {
        let store = &f.service.store;
        let original = ExecutionAuthority::new(store).snapshot().unwrap();
        let db = rusqlite::Connection::open(&f.database).unwrap();
        db.pragma_update(
            None,
            "key",
            format!(
                "x'{}'",
                KEY.iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>()
            ),
        )
        .unwrap();
        db.pragma_update(None, "foreign_keys", "OFF").unwrap();
        db.execute_batch(&format!(
            "DELETE FROM events WHERE project_id='integration-check:{id}' OR kind='localCheckReserved';
             DELETE FROM commands WHERE command_id='integration-check:{id}:001';
             DELETE FROM projections WHERE projection_key='integration.check.batch.v1.{id}';
             DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id='integration.check.batch.v1.{id}';"
        )).unwrap();
        drop(db);
        let reopened = Store::open(&f.database, &KEY).unwrap();
        let gate = reopened.dispatch_guard().unwrap();
        let captured = reopened.observe_check_reservation_keys(&gate).unwrap();
        assert!(!captured.entries().is_empty());
        assert!(captured
            .entries()
            .iter()
            .all(|entry| !entry.retained_family_complete()));
        assert!(
            crate::integration_checks::census::authenticate(&reopened, &captured, &original)
                .is_err()
        );
    });
}
