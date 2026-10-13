use super::*;
use crate::direct_chat::preparation::{
    PrepareRequest, PreparedIntents, PreparedMessage, SubmitRequest,
};

fn prepare(f: &Fixture, registry: &Mutex<PreparedIntents>) -> PreparedMessage {
    f.service
        .prepare_message(
            registry,
            PrepareRequest {
                project_id: f.project.clone(),
                conversation_id: None,
                prompt: "One original message".into(),
                provider: ChatProvider::Codex,
                parallel_enabled: false,
                working_copy_id: None,
                selected_skill: None,
                recall: None,
                settings: None,
            },
        )
        .unwrap()
}
fn submission(prepared: &PreparedMessage) -> SubmitRequest {
    SubmitRequest {
        intent_id: prepared.intent_id.clone(),
        input: prepared.input.clone(),
    }
}

#[test]
fn preparation_and_unknown_submission_do_not_inspect_runtime_or_create_work() {
    let f = Fixture::new("success");
    let registry = Mutex::new(PreparedIntents::default());
    let prepared = prepare(&f, &registry);
    assert!(f.service.inner.lock().unwrap().inspected.is_empty());
    let restarted = Mutex::new(PreparedIntents::default());
    assert!(f
        .service
        .submit_prepared_message(&restarted, submission(&prepared))
        .is_err());
    assert!(f.service.inner.lock().unwrap().inspected.is_empty());
    assert!(f
        .service
        .inner
        .lock()
        .unwrap()
        .journal
        .conversations
        .is_empty());
    assert!(!f.root.join("calls").exists());
    assert!(!f.service.backend.workspace_root.exists());
}

#[test]
fn lost_successful_reply_recovers_original_without_another_inference() {
    let f = Fixture::with_provider_current("success");
    let registry = Mutex::new(PreparedIntents::default());
    let prepared = prepare(&f, &registry);
    let original = f
        .service
        .submit_prepared_message(&registry, submission(&prepared))
        .unwrap()
        .conversation
        .unwrap();
    f.wait(&original.id);
    for registry in [&registry, &Mutex::new(PreparedIntents::default())] {
        let recovered = f
            .service
            .submit_prepared_message(registry, submission(&prepared))
            .unwrap();
        assert!(recovered.submission_refusal.is_none());
        let conversation = recovered.conversation.unwrap();
        assert_eq!(conversation.id, original.id);
        assert_eq!(conversation.turns.len(), 1);
        assert_eq!(conversation.turns[0].command_id, prepared.input.command_id);
    }
    assert_eq!(fs::read_to_string(f.root.join("calls")).unwrap(), "x");
}

#[test]
fn live_signed_out_refusal_is_bound_and_its_consumed_handle_cannot_restart() {
    let f = Fixture::with_provider_current("signedout");
    let registry = Mutex::new(PreparedIntents::default());
    let prepared = prepare(&f, &registry);
    let refused = f
        .service
        .submit_prepared_message(&registry, submission(&prepared))
        .unwrap();
    let receipt = refused.submission_refusal.unwrap();
    assert_eq!(receipt.project_id, f.project);
    assert_eq!(receipt.command_id, prepared.input.command_id);
    assert_eq!(receipt.intent_id, prepared.intent_id);
    assert!(refused.error.is_some());
    assert!(f
        .service
        .submit_prepared_message(&registry, submission(&prepared))
        .is_err());
    assert!(!f.root.join("calls").exists());
}

#[test]
fn persistence_failure_after_writer_reservation_is_never_live_non_admission() {
    let f = Fixture::with_provider_current("success");
    let registry = Mutex::new(PreparedIntents::default());
    let prepared = prepare(&f, &registry);
    f.service
        .fail_evidence_retention
        .store(true, Ordering::SeqCst);
    assert!(f
        .service
        .submit_prepared_message(&registry, submission(&prepared))
        .is_err());
    assert!(!f.root.join("calls").exists());
    assert!(f.service.inner.lock().unwrap().storage_failed);
    let recovered = f
        .service
        .submit_prepared_message(&registry, submission(&prepared))
        .unwrap();
    assert!(recovered.submission_refusal.is_none());
    assert!(recovered.error.is_some());
    assert_eq!(
        recovered.conversation.unwrap().turns[0].command_id,
        prepared.input.command_id
    );
    assert!(!f.root.join("calls").exists());
}
