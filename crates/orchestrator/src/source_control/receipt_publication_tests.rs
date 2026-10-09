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
