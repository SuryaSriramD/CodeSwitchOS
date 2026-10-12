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
