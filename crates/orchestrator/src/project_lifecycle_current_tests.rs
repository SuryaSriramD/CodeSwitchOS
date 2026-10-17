use super::*;
use codeswitch_storage::{CommitInventory, NativeProjectLifecycleState, Store};
use serde_json::json;

const KEY: [u8; 32] = [235; 32];
fn fixture() -> (tempfile::TempDir, CoordinatorService, CoreSession) {
    let dir = tempfile::tempdir().unwrap();
    let service = CoordinatorService::new(Store::open(dir.path().join("state.db"), &KEY).unwrap());
    let session = service.begin_execution_lifecycle().unwrap();
    (dir, service, session)
}
fn counts(dir: &tempfile::TempDir) -> Vec<u64> {
    let c = rusqlite::Connection::open_with_flags(
        dir.path().join("state.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "eb".repeat(32)))
        .unwrap();
    [
        "commands",
        "projections",
        "events",
        "outbox",
        "data_inventory_commits",
        "data_inventory_records",
        "data_inventory_references",
    ]
    .into_iter()
    .map(|table| {
        c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    })
    .collect()
}
fn prepare(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
) -> ProjectLifecycleInspection {
    service
        .prepare_project_lifecycle_inspection(session, project, Arc::new(AtomicBool::new(false)))
        .unwrap()
}
fn complete(
    service: &CoordinatorService,
    session: &CoreSession,
    owner: &mut ProjectLifecycleInspection,
) {
    for _ in 0..2000 {
        let before = owner.progress();
        if before.complete {
            return;
        }
        let deadline = owner.deadline;
        let after = service
            .advance_project_lifecycle_inspection(session, owner)
            .unwrap();
        assert_eq!(owner.deadline, deadline);
        assert!(after.original_records - before.original_records <= 1);
        assert!(after.physical_rows - before.physical_rows <= 1);
        assert!(!after.interrupted);
    }
    assert!(
        owner.progress().complete,
        "original source budget exhausted"
    );
}
fn write(service: &CoordinatorService, project: Uuid, before: u64, state: &str) {
    service
        .store
        .commit_with_inventory(
            &super::super::project_lifecycle_key(project),
            before,
            &format!("lifecycle-owner:{project}:{before}"),
            &json!({"schema_version":1,"project_id":project,"generation":before+1,"state":state}),
            &[],
            &[],
            &[],
            &CommitInventory::project(&project.to_string(), 0),
        )
        .unwrap();
}
#[test]
fn actual_absent_source_completes_one_page_at_a_time_and_finishes_once_without_writes() {
    let (dir, service, session) = fixture();
    let project = Uuid::new_v4();
    let before = counts(&dir);
    let mut owner = prepare(&service, &session, project);
    assert_eq!(owner.project(), project);
    assert!(!owner.progress().complete);
    assert!(service
        .finish_project_lifecycle_inspection(&session, &mut owner)
        .is_err());
    assert!(!owner.progress().interrupted);
    complete(&service, &session, &mut owner);
    assert!(owner.progress().original_records > 0);
    assert!(owner.progress().physical_rows > 0);
    let read = service
        .finish_project_lifecycle_inspection(&session, &mut owner)
        .unwrap();
    assert_eq!(read.project(), project);
    assert!(read.proven_absent());
    assert_eq!((read.revision(), read.generation()), (0, 0));
    assert_eq!(read.state(), NativeProjectLifecycleState::Active);
    assert!(owner.progress().interrupted);
    assert!(service
        .finish_project_lifecycle_inspection(&session, &mut owner)
        .is_err());
    assert!(service
        .advance_project_lifecycle_inspection(&session, &mut owner)
        .is_err());
    let gate = service.store.dispatch_guard().unwrap();
    assert!(service
        .store
        .read_native_project_lifecycle_with_dispatch(&gate, Uuid::new_v4())
        .is_err());
    assert_eq!(counts(&dir), before);
    // No project registration, policy, provider, process or deletion authority
    // was needed or created: this is only evidence for this exact UUID.
}
#[test]
fn held_dispatch_variants_do_not_reacquire_and_reject_a_foreign_guard() {
    let (dir, service, session) = fixture();
    let project = Uuid::new_v4();
    let before = counts(&dir);
    let gate = service.store.dispatch_guard().unwrap();
    let mut owner = service
        .prepare_project_lifecycle_inspection_with_dispatch(
            &gate,
            &session,
            project,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    for _ in 0..2000 {
        if owner.progress().complete {
            break;
        }
        service
            .advance_project_lifecycle_inspection_with_dispatch(&gate, &session, &mut owner)
            .unwrap();
    }
    assert!(owner.progress().complete);
    assert!(service
        .finish_project_lifecycle_inspection_with_dispatch(&gate, &session, &mut owner)
        .unwrap()
        .proven_absent());
    drop(gate);
    let other = Store::open(dir.path().join("state.db"), &KEY).unwrap();
    let foreign = other.dispatch_guard().unwrap();
    assert!(service
        .prepare_project_lifecycle_inspection_with_dispatch(
            &foreign,
            &session,
            project,
            Arc::new(AtomicBool::new(false)),
        )
        .is_err());
    assert_eq!(counts(&dir), before);
}
#[test]
fn same_core_and_database_cannot_move_original_custody_to_another_store() {
    for completed in [false, true] {
        let (dir, service, session) = fixture();
        let mut owner = prepare(&service, &session, Uuid::new_v4());
        if completed {
            complete(&service, &session, &mut owner);
        }
        let other =
            CoordinatorService::new(Store::open(dir.path().join("state.db"), &KEY).unwrap());
        assert_eq!(
            working_copy::check_session(&other, &session).unwrap(),
            owner.core_revision
        );
        let before = counts(&dir);
        if completed {
            assert!(other
                .finish_project_lifecycle_inspection(&session, &mut owner)
                .is_err());
        } else {
            assert!(other
                .advance_project_lifecycle_inspection(&session, &mut owner)
                .is_err());
        }
        assert!(owner.progress().interrupted);
        assert!(service
            .finish_project_lifecycle_inspection(&session, &mut owner)
            .is_err());
        assert_eq!(counts(&dir), before);
    }
}
#[test]
fn changed_core_refuses_pending_and_completed_original_without_restarting_it() {
    for completed in [false, true] {
        let (dir, service, session) = fixture();
        let mut owner = prepare(&service, &session, Uuid::new_v4());
        if completed {
            complete(&service, &session, &mut owner);
        }
        let next = service.begin_execution_lifecycle().unwrap();
        let before = counts(&dir);
        if completed {
            assert!(service
                .finish_project_lifecycle_inspection(&next, &mut owner)
                .is_err());
        } else {
            assert!(service
                .advance_project_lifecycle_inspection(&next, &mut owner)
                .is_err());
        }
        assert!(owner.progress().interrupted);
        assert!(service
            .finish_project_lifecycle_inspection(&session, &mut owner)
            .is_err());
        assert_eq!(counts(&dir), before);
    }
}
#[test]
fn original_stop_or_deadline_is_sticky_before_pages_and_final_publication() {
    for completed in [false, true] {
        for stop_now in [false, true] {
            let (dir, service, session) = fixture();
            let stop = Arc::new(AtomicBool::new(false));
            let mut owner = service
                .prepare_project_lifecycle_inspection(&session, Uuid::new_v4(), stop.clone())
                .unwrap();
            if completed {
                complete(&service, &session, &mut owner);
            }
            if stop_now {
                stop.store(true, Ordering::Release);
            } else {
                owner.deadline = Instant::now();
            }
            let before = counts(&dir);
            if completed {
                assert!(service
                    .finish_project_lifecycle_inspection(&session, &mut owner)
                    .is_err());
            } else {
                assert!(service
                    .advance_project_lifecycle_inspection(&session, &mut owner)
                    .is_err());
            }
            stop.store(false, Ordering::Release);
            assert!(owner.progress().interrupted);
            assert!(service
                .finish_project_lifecycle_inspection(&session, &mut owner)
                .is_err());
            assert_eq!(counts(&dir), before);
        }
    }
    let (dir, service, session) = fixture();
    let before = counts(&dir);
    assert!(service
        .prepare_project_lifecycle_inspection(
            &session,
            Uuid::new_v4(),
            Arc::new(AtomicBool::new(true)),
        )
        .is_err());
    assert!(service
        .prepare_project_lifecycle_inspection(
            &session,
            Uuid::nil(),
            Arc::new(AtomicBool::new(false)),
        )
        .is_err());
    assert_eq!(counts(&dir), before);
}
#[test]
fn completed_owner_cannot_publish_later_state_but_new_inspection_reports_it_without_effects() {
    let (dir, service, session) = fixture();
    let project = Uuid::new_v4();
    write(&service, project, 0, "active");
    let mut owner = prepare(&service, &session, project);
    complete(&service, &session, &mut owner);
    write(&service, project, 1, "deleting");
    let before = counts(&dir);
    assert!(service
        .finish_project_lifecycle_inspection(&session, &mut owner)
        .is_err());
    assert!(owner.progress().interrupted);
    let mut next = prepare(&service, &session, project);
    complete(&service, &session, &mut next);
    let read = service
        .finish_project_lifecycle_inspection(&session, &mut next)
        .unwrap();
    assert_eq!((read.revision(), read.generation()), (2, 2));
    assert_eq!(read.state(), NativeProjectLifecycleState::Deleting);
    assert!(!read.proven_absent());
    assert_eq!(counts(&dir), before);
}

#[test]
fn finished_original_rechecks_without_reissuing_inspection_and_rejects_changed_source() {
    let (dir, service, session) = fixture();
    let project = Uuid::new_v4();
    let mut owner = prepare(&service, &session, project);
    assert!(service
        .recheck_finished_project_lifecycle_inspection(&session, &owner)
        .is_err());
    complete(&service, &session, &mut owner);
    assert!(service
        .recheck_finished_project_lifecycle_inspection(&session, &owner)
        .is_err());
    service
        .finish_project_lifecycle_inspection(&session, &mut owner)
        .unwrap();
    let before = counts(&dir);
    service
        .recheck_finished_project_lifecycle_inspection(&session, &owner)
        .unwrap();
    service
        .recheck_finished_project_lifecycle_inspection(&session, &owner)
        .unwrap();
    assert_eq!(counts(&dir), before);
    assert!(service
        .finish_project_lifecycle_inspection(&session, &mut owner)
        .is_err());
    owner.stop.store(true, Ordering::Release);
    assert!(service
        .recheck_finished_project_lifecycle_inspection(&session, &owner)
        .is_err());
    let mut owner = prepare(&service, &session, project);
    complete(&service, &session, &mut owner);
    service
        .finish_project_lifecycle_inspection(&session, &mut owner)
        .unwrap();
    write(&service, project, 0, "deleting");
    let before = counts(&dir);
    assert!(service
        .recheck_finished_project_lifecycle_inspection(&session, &owner)
        .is_err());
    assert_eq!(counts(&dir), before);
}
