use super::*;
fn binding() -> WorkingCopyBinding {
    WorkingCopyBinding {
        project_id: Uuid::new_v4(),
        working_copy_id: "original".into(),
        root_generation: "fixture-root".into(),
    }
}
#[test]
fn cleanup_and_stopped_labels_never_become_global_settlement() {
    let copy = binding();
    for scope in [SettlementScope::Unknown, SettlementScope::ProcessGroupOnly] {
        let receipt = SourceSettlement {
            scope,
            launched: true,
            submitted: true,
            failure_class: None,
            settled: true,
            run_id: Uuid::new_v4().to_string(),
            working_copy: copy.clone(),
        };
        assert!(!receipt.allows_handoff());
    }
    let receipt = SourceSettlement {
        scope: SettlementScope::NoSubmission,
        launched: false,
        submitted: false,
        failure_class: None,
        settled: false,
        run_id: Uuid::new_v4().to_string(),
        working_copy: copy,
    };
    assert!(!receipt.allows_handoff());
}
#[test]
fn no_runtime_start_is_the_only_current_safe_receipt_class() {
    let receipt = SourceSettlement {
        scope: SettlementScope::NoSubmission,
        launched: false,
        submitted: false,
        failure_class: None,
        settled: true,
        run_id: Uuid::new_v4().to_string(),
        working_copy: binding(),
    };
    assert!(receipt.allows_handoff());
}
#[test]
fn failover_defaults_off_with_one_attempt() {
    let policy = FailoverPolicy::default();
    assert!(!policy.enabled);
    assert_eq!(policy.revision, 0);
    assert_eq!(policy.max_automatic_attempts, 1);
}
#[test]
fn snapshot_tools_cannot_read_live_parent_paths() {
    let root = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(root.path()).unwrap();
    std::fs::write(root.path().join("answer.txt"), "captured\n").unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(std::path::Path::new("answer.txt")).unwrap();
    index.write().unwrap();
    let tree_id = index.write_tree().unwrap();
    let tree = repository.find_tree(tree_id).unwrap();
    let sig = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    repository
        .commit(Some("HEAD"), &sig, &sig, "fixture", &tree, &[])
        .unwrap();
    let baseline = capture_baseline(root.path(), limits()).unwrap();
    std::fs::write(root.path().join("answer.txt"), "later\n").unwrap();
    assert_eq!(
        baseline.snapshot().file_contents("answer.txt"),
        Some(b"captured\n".as_slice())
    );
    assert!(baseline.snapshot().file_contents("../answer.txt").is_none());
    assert!(baseline.verify_source().is_err());
}
#[test]
fn credentials_have_no_model_snapshot_read_path() {
    for path in [
        ".env",
        "auth.json",
        "config/.env.production",
        "nested/id_rsa",
        "key.pem",
    ] {
        assert!(credential_path(path));
    }
    assert!(!credential_path(".env.example"));
    assert!(!credential_path("src/main.rs"));
}
#[test]
fn legacy_checkpoint_deserializes_without_verified_authority() {
    let checkpoint:ContinuationCheckpoint=serde_json::from_value(serde_json::json!({"commandId":Uuid::new_v4(),"sourceConversationId":Uuid::new_v4(),"sourceProvider":"codex","sourceUpdatedAt":1,"targetProvider":"claude","content":"old reference","digest":"old","omittedTurns":0})).unwrap();
    assert_eq!(checkpoint.schema_version, 0);
    assert!(checkpoint.handoff_id.is_none());
    assert!(checkpoint.verified_account.is_none());
}

#[test]
fn unavailable_policy_refuses_arming_and_preserves_exact_receipts() {
    let mut record = PolicyRecord::default();
    let enable = PolicyRequest { project_id: Uuid::new_v4().to_string(), command_id: Uuid::new_v4().to_string(), enabled: true, expected_revision: 0 };
    assert!(apply_policy(&mut record, &enable, Some(FAILOVER_UNAVAILABLE)).is_err());
    assert_eq!(record.policy.revision, 0);
    assert!(record.receipts.is_empty());
    // Pure transition fixture represents a formerly qualified build's retained receipt.
    let accepted = apply_policy(&mut record, &enable, None).unwrap();
    let disable = PolicyRequest { command_id: Uuid::new_v4().to_string(), enabled: false, expected_revision: 1, ..enable.clone() };
    assert!(!apply_policy(&mut record, &disable, Some(FAILOVER_UNAVAILABLE)).unwrap().enabled);
    let retry = apply_policy(&mut record, &enable, Some(FAILOVER_UNAVAILABLE)).unwrap();
    assert_eq!(retry.revision, accepted.revision);
    assert!(retry.enabled);
    assert!(retry.unavailable_reason.is_some());
    assert_eq!(record.policy.revision, 2);
    let conflict = PolicyRequest { enabled: false, ..enable.clone() };
    assert!(apply_policy(&mut record, &conflict, None).is_err());
    let stale = PolicyRequest { command_id: Uuid::new_v4().to_string(), ..disable };
    assert!(apply_policy(&mut record, &stale, Some(FAILOVER_UNAVAILABLE)).is_err());
    let stored = serde_json::to_value(&record).unwrap();
    assert!(stored["policy"].get("unavailableReason").is_none());
    assert!(serde_json::to_value(record.policy.status()).unwrap()["unavailableReason"].is_string());
}
