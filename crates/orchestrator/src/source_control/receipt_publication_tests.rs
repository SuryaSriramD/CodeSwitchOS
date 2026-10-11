use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
#[test]
fn original_receipt_publication_is_historical_and_never_replays_work() {
    let f = Fixture::new();
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    let original = f.run(&request);
    let lookup = ScmOperationLookup {
        scope: request.scope.clone(),
        request_id: request.request_id,
    };
    let project = lookup.scope.expected_project_id;
    f.service.store.commit_with_inventory(&crate::project_lifecycle::project_lifecycle_key(project),0,"receipt-publication-deleting",&serde_json::json!({"schema_version":1,"project_id":project,"generation":1,"state":"deleting"}),&[],&[],&[],&CommitInventory::project(&project.to_string(),0)).unwrap();
    let before = current(&f.service.store, &f.session).unwrap().revision;
    let value = f
        .service
        .publish_source_control_receipt(
            &f.session,
            &lookup,
            &request,
            &Some(original.clone()),
            |value| value,
        )
        .unwrap()
        .unwrap();
    assert_eq!(value, original);
    assert_eq!(
        current(&f.service.store, &f.session).unwrap().revision,
        before
    );
}
#[test]
fn changed_core_or_forged_receipt_never_enters_publication_callback() {
    for mode in ["core", "view", "request"] {
        let f = Fixture::new();
        let mut request = f.request(ScmAction::Stage {
            paths: vec!["a.txt".into()],
        });
        let mut value = f.run(&request);
        let lookup = ScmOperationLookup {
            scope: request.scope.clone(),
            request_id: request.request_id,
        };
        if mode == "core" {
            f.service.begin_execution_lifecycle().unwrap();
        } else if mode == "view" {
            value.output.push_str("foreign");
        } else {
            request.state_token.push_str("foreign");
        }
        let called = AtomicBool::new(false);
        assert!(f
            .service
            .publish_source_control_receipt(&f.session, &lookup, &request, &Some(value), |_| called
                .store(true, Ordering::Release))
            .is_err());
        assert!(!called.load(Ordering::Acquire));
    }
}

#[test]
fn fallback_receipt_publication_authenticates_existing_and_lookup_without_new_work() {
    let f = Fixture::new();
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    let receipt = f
        .service
        .reject_source_control_capacity(&f.session, &request)
        .unwrap();
    let lookup = f.lookup(&request);
    let before = current(&f.service.store, &f.session).unwrap().revision;
    let index_before = std::fs::read(f.root.join(".git/index")).unwrap();
    let launches = codeswitch_workspace::source_control::GitLaunchObservation::begin();
    for original in [None, Some(&request)] {
        let value = f
            .service
            .publish_source_control_recovery_receipt(
                &f.session,
                &lookup,
                original,
                &Some(receipt.clone()),
                |value| value,
            )
            .unwrap();
        assert_eq!(value, Some(receipt.clone()));
    }
    assert_eq!(
        current(&f.service.store, &f.session).unwrap().revision,
        before
    );
    assert!(launches.finish().is_some());
    assert_eq!(
        std::fs::read(f.root.join(".git/index")).unwrap(),
        index_before
    );
    assert_eq!(
        std::fs::read_to_string(f.root.join("a.txt")).unwrap(),
        "changed\n"
    );
}
#[test]
fn fallback_core_scope_input_and_receipt_drift_refuse_callback_including_missing_id_mismatch() {
    for mode in ["core", "scope", "input", "view", "missing-id"] {
        let f = Fixture::new();
        let mut request = f.request(ScmAction::Stage {
            paths: vec!["a.txt".into()],
        });
        let receipt = f
            .service
            .reject_source_control_capacity(&f.session, &request)
            .unwrap();
        let mut expected = Some(receipt);
        let mut lookup = f.lookup(&request);
        match mode {
            "core" => {
                f.service.begin_execution_lifecycle().unwrap();
            }
            "scope" => lookup.scope.repository_id = "foreign".into(),
            "input" => request.state_token.push_str("foreign"),
            "view" => expected.as_mut().unwrap().output.push_str("foreign"),
            "missing-id" => {
                lookup.request_id = Uuid::new_v4();
                expected = None;
            }
            _ => unreachable!(),
        }
        let called = AtomicBool::new(false);
        assert!(
            f.service
                .publish_source_control_recovery_receipt(
                    &f.session,
                    &lookup,
                    Some(&request),
                    &expected,
                    |_| called.store(true, Ordering::Release),
                )
                .is_err(),
            "{mode}"
        );
        assert!(!called.load(Ordering::Acquire), "{mode}");
    }
}
