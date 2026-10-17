use super::*;
use crate::service::projects::{OpenProjectRequest, ProjectOpenOperation};
fn navigate(f: &Fixture, operation: ProjectOpenOperation) {
    let c = f.service.project_catalog(&f.session).unwrap();
    f.service
        .open_project_fixture(
            &f.session,
            &OpenProjectRequest {
                command_id: Uuid::new_v4().to_string(),
                expected_project_id: c.selected_project_id,
                expected_project_revision: c.project_revision,
                expected_catalog_revision: c.revision,
                operation,
            },
        )
        .unwrap();
}
fn remove(f: &Fixture) {
    let root = f.dir.path().join("selected-other");
    std::fs::create_dir(&root).unwrap();
    navigate(
        f,
        ProjectOpenOperation::Register {
            name: "Other".into(),
            root_path: root.to_string_lossy().into(),
        },
    );
    navigate(
        f,
        ProjectOpenOperation::Remove {
            project_id: f.request.project_id,
        },
    );
}
fn refuses_content(f: &Fixture, original: &NativeProcessBatch) {
    let p = f.request.project_id;
    let run = original.receipt.process_run_id;
    assert!(matches!(
        f.service
            .search_native_process_evidence(&f.session, &f.query()),
        Err(Error::Permission(_))
    ));
    assert!(matches!(
        f.service.read_native_process_evidence_batch(
            &f.session,
            &NativeProcessEvidenceReadRequest {
                reference: reference_of(&original.receipt)
            }
        ),
        Err(Error::Permission(_))
    ));
    assert!(matches!(
        f.service.native_process_history(&f.session, p, run),
        Err(Error::Permission(_))
    ));
    assert!(matches!(
        f.service
            .native_process_evidence_page(&f.session, p, None, None, 1),
        Err(Error::Permission(_))
    ));
    assert!(matches!(
        f.service
            .inspect_native_process_request(&f.session, p, original.receipt.command_id),
        Err(Error::Permission(_))
    ));
    assert!(matches!(
        f.service
            .inspect_native_process_request(&f.session, p, Uuid::new_v4()),
        Err(Error::Permission(_))
    ));
}
#[test]
fn removed_project_retains_original_ack_but_refuses_every_public_content_reader() {
    let f = Fixture::new();
    let original = f.prepare();
    assert_eq!(
        f.service
            .search_native_process_evidence(&f.session, &f.query())
            .unwrap()
            .matches
            .len(),
        1
    );
    f.read(&original.receipt);
    remove(&f);
    refuses_content(&f, &original);
    // Native retry has its original full input and cannot return a fresh launch.
    // This deliberate original receipt path is unchanged by content authorization.
    let duplicate = f.prepare();
    assert!(duplicate.receipt.duplicate);
    assert!(!duplicate.receipt.execution_available);
    assert_eq!(
        duplicate.receipt.process_run_id,
        original.receipt.process_run_id
    );
    assert_eq!(duplicate.receipt.revision, original.receipt.revision);
    let (saved, _) = authenticated_query_batch(
        &f.service.store,
        f.request.project_id,
        original.receipt.command_id,
    )
    .unwrap()
    .unwrap();
    assert_eq!(saved.receipt, original.receipt);
}
#[test]
fn navigation_away_preserves_registered_history_but_remove_restore_invalidates_old_access() {
    let f = Fixture::new();
    let original = f.prepare();
    let prior = access::read(&f.service, &f.session, f.request.project_id).unwrap();
    let root = f.dir.path().join("registered-other");
    std::fs::create_dir(&root).unwrap();
    navigate(
        &f,
        ProjectOpenOperation::Register {
            name: "Other".into(),
            root_path: root.to_string_lossy().into(),
        },
    );
    assert_eq!(
        f.read(&original.receipt).reference,
        reference_of(&original.receipt)
    );
    assert!(access::revalidate(&f.service, &f.session, f.request.project_id, &prior).is_err());
    navigate(
        &f,
        ProjectOpenOperation::Remove {
            project_id: f.request.project_id,
        },
    );
    refuses_content(&f, &original);
    navigate(
        &f,
        ProjectOpenOperation::Register {
            name: "Restore retained project".into(),
            root_path: f.request.canonical_cwd.clone(),
        },
    );
    assert!(access::revalidate(&f.service, &f.session, f.request.project_id, &prior).is_err());
    assert_eq!(f.read(&original.receipt).batch.receipt, original.receipt);
    assert_eq!(
        f.service
            .native_process_history(
                &f.session,
                f.request.project_id,
                original.receipt.process_run_id
            )
            .unwrap()
            .receipt,
        original.receipt
    );
}
#[test]
fn active_lifecycle_revision_and_new_core_refuse_stale_read_fences() {
    let f = Fixture::new();
    let original = f.prepare();
    let prior = access::read(&f.service, &f.session, f.request.project_id).unwrap();
    f.service.store.commit_with_inventory(&crate::project_lifecycle::project_lifecycle_key(f.request.project_id), 0,
        "process-reader-next-lifecycle", &json!({"schema_version":1,"project_id":f.request.project_id,"generation":1,"state":"active"}),
        &[], &[], &[], &CommitInventory::project(&f.request.project_id.to_string(), 0)).unwrap();
    assert!(access::revalidate(&f.service, &f.session, f.request.project_id, &prior).is_err());
    let (view, original_core_and_lifecycle) = f
        .service
        .inspect_native_process_request(&f.session, f.request.project_id, f.request.request_id)
        .unwrap()
        .unwrap();
    assert!(!original_core_and_lifecycle);
    assert_eq!(view.receipt, original.receipt);
    f.service.begin_execution_lifecycle().unwrap();
    refuses_content(&f, &original);
}
