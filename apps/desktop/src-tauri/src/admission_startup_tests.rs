use super::*;
use codeswitch_storage::Store;
fn fixture() -> (tempfile::TempDir, CoordinatorService, CoreSession) {
    let directory = tempfile::tempdir().unwrap();
    let service = CoordinatorService::new(
        Store::open(directory.path().join("admission.db"), &[229; 32]).unwrap(),
    );
    let session = service.begin_execution_lifecycle().unwrap();
    (directory, service, session)
}
#[test]
fn actual_startup_initializes_once_and_lost_reply_reads_only_original() {
    for lost in [false, true] {
        let (_directory, service, session) = fixture();
        let startup = StartupControl::new();
        LOSE_REPLY.set(lost);
        startup.initialize_admission(&service, &session);
        let state = startup.admission.lock().unwrap().clone();
        assert_eq!(state.phase, Phase::Ready);
        let original = state.original.unwrap();
        let empty = service
            .inspect_admission_initialization(&session)
            .unwrap()
            .unwrap();
        assert_eq!(empty.revision, 1);
        assert!(
            empty.policies.is_empty() && empty.profiles.is_empty() && empty.attempts.is_empty()
        );
        startup.initialize_admission(&service, &session);
        assert_eq!(*startup.admission.lock().unwrap(), state);
        assert_eq!(
            service
                .read_original_admission_initialization(&session, original)
                .unwrap()
                .unwrap()
                .revision,
            1
        );
        let next = StartupControl::new();
        next.initialize_admission(&service, &session);
        assert_eq!(next.admission.lock().unwrap().phase, Phase::Ready);
        assert_eq!(next.admission.lock().unwrap().original, None);
    }
}
#[test]
fn stopped_startup_never_starts_census_or_reconstructs_empty_policy() {
    let (_directory, service, session) = fixture();
    let startup = StartupControl::new();
    startup.stop_token().cancel();
    startup.initialize_admission(&service, &session);
    assert_eq!(startup.admission.lock().unwrap().phase, Phase::Unavailable);
    assert_eq!(startup.admission.lock().unwrap().original, None);
    assert!(service
        .inspect_admission_initialization(&session)
        .unwrap()
        .is_none());
}

#[test]
fn stop_after_actual_persistence_never_publishes_ready_or_repeats_initialization() {
    for lost in [false, true] {
        let (_directory, service, session) = fixture();
        let startup = StartupControl::new();
        LOSE_REPLY.set(lost);
        STOP_AFTER_PERSIST.with(|slot| *slot.borrow_mut() = Some(startup.stop_token()));
        startup.initialize_admission(&service, &session);
        let state = startup.admission.lock().unwrap().clone();
        assert_eq!(state.phase, Phase::Unavailable);
        assert!(startup.stop_token().is_cancelled());
        let original = state.original.unwrap();
        let saved = service
            .read_original_admission_initialization(&session, original)
            .unwrap()
            .unwrap();
        assert_eq!(saved.revision, 1);
        startup.initialize_admission(&service, &session);
        assert_eq!(*startup.admission.lock().unwrap(), state);
        let next = StartupControl::new();
        next.initialize_admission(&service, &session);
        assert_eq!(next.admission.lock().unwrap().phase, Phase::Ready);
        assert_eq!(next.admission.lock().unwrap().original, None);
        assert_eq!(
            service
                .inspect_admission_initialization(&session)
                .unwrap()
                .unwrap()
                .revision,
            saved.revision
        );
    }
}

#[test]
fn cold_native_startup_proves_existing_admission_without_another_initialization() {
    let (directory, service, session) = fixture();
    let original = StartupControl::new();
    original.initialize_admission(&service, &session);
    assert_eq!(original.admission.lock().unwrap().phase, Phase::Ready);
    let original_id = original.admission.lock().unwrap().original.unwrap();
    drop(service);
    let reopened = CoordinatorService::new(
        Store::open(directory.path().join("admission.db"), &[229; 32]).unwrap(),
    );
    let session = reopened.begin_execution_lifecycle().unwrap();
    assert!(reopened.inspect_admission_initialization(&session).is_err());
    let startup = StartupControl::new();
    startup.initialize_admission(&reopened, &session);
    let state = startup.admission.lock().unwrap().clone();
    assert_eq!(state.phase, Phase::Ready);
    assert_eq!(
        state.original, None,
        "read-only proof never mints another bootstrap original"
    );
    assert_eq!(
        reopened
            .inspect_admission_initialization(&session)
            .unwrap()
            .unwrap()
            .revision,
        1
    );
    assert_eq!(
        reopened
            .read_original_admission_initialization(&session, original_id)
            .unwrap()
            .unwrap()
            .revision,
        1
    );
}
