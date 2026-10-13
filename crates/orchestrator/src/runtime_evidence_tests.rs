use super::*;
use codeswitch_providers::{AuthenticationState, BillingSource, ConnectionAuthMode};

fn fixture() -> (tempfile::TempDir, Store, CoreSession) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("evidence.db"), &[77; 32]).unwrap();
    let session = ExecutionAuthority::new(&store)
        .begin_core("inspection-fixture-core", 0)
        .unwrap()
        .session;
    (dir, store, session)
}
fn request() -> InspectCodexRuntimeRequest {
    InspectCodexRuntimeRequest {
        command_id: Uuid::new_v4(),
    }
}
fn ticket(
    service: &RuntimeEvidenceService<'_>,
    session: &CoreSession,
    req: &InspectCodexRuntimeRequest,
) -> InspectionTicket {
    match service.prepare(session, req).unwrap() {
        InspectionPreparation::Start(t) => *t,
        _ => panic!("expected new intent"),
    }
}
fn report() -> CodexRuntimeInspection {
    use codeswitch_providers::connection::inspection::*;
    let now = chrono::Utc::now().to_rfc3339();
    CodexRuntimeInspection {
        provider: ProviderKind::Codex,
        observed_at: now.clone(),
        executable: MeasuredExecutable {
            path: "/fixture/codex".into(),
            sha256: "a".repeat(64),
            size_bytes: 1024,
            device: "1".into(),
            inode: "2".into(),
            file_mode: 0o755,
            modified_at_ns: "3".into(),
            changed_at_ns: "3".into(),
        },
        runtime_version: "codex-cli 0.153.4".into(),
        inspection_cwd: "/".into(),
        environment: InspectionEnvironment {
            credential_overrides_present: false,
            provider_endpoint_overrides_present: false,
            runtime_home_override_present: false,
        },
        configuration: CodexConfigurationSummary {
            sandbox: ReportedSandbox::Unknown,
            approval: ReportedApproval::Unknown,
            forced_login: ReportedLogin::Unspecified,
            model_provider: ReportedModelProvider::Unspecified,
            workspace_network_access: None,
            custom_providers_present: None,
            mcp_configuration_present: None,
            hooks_configuration_present: None,
        },
        connection: ConnectionObservation {
            provider: ProviderKind::Codex,
            installed: true,
            version: Some("codex-cli 0.153.4".into()),
            authentication: AuthenticationState::Authenticated,
            auth_mode: ConnectionAuthMode::Subscription,
            account_fingerprint: Some("b".repeat(64)),
            account_label: Some("f***@example.test".into()),
            observed_at: now,
            billing_source: BillingSource::Unknown,
            credential_precedence_verified: false,
            execution_eligible: false,
            detail: "Synthetic fixture observation".into(),
        },
        continuity_isolation: None,
        inspection_digest: "c".repeat(64),
        execution_eligible: false,
        credential_precedence_verified: false,
        limitations: vec![
            InspectionLimitation::InstallationScopeOnly,
            InspectionLimitation::ContainmentUnverified,
        ],
    }
}

#[test]
fn exact_retries_preserve_original_intent_and_result_without_new_ticket() {
    let (_dir, store, session) = fixture();
    let svc = RuntimeEvidenceService::new(&store);
    let req = request();
    let t = ticket(&svc, &session, &req);
    let pending = svc.get(&session, &req).unwrap().unwrap();
    assert_eq!(pending.state, InspectionState::Pending);
    assert_eq!(pending.sources.len(), 1);
    assert!(matches!(
        svc.prepare(&session, &req).unwrap(),
        InspectionPreparation::Existing(_)
    ));
    let done = t.finish(Some(report())).unwrap();
    let first = svc.commit(&session, &done).unwrap();
    let retry = svc.commit(&session, &done).unwrap();
    assert_eq!(value(&first).unwrap(), value(&retry).unwrap());
    assert_eq!(first.sources.len(), 2);
    assert_eq!(first.state, InspectionState::Completed);
    assert!(!first.execution_eligible);
    assert!(matches!(
        svc.prepare(&session, &req).unwrap(),
        InspectionPreparation::Existing(_)
    ));
    assert_eq!(svc.head().unwrap(), 1);
}

#[test]
fn restart_preserves_historical_results_and_interrupts_unfinished_intents() {
    let (dir, store, session) = fixture();
    let req = request();
    let unfinished = request();
    let svc = RuntimeEvidenceService::new(&store);
    let done = ticket(&svc, &session, &req).finish(Some(report())).unwrap();
    svc.commit(&session, &done).unwrap();
    let abandoned = ticket(&svc, &session, &unfinished).finish(None).unwrap();
    drop(store);
    let reopened = Store::open(dir.path().join("evidence.db"), &[77; 32]).unwrap();
    let authority = ExecutionAuthority::new(&reopened);
    let fresh = authority
        .begin_core("second-core", authority.snapshot().unwrap().revision)
        .unwrap()
        .session;
    let svc = RuntimeEvidenceService::new(&reopened);
    assert!(svc.get(&session, &req).is_err());
    assert!(svc.commit(&fresh, &abandoned).is_err());
    assert_eq!(
        svc.get(&fresh, &req).unwrap().unwrap().state,
        InspectionState::Completed
    );
    assert_eq!(
        svc.get(&fresh, &unfinished).unwrap().unwrap().state,
        InspectionState::Interrupted
    );
    assert!(matches!(
        svc.prepare(&fresh, &unfinished).unwrap(),
        InspectionPreparation::Existing(_)
    ));
    assert!(matches!(
        svc.prepare(&fresh, &request()).unwrap(),
        InspectionPreparation::Start(_)
    ));
}

#[test]
fn bounded_history_keeps_start_order_and_prior_success_after_failure() {
    let (_dir, store, session) = fixture();
    let svc = RuntimeEvidenceService::new(&store);
    let first = request();
    let delayed = ticket(&svc, &session, &first);
    let failed = ticket(&svc, &session, &request()).finish(None).unwrap();
    svc.commit(&session, &failed).unwrap();
    let page = svc
        .history(
            &session,
            &RuntimeInspectionHistoryInput {
                before_sequence: None,
                limit: 1,
            },
        )
        .unwrap();
    assert_eq!(page.items[0].state, InspectionState::Failed);
    assert_eq!(page.next_before_sequence, Some(2));
    let _later = ticket(&svc, &session, &request());
    let done = delayed.finish(Some(report())).unwrap();
    svc.commit(&session, &done).unwrap();
    let next = svc
        .history(
            &session,
            &RuntimeInspectionHistoryInput {
                before_sequence: page.next_before_sequence,
                limit: 1,
            },
        )
        .unwrap();
    assert_eq!(next.items[0].command_id, first.command_id);
    assert_eq!(next.items[0].state, InspectionState::Completed);
    assert!(next.next_before_sequence.is_none());
    assert_eq!(svc.head().unwrap(), 3);
    assert!(svc
        .history(
            &session,
            &RuntimeInspectionHistoryInput {
                before_sequence: Some(99),
                limit: 1
            }
        )
        .is_err());
    assert!(svc
        .history(
            &session,
            &RuntimeInspectionHistoryInput {
                before_sequence: None,
                limit: 17
            }
        )
        .is_err());
    assert!(svc
        .history(
            &session,
            &RuntimeInspectionHistoryInput {
                before_sequence: None,
                limit: 0
            }
        )
        .is_err());
}

#[test]
fn modified_projection_without_original_receipt_is_rejected() {
    let (_dir, store, session) = fixture();
    let svc = RuntimeEvidenceService::new(&store);
    let req = request();
    let _t = ticket(&svc, &session, &req);
    let mut record = store
        .load_projection(&key(req.command_id))
        .unwrap()
        .unwrap()
        .value;
    record["revision"] = 2.into();
    record["state"] = "failed".into();
    record["issue"] = "probeFailed".into();
    record["completedAt"] = chrono::Utc::now().to_rfc3339().into();
    store
        .commit(&key(req.command_id), 1, "foreign-commit", &record, &[])
        .unwrap();
    assert!(svc.get(&session, &req).is_err());
    assert!(svc
        .history(
            &session,
            &RuntimeInspectionHistoryInput {
                before_sequence: None,
                limit: 16
            }
        )
        .is_err());
}

#[test]
fn head_and_slot_cannot_redirect_or_hide_committed_observations() {
    let (_dir, store, session) = fixture();
    let svc = RuntimeEvidenceService::new(&store);
    let req = request();
    let _t = ticket(&svc, &session, &req);
    let foreign = serde_json::json!({"sequence":1,"command_id":Uuid::new_v4()});
    store
        .commit(&slot(1), 1, "wrong-index", &foreign, &[])
        .unwrap();
    assert!(svc
        .history(
            &session,
            &RuntimeInspectionHistoryInput {
                before_sequence: None,
                limit: 1
            }
        )
        .is_err());
    store.commit(HEAD, 1, "wrong-head", &foreign, &[]).unwrap();
    assert!(svc.prepare(&session, &request()).is_err());
}

#[test]
fn qualifying_or_secret_bearing_reports_cannot_be_saved() {
    let (_dir, store, session) = fixture();
    let svc = RuntimeEvidenceService::new(&store);
    let mut invalid_report = report();
    invalid_report.execution_eligible = true;
    assert!(ticket(&svc, &session, &request())
        .finish(Some(invalid_report))
        .is_err());
    let req = request();
    let mut secret = report();
    secret.connection.detail = "api_key=sk-proj-1234567890abcdefghijklmnopqrstuvwxyz".into();
    let done = ticket(&svc, &session, &req).finish(Some(secret)).unwrap();
    assert!(svc.commit(&session, &done).is_err());
    assert_eq!(
        svc.get(&session, &req).unwrap().unwrap().state,
        InspectionState::Pending
    );
}

#[test]
fn concurrent_same_request_can_create_only_one_probe_ticket() {
    let (_dir, store, session) = fixture();
    let req = request();
    let tickets = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let store = &store;
                let req = &req;
                let session = &session;
                scope.spawn(move || RuntimeEvidenceService::new(store).prepare(session, req))
            })
            .collect();
        threads
            .into_iter()
            .map(|t| t.join().unwrap())
            .filter(|r| matches!(r, Ok(InspectionPreparation::Start(_))))
            .count()
    });
    assert_eq!(tickets, 1);
    let svc = RuntimeEvidenceService::new(&store);
    assert_eq!(svc.head().unwrap(), 1);
    assert!(matches!(
        svc.prepare(&session, &req).unwrap(),
        InspectionPreparation::Existing(_)
    ));
}

#[test]
fn absent_continuity_observation_preserves_original_report_bytes() {
    let original = serde_json::to_vec(&report()).unwrap();
    let fields: serde_json::Value = serde_json::from_slice(&original).unwrap();
    assert!(fields.get("continuityIsolation").is_none());
    let saved: SavedInspectionReport = serde_json::from_slice(&original).unwrap();
    assert!(saved.continuity_isolation.is_none());
    assert_eq!(serde_json::to_vec(&saved).unwrap(), original);
}
#[test]
fn host_prerequisites_follow_original_inspection_receipt_without_enabling_execution() {
    let (_dir, store, session) = fixture();
    let svc = RuntimeEvidenceService::new(&store);
    let req = request();
    let mut observed = report();
    observed.continuity_isolation =
        Some(codeswitch_providers::ordinary_isolation_host::observe_continuity_isolation_host());
    let original = serde_json::to_value(&observed).unwrap();
    let done = ticket(&svc, &session, &req).finish(Some(observed)).unwrap();
    let first = svc.commit(&session, &done).unwrap();
    let retry = svc.commit(&session, &done).unwrap();
    assert_eq!(
        serde_json::to_value(&first).unwrap(),
        serde_json::to_value(retry).unwrap()
    );
    assert!(!first.execution_eligible);
    assert_eq!(
        serde_json::to_value(first.report.unwrap()).unwrap(),
        original
    );
    let historical = svc.get(&session, &req).unwrap().unwrap();
    let host = historical.report.unwrap().continuity_isolation.unwrap();
    assert!(host
        .refusal_message()
        .contains("No message was prepared or submitted"));
}

#[test]
fn actual_inspection_originals_and_catalogue_companions_are_application_owned() {
    let (_dir, store, session) = fixture();
    let service = RuntimeEvidenceService::new(&store);
    let req = request();
    let completion = ticket(&service, &session, &req)
        .finish(Some(report()))
        .unwrap();
    let first = service.commit(&session, &completion).unwrap();
    let owner = InventoryOwnership {
        application: true,
        projects: vec![],
    };
    for revision in [1, 2] {
        let original = command(req.command_id, revision);
        let proof = store
            .authenticated_command_projection(&key(req.command_id), &original)
            .unwrap()
            .unwrap();
        assert_eq!(proof.ownership, owner);
        assert_eq!(proof.result.revision, revision);
        let evidence = store
            .load_command_evidence(&key(req.command_id), &original)
            .unwrap()
            .unwrap();
        assert_eq!(evidence.events.len(), 1);
        assert_eq!(
            store.event_ownership(evidence.events[0].sequence).unwrap(),
            Some(owner.clone())
        );
    }
    let gate = store.dispatch_guard().unwrap();
    for companion in [HEAD.to_owned(), slot(first.sequence)] {
        let proof = store
            .authenticated_projection_from_original_primary(
                &gate,
                &key(req.command_id),
                &command(req.command_id, 1),
                &companion,
            )
            .unwrap();
        assert_eq!(proof.ownership(), &owner);
        let original = store
            .authenticated_command_projection(&key(req.command_id), &command(req.command_id, 1))
            .unwrap()
            .unwrap();
        assert_eq!(proof.original().projection, original.projection);
        assert_eq!(proof.original().result, original.result);
        assert_eq!(proof.original().ownership, original.ownership);
    }
    drop(gate);
    let before = store
        .load_command_evidence(&key(req.command_id), &command(req.command_id, 2))
        .unwrap();
    assert_eq!(
        value(&service.commit(&session, &completion).unwrap()).unwrap(),
        value(&first).unwrap()
    );
    assert_eq!(
        store
            .load_command_evidence(&key(req.command_id), &command(req.command_id, 2))
            .unwrap(),
        before
    );
}

#[test]
fn legacy_inspection_originals_remain_unowned_during_exact_result_recovery() {
    let (_dir, store, session) = fixture();
    let service = RuntimeEvidenceService::new(&store);
    let req = request();
    let record = RuntimeInspectionRecord {
        command_id: req.command_id,
        sequence: 1,
        revision: 1,
        core_instance: session.instance(),
        core_generation: session.generation(),
        started_at: chrono::Utc::now().to_rfc3339(),
        completed_at: None,
        state: InspectionState::Pending,
        report: None,
        issue: None,
        sources: vec![],
        execution_eligible: false,
    };
    let index = value(&Head {
        sequence: 1,
        command_id: req.command_id,
    })
    .unwrap();
    store
        .commit_with_updates(
            &key(req.command_id),
            0,
            &command(req.command_id, 1),
            &value(&record).unwrap(),
            &[event(&record).unwrap()],
            &[
                ProjectionUpdate {
                    key: HEAD.into(),
                    expected_revision: 0,
                    value: index.clone(),
                },
                ProjectionUpdate {
                    key: slot(1),
                    expected_revision: 0,
                    value: index,
                },
            ],
            &[service.current(&session).unwrap()],
        )
        .unwrap();
    let completion = InspectionTicket { record }.finish(Some(report())).unwrap();
    store
        .commit_guarded(
            &key(req.command_id),
            1,
            &command(req.command_id, 2),
            &value(&completion.record).unwrap(),
            &[event(&completion.record).unwrap()],
            &[service.current(&session).unwrap()],
        )
        .unwrap();
    let originals: Vec<_> = [1, 2]
        .into_iter()
        .map(|revision| {
            store
                .load_command_evidence(&key(req.command_id), &command(req.command_id, revision))
                .unwrap()
                .unwrap()
        })
        .collect();
    assert!(matches!(
        service.prepare(&session, &req).unwrap(),
        InspectionPreparation::Existing(_)
    ));
    let recovered = service.commit(&session, &completion).unwrap();
    assert_eq!(recovered.state, InspectionState::Completed);
    assert!(!recovered.execution_eligible);
    assert_eq!(recovered.sources.len(), 2);
    for (revision, original) in [1, 2].into_iter().zip(originals) {
        assert_eq!(
            store
                .load_command_evidence(&key(req.command_id), &command(req.command_id, revision))
                .unwrap()
                .unwrap(),
            original
        );
        assert!(matches!(
            store.authenticated_command_projection(
                &key(req.command_id),
                &command(req.command_id, revision)
            ),
            Err(codeswitch_storage::Error::IntegrityFailed)
        ));
    }
    assert!(matches!(
        store.projection_revision_with_ownership(HEAD),
        Err(codeswitch_storage::Error::IntegrityFailed)
    ));
    assert_eq!(service.head().unwrap(), 1);
}
