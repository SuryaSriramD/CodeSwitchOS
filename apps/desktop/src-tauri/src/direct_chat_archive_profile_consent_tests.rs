//! Actual original Send custody refuses renderer-shaped metadata in the absence
//! of the sealed qualified startup. This fixture never constructs a runtime grant.
use super::super::tests::{count, retained};
use super::*;
use crate::direct_chat::archive_codec::store_fixture::Fixture;

#[test]
fn copied_preview_and_answer_cannot_replace_genuine_original_startup() {
    let fixture = Fixture::with_provider_current();
    let project = fixture.identity.project_id;
    let (chat, directory) = fixture.into_cached();
    let (key, _) = retained(&chat, project);
    let before = count(directory.path());
    let mut pending = chat.pending_publications.lock().unwrap();
    pending.retain_worker(key, None).unwrap();
    assert!(pending.advance_profile_consent(key).is_err());
    assert!(pending.observe_profile_consent(key).unwrap().is_none());
    let worker = pending.workers.get_mut(&key).unwrap();
    let identity = worker.identity.clone();
    let challenge = Uuid::new_v4();
    worker.profile_consent = Some(RetainedConsent {
        preview: ConversationProfileAuthorizationView {
            id: challenge,
            project_id: project,
            project_name: "Unqualified preview".into(),
            working_copy_id: "original".into(),
            provider: codeswitch_providers::ProviderKind::Codex,
            account_label: None,
            account_fingerprint: "a".repeat(64),
            runtime_version: "fixture".into(),
            runtime_sha256: "b".repeat(64),
            policy_profile_id: Uuid::new_v4(),
            policy_revision: 1,
            project_limits:
                codeswitch_orchestrator::admission::conversation::ConversationAttemptLimits {
                    max_active_attempts: 1,
                    max_total_attempts: 2,
                },
            account_limits:
                codeswitch_orchestrator::admission::conversation::ConversationAttemptLimits {
                    max_active_attempts: 1,
                    max_total_attempts: 3,
                },
            allow_unattended: false,
        },
        response: None,
        state: ConsentState::Pending,
    });
    let request = ReplyRequest {
        project_id: project.to_string(),
        conversation_id: identity.conversation_id.to_string(),
        turn_id: identity.turn_id.to_string(),
        request_id: challenge.to_string(),
        command_id: Uuid::new_v4().to_string(),
        response: RequestReply::Approval {
            decision: provider::ApprovalDecision::ApproveOnce,
        },
    };
    assert!(pending.queue_profile_consent(&request).is_err());
    let worker = pending.workers.get(&key).unwrap();
    assert!(worker.profile_consent.as_ref().unwrap().response.is_none());
    assert!(worker.join.is_none() && !worker.joined && worker.launch.is_none());
    let control = worker.control.clone();
    // Cancellation still reaches the original while positive metadata custody
    // is held. Neither this signal nor repeated response creates a new owner.
    control.request_stop();
    assert!(pending.queue_profile_consent(&request).is_err());
    assert_eq!(pending.workers.len(), 1);
    assert_eq!(pending.originals.entries.len(), 1);
    assert_eq!(
        pending.send_owner(key).unwrap().disposition(),
        SendPhase::Prepared
    );
    assert_eq!(count(directory.path()), before);
}
