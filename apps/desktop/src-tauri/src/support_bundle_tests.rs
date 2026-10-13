use super::*;
fn complete(broker: &SupportBroker, id: Uuid) -> SaveStatus {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(status) = broker.inspect(id) {
            if status.phase != SavePhase::ChoosingDestination {
                return status;
            }
        }
        assert!(
            Instant::now() < deadline,
            "original support worker did not join"
        );
        std::thread::yield_now();
    }
}

fn facts() -> OperationalFacts {
    OperationalFacts {
        app_version: "0.1.0",
        operating_system: "macos",
        architecture: "aarch64",
        kernel_release: Some("25.0.0".into()),
        binary_supported_schema: codeswitch_storage::supported_schema_version(),
        adapter_expected_versions: AdapterPins {
            codex: "0.153.4",
            claude: "2.1.283",
        },
        startup_phase: Some(crate::startup::StartupPhase::Failed),
        startup_attempt: Some(3),
        startup_attempt_id: Some(Uuid::new_v4()),
        startup_stage: Some(crate::startup::StartupStage::Recovering),
        startup_error_present: Some(true),
        maintenance_busy: Some(false),
        recovery_phase: Some(crate::recovery::RecoveryJobPhase::RetryRequired),
        recovery_error_present: Some(true),
        recovery_counters: None,
    }
}
fn request(p: &SupportPreview) -> SaveRequest {
    SaveRequest {
        report_id: p.report_id,
        sha256: p.sha256.clone(),
    }
}
#[test]
fn exact_preview_bytes_are_bounded_and_manifested() {
    let broker = SupportBroker::default();
    let p = broker.preview(facts()).unwrap();
    assert!(p.byte_length < MAX_REPORT_BYTES);
    assert_eq!(p.byte_length, p.content.len());
    let v: serde_json::Value = serde_json::from_str(&p.content).unwrap();
    assert_eq!(v["version"], 1);
    assert_eq!(v["omissions"].as_array().unwrap().len(), 6);
    assert_eq!(v["delivery"]["automaticUpload"], false);
    let work = broker.claim(&request(&p)).unwrap();
    assert_eq!(work.work.content, p.content);
    assert_eq!(work.work.hash, p.sha256);
    assert_eq!(
        format!("{:x}", Sha256::digest(work.work.content.as_bytes())),
        p.sha256
    );
}
#[test]
fn changed_unknown_and_expired_previews_cannot_save() {
    let b = SupportBroker::default();
    let p = b.preview(facts()).unwrap();
    assert!(b
        .claim(&SaveRequest {
            report_id: p.report_id,
            sha256: "bad".into()
        })
        .is_err());
    assert!(b
        .claim(&SaveRequest {
            report_id: Uuid::new_v4(),
            sha256: p.sha256.clone()
        })
        .is_err());
    b.reports.lock().unwrap()[0].created =
        Instant::now() - PREVIEW_LIFETIME - Duration::from_secs(1);
    assert!(b.claim(&request(&p)).is_err());
    assert_eq!(b.inspect(p.report_id).unwrap().phase, SavePhase::Preview);
}
#[test]
fn lost_reply_concurrent_save_and_restart_never_reopen_chooser() {
    let b = SupportBroker::default();
    let p = b.preview(facts()).unwrap();
    let second = b.preview(facts()).unwrap();
    let _work = b.claim(&request(&p)).unwrap();
    assert!(b.claim(&request(&p)).is_err());
    assert!(b.claim(&request(&second)).is_err());
    assert_eq!(
        b.inspect(p.report_id).unwrap().phase,
        SavePhase::ChoosingDestination
    );
    let directory = tempfile::tempdir().unwrap();
    _work
        .start_local(Some(
            directory.path().canonicalize().unwrap().join("report.json"),
        ))
        .unwrap();
    let result = complete(&b, p.report_id);
    assert_eq!(result.phase, SavePhase::Saved);
    assert!(b.claim(&request(&p)).is_err());
    assert_eq!(
        b.inspect(p.report_id).unwrap().file_name.as_deref(),
        Some("report.json")
    );
    assert!(SupportBroker::default().claim(&request(&p)).is_err());
}
#[test]
fn cancellation_and_partial_failure_require_a_new_review() {
    for cancelled in [true, false] {
        let b = SupportBroker::default();
        let p = b.preview(facts()).unwrap();
        let task = b.claim(&request(&p)).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory
            .path()
            .canonicalize()
            .unwrap()
            .join("existing.json");
        std::fs::write(&path, "private existing bytes").unwrap();
        task.start_local(if cancelled { None } else { Some(path.clone()) })
            .unwrap();
        let status = complete(&b, p.report_id);
        assert_eq!(
            status.phase,
            if cancelled {
                SavePhase::Cancelled
            } else {
                SavePhase::Uncertain
            }
        );
        assert!(!serde_json::to_string(&status)
            .unwrap()
            .contains("private existing bytes"));
        assert!(b.claim(&request(&p)).is_err());
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            "private existing bytes"
        );
    }
}
#[test]
fn bounded_preview_churn_keeps_pending_work_and_forgets_without_authority() {
    let b = SupportBroker::default();
    let first = b.preview(facts()).unwrap();
    let original = b.claim(&request(&first)).unwrap();
    let old = b.preview(facts()).unwrap();
    for _ in 0..40 {
        b.preview(facts()).unwrap();
    }
    assert_eq!(b.reports.lock().unwrap().len(), MAX_REPORTS);
    assert_eq!(
        b.inspect(first.report_id).unwrap().phase,
        SavePhase::ChoosingDestination
    );
    assert!(b.inspect(old.report_id).is_err());
    original.start_local(None).unwrap();
    assert_eq!(complete(&b, first.report_id).phase, SavePhase::Cancelled);
    assert!(b.claim(&request(&old)).is_err());
}
#[test]
fn platform_release_cannot_embed_paths_names_or_credential_strings() {
    assert_eq!(screened_release(b"25.0.0\0ignored"), Some("25.0.0".into()));
    for input in [
        b"token=secret".as_slice(),
        b"/Users/name",
        b"25.0.0\nprivate",
        b"",
        b"12345678901234567890123456789012345",
    ] {
        assert_eq!(screened_release(input), None);
    }
}
#[test]
fn recovery_metrics_bound_codes_and_omit_original_operation_identities() {
    use codeswitch_orchestrator::startup_recovery::{
        RecoveryIssue, RecoveryIssueCode, RecoveryPhase, StartupRecoveryView,
    };
    let private_id = Uuid::new_v4();
    let view = StartupRecoveryView {
        revision: 12,
        core_instance: private_id,
        core_generation: 15,
        phase: RecoveryPhase::NeedsAttention,
        inspected_records: 101,
        interrupted_approvals: 2,
        reconciled_deliveries: 3,
        reconciled_worker_histories: 4,
        unresolved_records: 5,
        current: None,
        issues: vec![
            RecoveryIssue {
                code: RecoveryIssueCode::InvalidEvidence,
                run_id: Some(private_id),
                action_id: Some(private_id),
                dispatch_id: Some(private_id)
            };
            100
        ],
        issues_truncated: false,
        execution_available: false,
    };
    let output = serde_json::to_value(RecoveryCounters::from_view(&view)).unwrap();
    assert_eq!(output["inspectedRecords"], 101);
    assert_eq!(output["issueCodes"].as_array().unwrap().len(), 32);
    assert_eq!(output["issueCodesTruncated"], true);
    assert!(!output.to_string().contains(&private_id.to_string()));
    assert!(output.get("current").is_none());
    assert!(output.get("coreGeneration").is_none());
}
#[test]
fn uncertain_originals_are_not_evicted_by_preview_churn() {
    let b = SupportBroker::default();
    let first = b.preview(facts()).unwrap();
    let task = b.claim(&request(&first)).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().canonicalize().unwrap().join("existing");
    std::fs::write(&path, "original").unwrap();
    task.start_local(Some(path)).unwrap();
    assert_eq!(complete(&b, first.report_id).phase, SavePhase::Uncertain);
    for _ in 0..40 {
        b.preview(facts()).unwrap();
    }
    assert_eq!(
        b.inspect(first.report_id).unwrap().phase,
        SavePhase::Uncertain
    );
    assert!(b.claim(&request(&first)).is_err());
    assert!(Arc::ptr_eq(
        b.reports
            .lock()
            .unwrap()
            .iter()
            .find(|r| r.preview.report_id == first.report_id)
            .unwrap()
            .save
            .as_ref()
            .unwrap(),
        &task
    ));
}
