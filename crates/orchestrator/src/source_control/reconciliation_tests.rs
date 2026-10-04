use super::*;
fn lost(f: &Fixture, request: &ScmOperationRequest) {
    let prepared = f
        .service
        .prepare_source_control_operation(&f.session, request)
        .unwrap();
    f.service
        .claim_source_control(&f.session, prepared.work.as_ref().unwrap())
        .unwrap();
    drop(prepared);
    f.service
        .source_control_owner_ended(&f.session, &f.lookup(request))
        .unwrap();
}
#[test]
fn reconciliation_findings_persist_without_replay_release_or_duplicate_events() {
    let f = Fixture::new();
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    lost(&f, &request);
    let repo = git2::Repository::open(&f.root).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("a.txt")).unwrap();
    index.write().unwrap();
    let lookup = f.lookup(&request);
    let observed = f
        .service
        .reconcile_source_control_operation(&f.session, &lookup)
        .unwrap();
    assert_eq!(observed.request_id, request.request_id);
    assert_eq!(observed.phase, ScmOperationPhase::Unknown);
    let evidence = observed.reconciliation.as_ref().unwrap();
    assert!(!evidence.evidence.settlement_verified);
    assert_eq!(
        evidence.observed_project_revision,
        request.scope.expected_project_revision
    );
    assert!(evidence
        .evidence
        .findings
        .iter()
        .any(|v| v.area == "selectedIndex" && v.result == "observed"));
    let revision = load(&f.service.store, request.request_id)
        .unwrap()
        .unwrap()
        .revision;
    assert_eq!(
        f.service
            .reconcile_source_control_operation(&f.session, &lookup)
            .unwrap(),
        observed
    );
    assert_eq!(
        load(&f.service.store, request.request_id)
            .unwrap()
            .unwrap()
            .revision,
        revision
    );
    assert!(f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap()
        .work
        .is_none());
    assert!(reserve(&f.service.store, &f.session, &f.root).is_err());
    let state = current(&f.service.store, &f.session).unwrap();
    let owner = &state.scm_runs[&request.request_id];
    assert!(owner.started && owner.unknown && !owner.finished);
    let restarted = CoordinatorService::new(Store::open(&f.database, &[67; 32]).unwrap());
    let session = restarted.begin_execution_lifecycle().unwrap();
    assert_eq!(
        restarted
            .source_control_operation(&session, &lookup)
            .unwrap()
            .unwrap()
            .reconciliation,
        observed.reconciliation
    );
    assert!(reserve(&restarted.store, &session, &f.root).is_err());
}
#[test]
fn reconciliation_updated_findings_retain_original_action_and_request() {
    let f = Fixture::new();
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    lost(&f, &request);
    let first = f
        .service
        .reconcile_source_control_operation(&f.session, &f.lookup(&request))
        .unwrap();
    let repo = git2::Repository::open(&f.root).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("a.txt")).unwrap();
    index.write().unwrap();
    let second = f
        .service
        .reconcile_source_control_operation(&f.session, &f.lookup(&request))
        .unwrap();
    assert_ne!(
        first.reconciliation.unwrap().evidence.evidence_digest,
        second.reconciliation.unwrap().evidence.evidence_digest
    );
    let record = load(&f.service.store, request.request_id).unwrap().unwrap();
    assert_eq!(record.request_digest, request_digest(&request).unwrap());
    assert_eq!(record.view.phase, ScmOperationPhase::Unknown);
    assert!(reserve(&f.service.store, &f.session, &f.root).is_err());
}
#[test]
fn reconciliation_rejects_wrong_revision_copy_and_project_without_persisting() {
    let f = Fixture::new();
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    lost(&f, &request);
    let revision = load(&f.service.store, request.request_id)
        .unwrap()
        .unwrap()
        .revision;
    let mut foreign = f.lookup(&request);
    foreign.scope.repository_id = "wrong-copy".into();
    assert!(f
        .service
        .reconcile_source_control_operation(&f.session, &foreign)
        .is_err());
    foreign = f.lookup(&request);
    foreign.scope.expected_project_revision += 1;
    assert!(f
        .service
        .reconcile_source_control_operation(&f.session, &foreign)
        .is_err());
    foreign = f.lookup(&request);
    foreign.scope.expected_project_id = Uuid::new_v4();
    assert!(f
        .service
        .reconcile_source_control_operation(&f.session, &foreign)
        .is_err());
    assert_eq!(
        load(&f.service.store, request.request_id)
            .unwrap()
            .unwrap()
            .revision,
        revision
    );
}
#[test]
fn reconciliation_does_not_turn_live_or_unstarted_operations_into_findings() {
    let f = Fixture::new();
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    let prepared = f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap();
    let running = f
        .service
        .reconcile_source_control_operation(&f.session, &f.lookup(&request))
        .unwrap();
    assert_eq!(running.phase, ScmOperationPhase::Running);
    assert!(running.reconciliation.is_none());
    drop(prepared);
    f.service
        .source_control_owner_ended(&f.session, &f.lookup(&request))
        .unwrap();
    let failed = f
        .service
        .reconcile_source_control_operation(&f.session, &f.lookup(&request))
        .unwrap();
    assert_eq!(failed.phase, ScmOperationPhase::Failed);
    assert!(failed.reconciliation.is_none());
}

#[test]
fn reconciliation_retains_unavailable_scope_findings_without_replacing_owner() {
    let f = Fixture::new();
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    lost(&f, &request);
    let original_owner =
        current(&f.service.store, &f.session).unwrap().scm_runs[&request.request_id].clone();
    std::fs::rename(&f.root, f.root.with_extension("original")).unwrap();
    std::fs::create_dir(&f.root).unwrap();
    let operation = f
        .service
        .reconcile_source_control_operation(&f.session, &f.lookup(&request))
        .unwrap();
    assert_eq!(operation.phase, ScmOperationPhase::Unknown);
    assert!(operation
        .reconciliation
        .unwrap()
        .evidence
        .findings
        .iter()
        .any(|v| v.result == "unavailable" && v.summary.contains("directory identity")));
    assert_eq!(
        current(&f.service.store, &f.session).unwrap().scm_runs[&request.request_id],
        original_owner
    );
}
