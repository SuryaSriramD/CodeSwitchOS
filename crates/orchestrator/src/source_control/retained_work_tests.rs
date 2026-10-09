use super::*;
fn work(f: &Fixture) -> (ScmOperationRequest, SourceControlWork) {
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    let work = f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap()
        .work
        .unwrap();
    (request, work)
}
#[test]
fn borrowed_original_success_cannot_execute_twice_or_follow_later_human_bytes() {
    let f = Fixture::new();
    let (request, mut work) = work(&f);
    let first = f
        .service
        .observe_source_control_completion_retained(&f.session, &mut work)
        .unwrap();
    assert!(work.attempted);
    std::fs::write(f.root.join("a.txt"), "later human bytes\n").unwrap();
    assert!(f
        .service
        .observe_source_control_completion_retained(&f.session, &mut work)
        .is_err());
    let saved = f
        .service
        .persist_source_control_completion(&f.session, &first)
        .unwrap();
    assert_eq!(saved.request_id, request.request_id);
    let repo = git2::Repository::open(&f.root).unwrap();
    let entry = repo
        .index()
        .unwrap()
        .get_path(Path::new("a.txt"), 0)
        .unwrap();
    assert_eq!(repo.find_blob(entry.id).unwrap().content(), b"changed\n");
}
#[test]
fn borrowed_core_failure_keeps_actual_work_spent_and_does_not_mint_replacement() {
    let f = Fixture::new();
    let (request, mut work) = work(&f);
    let next = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .observe_source_control_completion_retained(&f.session, &mut work)
        .is_err());
    assert!(work.attempted);
    assert_eq!(work.record.request.request_id, request.request_id);
    assert!(f
        .service
        .observe_source_control_completion_retained(&next, &mut work)
        .is_err());
    let repo = git2::Repository::open(&f.root).unwrap();
    let entry = repo
        .index()
        .unwrap()
        .get_path(Path::new("a.txt"), 0)
        .unwrap();
    assert_eq!(repo.find_blob(entry.id).unwrap().content(), b"original\n");
}
#[test]
fn lost_completion_does_not_reexecute_borrowed_work_with_matching_current_metadata() {
    let f = Fixture::new();
    let (request, mut work) = work(&f);
    let original = f
        .service
        .observe_source_control_completion_retained(&f.session, &mut work)
        .unwrap();
    drop(original);
    assert!(f
        .service
        .observe_source_control_completion_retained(&f.session, &mut work)
        .is_err());
    assert!(f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap()
        .work
        .is_none());
    assert!(work.attempted);
    assert_eq!(work.record.request.request_id, request.request_id);
}
