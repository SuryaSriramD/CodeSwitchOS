//! Joined archive/evaluation reads only. The fixture publishes real archive
//! records, but its activation callback and seeded learning ledger are synthetic.
//! A grant reconstructed by the production getter is intentionally not admission.
use super::super::store_fixture::Fixture;
use super::*;
use serde_json::json;
use std::path::Path;

fn operation(status: &Status) -> Value {
    serde_json::to_value(status).unwrap()["viewState"].clone()
}
#[test]
fn exact_terminal_original_is_observation_only_and_does_not_open_a_legacy_service() {
    let f = Fixture::new();
    let (grant, _) = f.historical_evaluation(|_| {});
    let known = f.identity.conversation_id.to_string();
    let expected_turn = f.identity.turn_id.to_string();
    let (backend, files) = f.into_backend();
    let runtime = async_questions::test_runtime(&backend, files.path());
    let broker = DirectChatBroker::default();
    let observation = broker.inspect_evaluation(&runtime, &grant).unwrap();
    assert_eq!(observation.conversation_id(), Some(known.as_str()));
    assert_eq!(observation.recovery_reason(), Some(READ_ONLY));
    let super::super::super::evaluation::EvaluationInspection::Archived(archived) = &observation
    else {
        panic!("archive became legacy")
    };
    assert_eq!(
        archived.status.conversation.as_ref().unwrap().turns[0].id,
        expected_turn
    );
    assert_eq!(operation(&archived.status)["active"]["state"], "held");
    assert!(!archived.status.signed_in && !archived.status.runtime_available);
    assert!(observation.into_legacy_status().is_none());
    assert!(broker.service.lock().unwrap().is_none());
    assert!(broker.lifecycle.runs.lock().unwrap().is_empty());
}
#[test]
fn missing_original_body_keeps_exact_locator_and_held_identity_without_legacy_fallback() {
    let f = Fixture::new();
    let (grant, _) = f.historical_evaluation(|_| {});
    f.retain_legacy_fallback(false);
    f.remove_original_body();
    let observed = read(&f.chat.backend, &grant).unwrap();
    assert_eq!(
        observed.conversation_id(),
        Some(f.identity.conversation_id.to_string().as_str())
    );
    assert_eq!(observed.recovery_reason(), RECOVERY);
    assert!(observed.status.conversation.is_none());
    let value = operation(&observed.status);
    assert_eq!(value["active"]["state"], "held");
    assert_eq!(
        value["active"]["request"]["commandId"],
        f.identity.request_id.to_string()
    );
    assert_eq!(value["requested"]["state"], "recoveryRequired");
    assert!(f.chat.inner.lock().unwrap().active.is_empty());
}
#[test]
fn missing_active_and_latest_discovery_is_not_an_empty_or_missing_evaluation() {
    let f = Fixture::new();
    let (grant, _) = f.historical_evaluation(|_| {});
    f.remove_active_and_latest_discovery();
    let observed = read(&f.chat.backend, &grant).unwrap();
    assert_eq!(
        observed.conversation_id(),
        Some(f.identity.conversation_id.to_string().as_str())
    );
    assert_eq!(
        operation(&observed.status)["active"]["state"],
        "recoveryRequired"
    );
    assert_eq!(
        operation(&observed.status)["requested"]["state"],
        "available"
    );
    assert!(observed.status.conversation.is_none());
}
#[test]
fn reconstructed_grant_neither_marks_missing_body_unavailable_nor_captures_terminal_body() {
    for missing_body in [false, true] {
        let f = Fixture::new();
        let (_grant, view) = f.historical_evaluation(|_| {});
        if missing_body {
            f.remove_original_body();
        }
        let before = f.evaluation_ledger();
        let runtime = async_questions::test_runtime(&f.chat.backend, Path::new("/tmp"));
        let broker = DirectChatBroker::default();
        let displayed =
            crate::learning_evaluation::inspect_archive_for_test(&runtime, &broker, &view).unwrap();
        assert_eq!(f.evaluation_ledger(), before);
        assert_eq!(displayed[0].arms[0].phase, "running");
        assert_eq!(
            displayed[0].arms[0].conversation_id,
            Some(f.identity.conversation_id.to_string())
        );
        assert!(displayed[0].arms[0].output.is_empty());
        assert!(broker.service.lock().unwrap().is_none());
        assert!(broker.lifecycle.runs.lock().unwrap().is_empty());
    }
}
#[test]
fn wrong_run_copy_provider_or_immutable_input_remains_recovery_with_owner_retained() {
    for mismatch in 0..4 {
        let f = Fixture::new();
        let (grant, _) = f.historical_evaluation(|view| match mismatch {
            0 => view["arms"][0]["runId"] = json!(Uuid::new_v4()),
            1 => view["arms"][0]["workingCopy"]["workingCopyId"] = json!("another-copy"),
            2 => view["provider"] = json!("claude"),
            _ => view["objective"] = json!("Changed original input"),
        });
        let observed = read(&f.chat.backend, &grant).unwrap();
        assert_eq!(observed.recovery_reason(), RECOVERY);
        assert!(observed.status.conversation.is_none());
        assert_eq!(operation(&observed.status)["active"]["state"], "held");
    }
}
#[test]
fn first_identity_and_full_ordinal_counter_are_required_even_for_one_visible_turn() {
    let f = Fixture::new();
    let (grant, _) = f.historical_evaluation(|_| {});
    for mismatch in 0..3 {
        let ArchiveRecordRead::Present(mut view) = f
            .chat
            .backend
            .service
            .ordinary_history_original_view(
                &f.chat.backend.session,
                &f.chat.backend.blobs,
                f.identity.project_id,
                f.identity.conversation_id,
                f.identity.request_id,
            )
            .unwrap()
        else {
            panic!("exact fixture missing")
        };
        match mismatch {
            0 => view.conversation.record.last_turn_ordinal = 2,
            1 => {
                view.conversation
                    .record
                    .first_turn
                    .as_mut()
                    .unwrap()
                    .request_id = Uuid::new_v4()
            }
            _ => view.conversation.record.first_turn = None,
        }
        assert!(exact_original(&view, &f.identity, &grant).is_err());
    }
}
#[test]
fn unused_historical_request_is_recovery_only_and_access_revocation_still_refuses() {
    let f = Fixture::new();
    let (grant, _) =
        f.historical_evaluation(|view| view["arms"][0]["commandId"] = json!(Uuid::new_v4()));
    let observed = read(&f.chat.backend, &grant).unwrap();
    assert!(observed.conversation_id().is_none());
    assert_eq!(observed.recovery_reason(), RECOVERY);
    for revoke_core in [false, true] {
        let f = Fixture::new();
        let (grant, _) = f.historical_evaluation(|_| {});
        if revoke_core {
            let _ = f.chat.backend.service.begin_execution_lifecycle().unwrap();
        } else {
            f.revoke_lifecycle();
        }
        assert!(read(&f.chat.backend, &grant).is_err());
    }
}

#[test]
fn altered_requested_settings_delegation_copy_and_prompt_cannot_match_original_evaluation() {
    let f = Fixture::new();
    let (grant, _) = f.historical_evaluation(|_| {});
    for mismatch in 0..4 {
        let ArchiveRecordRead::Present(mut view) = f
            .chat
            .backend
            .service
            .ordinary_history_original_view(
                &f.chat.backend.session,
                &f.chat.backend.blobs,
                f.identity.project_id,
                f.identity.conversation_id,
                f.identity.request_id,
            )
            .unwrap()
        else {
            panic!("exact fixture missing")
        };
        let ExactRequestRead::Present { turn, body, .. } = &mut view.original else {
            panic!("exact original missing")
        };
        let mut value: Value = serde_json::from_slice(body).unwrap();
        match mismatch {
            0 => value["requestedSettings"]["model"] = json!("different-model"),
            1 => value["parallelEnabled"] = json!(true),
            2 => value["workingCopyId"] = json!("another-copy"),
            _ => value["prompt"] = json!("different input"),
        }
        *body = bytes(&value).unwrap();
        turn.body.size = body.len() as u64;
        turn.body.hash = format!("{:x}", Sha256::digest(body));
        assert!(exact_original(&view, &f.identity, &grant).is_err());
    }
}

#[test]
fn redacted_or_retained_input_never_becomes_an_evaluation_receipt() {
    use codeswitch_storage::ordinary_archive::{RedactionReason, RedactionTombstone};
    let f = Fixture::new();
    let (grant, _) = f.historical_evaluation(|_| {});
    for redacted in [false, true] {
        let ArchiveRecordRead::Present(mut view) = f
            .chat
            .backend
            .service
            .ordinary_history_original_view(
                &f.chat.backend.session,
                &f.chat.backend.blobs,
                f.identity.project_id,
                f.identity.conversation_id,
                f.identity.request_id,
            )
            .unwrap()
        else {
            panic!("exact fixture missing")
        };
        let ExactRequestRead::Present { request, .. } = &mut view.original else {
            panic!("exact original missing")
        };
        if redacted {
            view.original = ExactRequestRead::Redacted {
                request: request.clone(),
                tombstone: RedactionTombstone {
                    format: 1,
                    identity: f.identity.clone(),
                    lifecycle_generation: 1,
                    lifecycle_revision: 1,
                    lifecycle_command_id: Uuid::new_v4().to_string(),
                    reason: RedactionReason::ProjectDeletion,
                },
            };
        } else {
            request.provenance = RequestProvenance::RetainedInput {
                manifest_digest: "a".repeat(64),
                stage_revision: 1,
                source_digest: "b".repeat(64),
            };
        }
        assert!(exact_original(&view, &f.identity, &grant).is_err());
    }
}
