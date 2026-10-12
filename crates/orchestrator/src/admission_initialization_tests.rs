use super::*;
use crate::service::CoordinatorService;
fn fixture() -> (tempfile::TempDir, CoordinatorService, CoreSession) {
    let directory = tempfile::tempdir().unwrap();
    let service = CoordinatorService::new(
        Store::open(directory.path().join("admission.db"), &[227; 32]).unwrap(),
    );
    let session = service.begin_execution_lifecycle().unwrap();
    (directory, service, session)
}
#[test]
fn actual_complete_native_census_initializes_empty_once_without_permissions() {
    let (_directory, service, session) = fixture();
    assert!(AdmissionService::new(&service.store).snapshot().is_err());
    assert!(service
        .inspect_admission_initialization(&session)
        .unwrap()
        .is_none());
    let request = Uuid::new_v4();
    let mut original = service
        .prepare_admission_initialization(&session, request)
        .unwrap();
    assert!(service
        .finish_admission_initialization(&session, &mut original)
        .is_err());
    while !service
        .advance_admission_initialization(&session, &mut original)
        .unwrap()
        .complete
    {}
    let empty = service
        .finish_admission_initialization(&session, &mut original)
        .unwrap();
    assert_eq!(empty.revision, 1);
    assert!(
        empty.policies.is_empty()
            && empty.account_limits.is_empty()
            && empty.profiles.is_empty()
            && empty.acknowledgments.is_empty()
            && empty.attempts.is_empty()
            && empty.reviewer_capacity.is_empty()
    );
    assert!(hash_valid(&empty.last_command_digest));
    assert!(service
        .finish_admission_initialization(&session, &mut original)
        .is_err());
    assert!(service
        .prepare_admission_initialization(&session, Uuid::new_v4())
        .is_err());
    assert_eq!(
        serde_json::to_value(
            service
                .read_original_admission_initialization(&session, request)
                .unwrap()
                .unwrap()
        )
        .unwrap(),
        serde_json::to_value(empty).unwrap()
    );
}
#[test]
fn core_drift_and_any_intervening_writer_refuse_original_initialization() {
    for drift in [true, false] {
        let (_directory, service, session) = fixture();
        let mut original = service
            .prepare_admission_initialization(&session, Uuid::new_v4())
            .unwrap();
        if drift {
            service.begin_execution_lifecycle().unwrap();
        } else {
            service
                .store
                .commit(
                    "fixture.other.v1",
                    0,
                    "intervening",
                    &serde_json::json!({"revision":1}),
                    &[],
                )
                .unwrap();
        }
        assert!(service
            .advance_admission_initialization(&session, &mut original)
            .is_err());
        assert!(service
            .finish_admission_initialization(&session, &mut original)
            .is_err());
        assert!(service.store.read_admission_projection().unwrap().is_none());
    }
}
#[test]
fn missing_current_head_does_not_reconstruct_defaults_or_clobber_original() {
    let (directory, service, session) = fixture();
    initialize_fixture(&service, &session);
    let before = AdmissionService::new(&service.store).snapshot().unwrap();
    let connection = rusqlite::Connection::open(directory.path().join("admission.db")).unwrap();
    connection
        .pragma_update(None, "key", format!("x'{}'", "e3".repeat(32)))
        .unwrap();
    connection
        .pragma_update(None, "foreign_keys", "OFF")
        .unwrap();
    connection
        .execute(
            "DELETE FROM projections WHERE projection_key='execution.admission.v1'",
            [],
        )
        .unwrap();
    drop(connection);
    assert!(AdmissionService::new(&service.store).snapshot().is_err());
    assert!(service
        .prepare_admission_initialization(&session, Uuid::new_v4())
        .is_err());
    assert_eq!(before.revision, 1);
}

fn prove_current(service: &CoordinatorService, session: &CoreSession) {
    let mut original = service
        .prepare_admission_current_inspection(session)
        .unwrap()
        .unwrap();
    for _ in 0..4096 {
        if original.progress().complete {
            return;
        }
        service
            .advance_admission_current_inspection(session, &mut original)
            .unwrap();
    }
    panic!("small fixture failed bounded current admission inspection");
}
#[test]
fn cold_policy_read_requires_completed_native_proof_and_actual_updates_keep_it_current() {
    let (directory, service, session) = fixture();
    initialize_fixture(&service, &session);
    let connection = Uuid::new_v4();
    let command = Uuid::new_v4().to_string();
    let expected = AdmissionService::new(&service.store)
        .update_setting(
            &session,
            &command,
            1,
            &crate::Actor::User,
            AdmissionSetting::SetAccountLimit(AccountAttemptLimit {
                connection_id: connection,
                max_active_attempts: 1,
                max_total_attempts: 3,
            }),
        )
        .unwrap();
    assert_eq!(
        AdmissionService::new(&service.store)
            .snapshot()
            .unwrap()
            .revision,
        2
    );
    drop(service);
    let reopened = CoordinatorService::new(
        Store::open(directory.path().join("admission.db"), &[227; 32]).unwrap(),
    );
    let session = reopened.begin_execution_lifecycle().unwrap();
    // Historical positive authentication is not a substitute for newest state.
    assert_eq!(
        reopened
            .store
            .read_admission_projection()
            .unwrap()
            .unwrap()
            .revision,
        2
    );
    assert!(AdmissionService::new(&reopened.store).snapshot().is_err());
    assert!(reopened
        .prepare_admission_initialization(&session, Uuid::new_v4())
        .is_err());
    prove_current(&reopened, &session);
    let actual = AdmissionService::new(&reopened.store).snapshot().unwrap();
    assert_eq!(
        serde_json::to_value(actual).unwrap(),
        serde_json::to_value(expected).unwrap()
    );
    let next = AdmissionService::new(&reopened.store)
        .update_setting(
            &session,
            &Uuid::new_v4().to_string(),
            2,
            &crate::Actor::User,
            AdmissionSetting::SetAccountLimit(AccountAttemptLimit {
                connection_id: connection,
                max_active_attempts: 1,
                max_total_attempts: 2,
            }),
        )
        .unwrap();
    let current = AdmissionService::new(&reopened.store).snapshot().unwrap();
    assert_eq!(current.revision, next.revision);
    assert_eq!(current.account_limits[&connection].max_total_attempts, 2);
    assert!(current.profiles.is_empty() && current.attempts.is_empty());
}
#[test]
fn current_inspection_cannot_survive_core_or_external_source_drift() {
    for core_drift in [false, true] {
        let (directory, service, session) = fixture();
        initialize_fixture(&service, &session);
        drop(service);
        let reopened = CoordinatorService::new(
            Store::open(directory.path().join("admission.db"), &[227; 32]).unwrap(),
        );
        let session = reopened.begin_execution_lifecycle().unwrap();
        let mut original = reopened
            .prepare_admission_current_inspection(&session)
            .unwrap()
            .unwrap();
        assert!(!original.progress().complete);
        if core_drift {
            reopened.begin_execution_lifecycle().unwrap();
        } else {
            let external = Store::open(directory.path().join("admission.db"), &[227; 32]).unwrap();
            external
                .commit(
                    "unrelated.current.fixture",
                    0,
                    "outside-writer",
                    &serde_json::json!({"v":1}),
                    &[],
                )
                .unwrap();
        }
        assert!(reopened
            .advance_admission_current_inspection(&session, &mut original)
            .is_err());
        assert!(!original.progress().complete);
        assert!(AdmissionService::new(&reopened.store).snapshot().is_err());
    }
}
