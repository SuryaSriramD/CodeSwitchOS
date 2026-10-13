//! Synthetic qualification only; actual original Send, encrypted Store and
//! local protocol fixture. These tests create no production qualification.
use super::*;

fn pending() -> Fixture {
    Fixture::with_provider_consent(
        ChargeExposure::Unknown,
        "",
        "Exact consent fixture prompt",
        ProviderKind::Codex,
        false,
    )
}
fn preview(f: &Fixture) -> ConversationProfileAuthorizationView {
    f.service
        .ordinary_history_startup_profile_authorization(&f.session, &f.owner)
        .unwrap()
        .unwrap()
}
fn commands(f: &Fixture) -> usize {
    let page = f
        .service
        .store
        .command_ids_page(crate::admission::KEY, None, None, 128)
        .unwrap();
    assert!(!page.has_more);
    page.entries.len()
}

#[test]
fn consent_is_retained_before_startup_and_preserves_limits_and_separate_usage() {
    let mut f = pending();
    let view = preview(&f);
    let before = AdmissionService::new(&f.service.store).snapshot().unwrap();
    let request = f.owner.startup.as_ref().unwrap().prepared.request.clone();
    let count = commands(&f);
    for _ in 0..3 {
        assert_eq!(
            f.advance().unwrap(),
            OrdinaryStartupProgress::ProfileAuthorizationRequired
        );
        assert_eq!(preview(&f).id, view.id);
        assert!(f.owner.startup.as_ref().unwrap().process.is_none());
        assert_eq!(f.owner.journal_revision, 4);
        assert!(f.owner.startup_binding.is_none());
        assert_eq!(commands(&f), count);
    }
    assert!(f
        .service
        .authorize_ordinary_history_startup_profile(&f.session, &mut f.owner, Uuid::new_v4())
        .is_err());
    assert_eq!(commands(&f), count);
    f.service
        .authorize_ordinary_history_startup_profile(&f.session, &mut f.owner, view.id)
        .unwrap();
    let after = AdmissionService::new(&f.service.store).snapshot().unwrap();
    let old = &before.policies[&view.project_id];
    let new = &after.policies[&view.project_id];
    assert_eq!(new.max_active_attempts, old.max_active_attempts);
    assert_eq!(new.max_total_attempts, old.max_total_attempts);
    assert_eq!(new.allow_unattended, old.allow_unattended);
    assert_eq!(new.allowed_profiles, [view.policy_profile_id].into());
    assert_eq!(new.revision, old.revision + 1);
    assert_eq!(
        serde_json::to_value(&after.account_limits).unwrap(),
        serde_json::to_value(&before.account_limits).unwrap()
    );
    assert!(after.attempts.is_empty() && after.acknowledgments.is_empty());
    let startup = f.owner.startup.as_ref().unwrap();
    let mut expected = request;
    expected.profile_id = startup.prepared.profile.profile_id();
    assert_eq!(
        serde_json::to_value(&startup.prepared.request).unwrap(),
        serde_json::to_value(expected).unwrap()
    );
    assert!(startup.process.is_none() && startup.transmission.is_none() && startup.usage.is_none());
    assert_eq!(commands(&f), count + 1);
    f.service
        .authorize_ordinary_history_startup_profile(&f.session, &mut f.owner, view.id)
        .unwrap();
    assert_eq!(commands(&f), count + 1);
    f.ready();
    assert_eq!(
        f.admit().unwrap(),
        OrdinaryStartupProgress::UsageApprovalRequired
    );
    assert!(f
        .owner
        .startup
        .as_ref()
        .unwrap()
        .prepared
        .request
        .acknowledgment_id
        .is_none());
    f.owner.control.request_stop();
}
#[test]
fn lost_consent_commit_reply_recovers_same_original_but_disconnect_never_rebinds() {
    for disconnected in [false, true] {
        let mut f = pending();
        let view = preview(&f);
        let count = commands(&f);
        let startup = f.owner.startup.as_ref().unwrap();
        let consent = startup.prepared.profile_consent.as_ref().unwrap();
        let replacement = f
            .service
            .authorize_conversation_profile(
                &f.session,
                &original_owners(&f.owner).unwrap(),
                &consent.original_request,
                &consent.challenge,
            )
            .unwrap();
        assert_eq!(commands(&f), count + 1);
        assert_ne!(startup.prepared.profile.profile_id(), replacement);
        if disconnected {
            f.disconnect();
        }
        let after_commit = commands(&f);
        let result =
            f.service
                .authorize_ordinary_history_startup_profile(&f.session, &mut f.owner, view.id);
        assert_eq!(result.is_ok(), !disconnected);
        assert_eq!(commands(&f), after_commit);
        assert_eq!(f.owner.journal_revision, 4);
        assert!(f.owner.startup.as_ref().unwrap().process.is_none());
        if disconnected {
            assert_ne!(
                f.owner
                    .startup
                    .as_ref()
                    .unwrap()
                    .prepared
                    .profile
                    .profile_id(),
                replacement
            );
            assert!(f.advance().is_err());
        } else {
            assert_eq!(
                f.owner
                    .startup
                    .as_ref()
                    .unwrap()
                    .prepared
                    .profile
                    .profile_id(),
                replacement
            );
        }
        f.owner.control.request_stop();
    }
}
#[test]
fn stopped_original_and_changed_finite_policy_refuse_consent_without_startup() {
    for stop in [true, false] {
        let mut f = pending();
        let view = preview(&f);
        if stop {
            f.owner.control.request_stop();
        } else {
            let admission = AdmissionService::new(&f.service.store);
            let snapshot = admission.snapshot().unwrap();
            let mut policy = snapshot.policies[&view.project_id].clone();
            policy.max_total_attempts += 1;
            policy.revision += 1;
            admission
                .update_setting(
                    &f.session,
                    &Uuid::new_v4().to_string(),
                    snapshot.revision,
                    &Actor::User,
                    AdmissionSetting::SetProjectPolicy(policy),
                )
                .unwrap();
        }
        let count = commands(&f);
        assert!(f
            .service
            .authorize_ordinary_history_startup_profile(&f.session, &mut f.owner, view.id)
            .is_err());
        assert_eq!(commands(&f), count);
        assert!(f.advance().is_err());
        assert_eq!(f.owner.journal_revision, 4);
        assert!(f.owner.startup.as_ref().unwrap().process.is_none());
        assert!(AdmissionService::new(&f.service.store)
            .snapshot()
            .unwrap()
            .attempts
            .is_empty());
        f.owner.control.request_stop();
    }
}
