//! Real local Git plus encrypted Store; queued observations grant no mutation.
use super::*;
fn lifecycle(f: &Fixture, revision: u64, state: &str) {
    let project = f.scope.expected_project_id;
    f.service.store.commit_with_inventory(
        &crate::project_lifecycle::project_lifecycle_key(project), revision,
        &format!("scm-read-lifecycle-{revision}"),
        &serde_json::json!({"schema_version":1,"project_id":project,"generation":revision+1,"state":state}),
        &[], &[], &[], &CommitInventory::project(&project.to_string(), 0),
    ).unwrap();
}
fn diff(f: &Fixture) -> ScmDiffRequest {
    let status = f
        .service
        .source_control_status(&f.session, &f.scope)
        .unwrap();
    ScmDiffRequest {
        scope: f.scope.clone(),
        state_token: status.git.state_token,
        path: "a.txt".into(),
        layer: codeswitch_workspace::source_control::ScmLayer::Working,
    }
}
#[test]
fn actual_status_and_diff_move_once_from_original_authenticated_read() {
    let f = Fixture::new();
    let before = current(&f.service.store, &f.session).unwrap();
    let read = f
        .service
        .observe_source_control_status(&f.session, &f.scope)
        .unwrap();
    assert_eq!(
        read.deliver(&f.service, &f.session).unwrap().project_id,
        f.scope.expected_project_id
    );
    let read = f
        .service
        .observe_source_control_diff(&f.session, &diff(&f))
        .unwrap();
    assert!(read
        .deliver(&f.service, &f.session)
        .unwrap()
        .git
        .patch
        .contains("changed"));
    assert_eq!(
        current(&f.service.store, &f.session).unwrap().revision,
        before.revision
    );
}
#[test]
fn queued_original_status_refuses_replaced_core_or_reopened_service() {
    for replace_core in [false, true] {
        let f = Fixture::new();
        let read = f
            .service
            .observe_source_control_status(&f.session, &f.scope)
            .unwrap();
        if replace_core {
            f.service.begin_execution_lifecycle().unwrap();
            assert!(read.deliver(&f.service, &f.session).is_err());
        } else {
            let replacement = CoordinatorService::new(Store::open(&f.database, &[67; 32]).unwrap());
            assert!(read.deliver(&replacement, &f.session).is_err());
        }
    }
}
#[test]
fn queued_diff_rejects_deletion_and_active_generation_aba() {
    for restore in [false, true] {
        let f = Fixture::new();
        let request = diff(&f);
        let read = f
            .service
            .observe_source_control_diff(&f.session, &request)
            .unwrap();
        lifecycle(&f, 0, "deleting");
        if restore {
            lifecycle(&f, 1, "active");
        }
        assert!(matches!(
            read.deliver(&f.service, &f.session),
            Err(Error::Permission(_))
        ));
        if !restore {
            assert!(matches!(
                f.service.observe_source_control_diff(&f.session, &request),
                Err(Error::Permission(_))
            ));
        }
    }
}
#[test]
fn deletion_refuses_content_but_original_receipt_recovery_remains_historical() {
    let f = Fixture::new();
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    let original = f.run(&request);
    lifecycle(&f, 0, "deleting");
    assert!(matches!(
        f.service.source_control_status(&f.session, &f.scope),
        Err(Error::Permission(_))
    ));
    // Deletion does not erase an original no-replay result or release its writer.
    assert_eq!(
        f.service
            .source_control_existing_request(&f.session, &request)
            .unwrap()
            .unwrap(),
        original
    );
}
