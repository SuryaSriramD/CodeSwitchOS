use super::*;
fn view() -> SupervisorTurnView {
    let id = Uuid::new_v4();
    SupervisorTurnView {
        request: supervisor_request::SupervisorRequestView {
            request_id: id,
            project_id: Uuid::new_v4(),
            team_id: Uuid::new_v4(),
            supervisor_id: Uuid::new_v4(),
            run_id: Uuid::new_v4(),
            action_id: Uuid::new_v4(),
            dispatch_id: Uuid::new_v4(),
            runner_instance: Uuid::new_v4(),
            run_generation: 1,
            profile_id: Uuid::new_v4(),
            purpose: supervisor_request::SupervisorPurpose::Planning {
                expected_objective_revision: 1,
                expected_draft_revision: 0,
            },
            context_hash: "a".repeat(64),
            execution_available: false,
        },
        phase: SupervisorTurnPhase::WaitingConfirmation,
        review_digest: "b".repeat(64),
        frame_digest: "c".repeat(64),
        input_preview: "Explicit User objective".into(),
        input_bytes: 23,
        input_redacted: false,
        charge_exposure: ChargeExposure::Unknown,
        expires_at_ms: now() + 60000,
        live: true,
        stop_requested: false,
        confirm_available: true,
        confirmation: None,
        confirmation_acknowledged: false,
        error: None,
        persistence_pending: false,
        quiescence_verified: false,
    }
}
fn confirmation(v: &SupervisorTurnView) -> SupervisorConfirmationInput {
    SupervisorConfirmationInput {
        request_id: v.request.request_id,
        command_id: "exact-user-confirmation".into(),
        review_digest: v.review_digest.clone(),
        acknowledge_charge_exposure: true,
    }
}
#[test]
fn user_stop_before_queued_confirmation_is_permanent() {
    let registry = SupervisorTurnRegistry::default();
    let v = view();
    let stop = Arc::new(AtomicBool::new(false));
    registry.publish(v.clone(), stop.clone()).unwrap();
    registry.stop(v.request.request_id).unwrap();
    assert!(stop.load(Ordering::Acquire));
    assert!(registry.confirm(confirmation(&v)).is_err());
    assert!(!registry.views().unwrap()[0].confirm_available);
}
#[test]
fn exact_confirmation_is_deduplicated_and_changed_duplicate_is_rejected() {
    let registry = SupervisorTurnRegistry::default();
    let v = view();
    registry
        .publish(v.clone(), Arc::new(AtomicBool::new(false)))
        .unwrap();
    let input = confirmation(&v);
    let confirming = registry.confirm(input.clone()).unwrap();
    registry.confirm(input.clone()).unwrap();
    assert_eq!(
        registry.take(v.request.request_id).unwrap(),
        Some(input.clone())
    );
    assert!(registry.take(v.request.request_id).unwrap().is_none());
    let mut changed = input.clone();
    changed.review_digest = "d".repeat(64);
    assert!(registry.confirm(changed).is_err());
    let stopped = registry.stop(v.request.request_id).unwrap();
    assert_eq!(stopped.phase, SupervisorTurnPhase::ReconciliationRequired);
    assert!(stopped.stop_requested && !stopped.confirm_available);
    if let Some(prefix) = std::env::var_os("CODESWITCH_SUPERVISOR_UI_WIRE") {
        let mut path = prefix;
        path.push(".registry.json");
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        serde_json::to_writer(file, &serde_json::json!({
            "synthetic":true,"provenance":"private-registry-fixture-no-native-owner",
            "turnWaiting":v,"confirmationInput":input,"turnConfirming":confirming,"turnAfterStop":stopped
        })).unwrap();
    }
}
#[test]
fn unknown_charge_and_expired_reviews_never_queue() {
    for expired in [false, true] {
        let registry = SupervisorTurnRegistry::default();
        let mut v = view();
        if expired {
            v.expires_at_ms = now() - 1;
        }
        registry
            .publish(v.clone(), Arc::new(AtomicBool::new(false)))
            .unwrap();
        let mut input = confirmation(&v);
        input.acknowledge_charge_exposure = expired;
        assert!(registry.confirm(input).is_err());
        assert!(registry.take(v.request.request_id).unwrap().is_none());
    }
}
#[test]
fn shutdown_reaches_original_token_and_history_does_not_restore_owner() {
    let registry = SupervisorTurnRegistry::default();
    let v = view();
    let stop = Arc::new(AtomicBool::new(false));
    registry.publish(v.clone(), stop.clone()).unwrap();
    let saved = serde_json::to_string(&registry.views().unwrap()).unwrap();
    registry.shutdown();
    assert!(stop.load(Ordering::Acquire));
    let history: Vec<SupervisorTurnView> = serde_json::from_str(&saved).unwrap();
    let fresh = SupervisorTurnRegistry::default();
    assert!(fresh.confirm(confirmation(&history[0])).is_err());
}
#[test]
fn unresolved_registry_entries_are_not_evicted() {
    let registry = SupervisorTurnRegistry::default();
    for _ in 0..64 {
        registry
            .publish(view(), Arc::new(AtomicBool::new(false)))
            .unwrap();
    }
    assert!(registry
        .publish(view(), Arc::new(AtomicBool::new(false)))
        .is_err());
    assert_eq!(registry.views().unwrap().len(), 64);
}

#[test]
fn fixed_review_and_confirmation_originals_keep_exact_project_ownership() {
    let dir = tempfile::tempdir().unwrap();
    let store = codeswitch_storage::Store::open(dir.path().join("metadata.db"), &[61; 32]).unwrap();
    let view = view();
    let request = view.request.request_id;
    // These are fixed metadata writers. No registry owner, acknowledgment or
    // provider submission is constructed by retaining these records.
    let confirmation_value = serde_json::to_value(confirmation(&view)).unwrap();
    assert!(!persist_review(&store, &view).unwrap().duplicate);
    assert!(persist_review(&store, &view).unwrap().duplicate);
    assert!(
        !persist_confirmation(
            &store,
            request,
            view.request.project_id,
            &confirmation_value
        )
        .unwrap()
        .duplicate
    );
    assert!(
        persist_confirmation(
            &store,
            request,
            view.request.project_id,
            &confirmation_value
        )
        .unwrap()
        .duplicate
    );
    let owner =
        codeswitch_storage::InventoryOwnership::project(view.request.project_id.to_string());
    for stage in ["review", "confirmation"] {
        let key = format!("supervisor.native.{stage}.v1.{request}");
        let command = child(request, stage);
        let proof = store
            .authenticated_command_projection(&key, &command)
            .unwrap()
            .unwrap();
        assert_eq!(proof.ownership, owner);
        let original = store
            .load_command_evidence(&key, &command)
            .unwrap()
            .unwrap();
        assert_eq!(original.events.len(), 1);
        assert_eq!(
            store.event_ownership(original.events[0].sequence).unwrap(),
            Some(owner.clone())
        );
    }
    assert!(SupervisorTurnRegistry::default()
        .confirm(confirmation(&view))
        .is_err());
}
