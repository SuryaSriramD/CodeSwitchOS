use super::*;
use crate::supervisor_instructions::tests::Fixture;

#[test]
fn empty_profile_policy_denies_even_a_prepared_current_run_and_replays_exactly() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let before = f.admission().snapshot().unwrap();
    let mut policy = before.policies[&f.project].clone();
    policy.revision += 1;
    policy.allowed_profiles.clear();
    let command = Uuid::new_v4().to_string();
    let saved = f
        .admission()
        .update_setting(
            &f.session,
            &command,
            before.revision,
            &crate::Actor::User,
            AdmissionSetting::SetProjectPolicy(policy.clone()),
        )
        .unwrap();
    assert!(saved.policies[&f.project].allowed_profiles.is_empty());
    assert_eq!(
        saved.policies[&f.project].max_active_attempts,
        policy.max_active_attempts
    );
    assert_eq!(
        saved.policies[&f.project].max_total_attempts,
        policy.max_total_attempts
    );
    assert_eq!(
        saved.policies[&f.project].allow_unattended,
        policy.allow_unattended
    );
    let prepared = f.supervisor();
    let request = f.request(&prepared);
    let frame = f.frame(&prepared, &request);
    assert!(matches!(
        f.admission().admit(&f.session, &request, &frame),
        Err(Error::Permission(message)) if message == "Current project policy does not authorize this attempt"
    ));
    f.assert_not_admitted(&prepared, &request);
    let repeated = f
        .admission()
        .update_setting(
            &f.session,
            &command,
            before.revision,
            &crate::Actor::User,
            AdmissionSetting::SetProjectPolicy(policy),
        )
        .unwrap();
    assert_eq!(
        serde_json::to_value(&saved).unwrap(),
        serde_json::to_value(&repeated).unwrap()
    );
    assert!(f.admission().snapshot().unwrap().attempts.is_empty());
}

#[test]
fn empty_profile_policy_keeps_identity_generation_user_and_finite_limit_checks() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let before = f.admission().snapshot().unwrap();
    let mut valid = before.policies[&f.project].clone();
    valid.revision += 1;
    valid.allowed_profiles.clear();
    assert!(f
        .admission()
        .update_setting(
            &f.session,
            &Uuid::new_v4().to_string(),
            before.revision,
            &crate::Actor::Simulator,
            AdmissionSetting::SetProjectPolicy(valid.clone())
        )
        .is_err());
    for mutation in 0..9 {
        let mut policy = valid.clone();
        match mutation {
            0 => policy.project_id = Uuid::nil(),
            1 => policy.revision -= 1,
            2 => policy.max_active_attempts = 0,
            3 => policy.max_total_attempts = 0,
            4 => policy.max_active_attempts = 65,
            5 => policy.max_total_attempts = 1_000_001,
            6 => policy.allowed_profiles = [Uuid::nil()].into(),
            7 => policy.allowed_profiles = (0..65).map(|_| Uuid::new_v4()).collect(),
            8 => policy.max_total_attempts = 1,
            _ => unreachable!(),
        }
        assert!(f
            .admission()
            .update_setting(
                &f.session,
                &Uuid::new_v4().to_string(),
                before.revision,
                &crate::Actor::User,
                AdmissionSetting::SetProjectPolicy(policy)
            )
            .is_err());
        assert_eq!(
            serde_json::to_value(f.admission().snapshot().unwrap()).unwrap(),
            serde_json::to_value(&before).unwrap()
        );
    }
}
