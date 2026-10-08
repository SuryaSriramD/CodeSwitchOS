use super::*;

#[test]
fn original_scope_cannot_begin_twice_or_erase_first_attempt() {
    let owner = NativeActivity::new();
    let mut ticket = owner.admit(Family::Startup, Uuid::new_v4()).unwrap();
    ticket.begin().unwrap();
    let collection = owner.collect().unwrap();
    let original = collection.observe().unwrap();
    assert!(ticket.begin().is_err());
    collection.revalidate(&original).unwrap();
    assert!(original.entries()[0].attempted);
    drop(ticket);
    assert_eq!(
        collection.observe().unwrap().entries()[0].state,
        State::LostRecoveryRequired
    );
}

#[test]
fn resource_families_cannot_begin_from_unbound_ids() {
    for family in [
        Family::Recovery,
        Family::Inbox,
        Family::Worker,
        Family::Supervisor,
    ] {
        let owner = NativeActivity::new();
        let mut ticket = owner.admit(family, Uuid::new_v4()).unwrap();
        assert!(ticket.begin().is_err());
        let collection = owner.collect().unwrap();
        let original = collection.observe().unwrap();
        assert_eq!(original.entries()[0].state, State::Held);
        assert!(!original.entries()[0].attempted);
    }
}

#[test]
fn empty_ledger_never_reports_complete_live_or_resource_coverage() {
    let collection = NativeActivity::new().collect().unwrap();
    let observed = collection.observe().unwrap();
    assert!(observed.entries().is_empty());
    assert!(observed
        .missing_coverage()
        .contains(&MissingCoverage::ExactRuntimeAndSourceBinding));
    assert!(observed
        .missing_coverage()
        .contains(&MissingCoverage::PendingPublicationsAndAdmissions));
    assert!(observed
        .missing_coverage()
        .contains(&MissingCoverage::AuthOriginalProcessSettlement));
}

#[test]
fn original_ticket_is_held_before_first_attempt_and_duplicate_cannot_adopt() {
    let owner = NativeActivity::new();
    let id = Uuid::new_v4();
    let ticket = owner.admit(Family::Startup, id).unwrap();
    assert!(owner.admit(Family::Startup, id).is_err());
    let collection = owner.collect().unwrap();
    let observed = collection.observe().unwrap();
    assert_eq!(observed.entries()[0].state, State::Held);
    assert!(!observed.entries()[0].attempted);
    collection.revalidate(&observed).unwrap();
    drop(ticket);
    assert!(collection.revalidate(&observed).is_err());
    assert_eq!(
        collection.observe().unwrap().entries()[0].state,
        State::LostRecoveryRequired
    );
}

#[test]
fn scope_return_and_lost_reply_never_release_original_effect() {
    let owner = NativeActivity::new();
    let id = Uuid::new_v4();
    let mut ticket = owner.admit(Family::ClaudeLogin, id).unwrap();
    ticket.begin().unwrap();
    ticket.scope_returned().unwrap();
    assert!(owner.admit(Family::ClaudeLogin, id).is_err());
    let collection = owner.collect().unwrap();
    let observed = collection.observe().unwrap();
    assert_eq!(observed.entries()[0].state, State::ReturnedRecoveryRequired);
    assert!(observed.entries()[0].attempted);
    collection.revalidate(&observed).unwrap();
}

#[test]
fn only_live_pre_effect_refusal_can_remove_a_ticket() {
    let owner = NativeActivity::new();
    owner
        .admit(Family::Startup, Uuid::new_v4())
        .unwrap()
        .refuse_before_effect()
        .unwrap();
    let mut attempted = owner.admit(Family::Startup, Uuid::new_v4()).unwrap();
    attempted.begin().unwrap();
    assert!(attempted.refuse_before_effect().is_err());
    let collection = owner.collect().unwrap();
    let observed = collection.observe().unwrap();
    assert_eq!(observed.entries().len(), 1);
    assert_eq!(observed.entries()[0].state, State::LostRecoveryRequired);
}

#[test]
fn closing_admission_keeps_already_admitted_scope_visible_and_invalidates_snapshot() {
    let owner = NativeActivity::new();
    let mut ticket = owner.admit(Family::CodexLogin, Uuid::new_v4()).unwrap();
    let collection = owner.collect().unwrap();
    let observed = collection.observe().unwrap();
    assert!(owner.admit(Family::Startup, Uuid::new_v4()).is_err());
    ticket.begin().unwrap();
    assert!(collection.revalidate(&observed).is_err());
    assert_eq!(
        collection.observe().unwrap().entries()[0].state,
        State::Held
    );
    ticket.scope_returned().unwrap();
    assert_eq!(
        collection.observe().unwrap().entries()[0].state,
        State::ReturnedRecoveryRequired
    );
}

#[test]
fn foreign_instance_or_later_capture_cannot_validate_original_observation() {
    let owner = NativeActivity::new();
    let first = owner.collect().unwrap();
    let observed = first.observe().unwrap();
    let foreign = NativeActivity::new().collect().unwrap();
    assert!(foreign.revalidate(&observed).is_err());
    first.reopen().unwrap();
    let second = owner.collect().unwrap();
    assert!(second.revalidate(&observed).is_err());
}

#[test]
fn abandoned_collection_never_implicitly_reopens() {
    let owner = NativeActivity::new();
    drop(owner.collect().unwrap());
    assert!(owner.collect().is_err());
    assert!(owner.admit(Family::Startup, Uuid::new_v4()).is_err());
}

#[test]
fn retained_unknowns_are_bounded_without_eviction() {
    let owner = NativeActivity::new();
    let original = Uuid::new_v4();
    drop(owner.admit(Family::Startup, original).unwrap());
    for _ in 1..LIMIT {
        drop(owner.admit(Family::ClaudeLogin, Uuid::new_v4()).unwrap());
    }
    assert!(owner.admit(Family::CodexLogin, Uuid::new_v4()).is_err());
    let collection = owner.collect().unwrap();
    let observed = collection.observe().unwrap();
    assert_eq!(observed.entries().len(), LIMIT);
    assert!(observed.entries().iter().any(|e| e.original == original));
    assert!(observed
        .entries()
        .iter()
        .all(|e| e.state == State::LostRecoveryRequired));
}

#[test]
fn overflow_and_poison_refuse_instead_of_clearing_originals() {
    let owner = NativeActivity::new();
    let ticket = owner.admit(Family::Startup, Uuid::new_v4()).unwrap();
    owner.inner.lock().unwrap().generation = u64::MAX;
    drop(ticket);
    assert_eq!(owner.inner.lock().unwrap().entries.len(), 1);
    assert!(owner.collect().is_err());
    let other = NativeActivity::new();
    let held = Arc::clone(&other);
    let _ = std::panic::catch_unwind(move || {
        let _guard = held.inner.lock().unwrap();
        panic!("synthetic native registry poison");
    });
    assert!(other.collect().is_err());
    assert!(other.admit(Family::Startup, Uuid::new_v4()).is_err());
}
