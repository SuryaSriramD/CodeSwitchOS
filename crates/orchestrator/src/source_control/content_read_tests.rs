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

#[test]
fn restart_recovery_precedes_snapshot_and_later_revocation_still_withholds_content() {
    let f = Fixture::new();
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    let prepared = f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap();
    drop(
        f.service
            .claim_source_control(&f.session, prepared.work.as_ref().unwrap())
            .unwrap(),
    );
    let next = f.service.begin_execution_lifecycle().unwrap();
    let before = current(&f.service.store, &next).unwrap().revision;
    let read = f
        .service
        .observe_source_control_status(&next, &f.scope)
        .unwrap();
    let recovered = current(&f.service.store, &next).unwrap().revision;
    assert!(
        recovered > before,
        "actual original recovery journals before read capture"
    );
    let status = read.deliver(&f.service, &next).unwrap();
    let pending = status.pending_operation.unwrap();
    assert_eq!(
        serde_json::to_vec(&pending.request).unwrap(),
        serde_json::to_vec(&request).unwrap()
    );
    assert_eq!(pending.operation.phase, ScmOperationPhase::Unknown);
    assert!(!status.writable);
    assert_eq!(
        current(&f.service.store, &next).unwrap().revision,
        recovered
    );
    let later = f
        .service
        .observe_source_control_status(&next, &f.scope)
        .unwrap();
    assert_eq!(
        current(&f.service.store, &next).unwrap().revision,
        recovered
    );
    lifecycle(&f, 0, "deleting");
    let published = std::cell::Cell::new(false);
    assert!(later
        .publish(&f.service, &next, |_| published.set(true))
        .is_err());
    assert!(!published.get());
    assert_eq!(
        f.service
            .source_control_operation(&next, &f.lookup(&request))
            .unwrap()
            .unwrap(),
        pending.operation
    );
    assert_eq!(std::fs::read(f.root.join("a.txt")).unwrap(), b"changed\n");
}

#[test]
fn inactive_lifecycle_blocks_status_recovery_before_original_journal_changes() {
    let f = Fixture::new();
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    let prepared = f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap();
    drop(
        f.service
            .claim_source_control(&f.session, prepared.work.as_ref().unwrap())
            .unwrap(),
    );
    let next = f.service.begin_execution_lifecycle().unwrap();
    let before = load(&f.service.store, request.request_id).unwrap().unwrap();
    let execution = current(&f.service.store, &next).unwrap().revision;
    lifecycle(&f, 0, "deleting");
    assert!(matches!(
        f.service.observe_source_control_status(&next, &f.scope),
        Err(Error::Permission(_))
    ));
    let after = load(&f.service.store, request.request_id).unwrap().unwrap();
    assert_eq!(
        serde_json::to_vec(&before).unwrap(),
        serde_json::to_vec(&after).unwrap()
    );
    assert_eq!(
        current(&f.service.store, &next).unwrap().revision,
        execution
    );
    assert_eq!(after.stage, Stage::Started);
}
