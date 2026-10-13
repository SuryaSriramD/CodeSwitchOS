//! Genuine archive/native recipes through the fixed activity container. These
//! tests never start a provider or turn historical content into a live owner.
use super::*;
use crate::native_activity::{Family, State};

fn tracked(
    f: &store_fixture::Fixture,
    activity: &Arc<NativeActivity>,
) -> (Arc<Mutex<PendingPublications>>, native::Owner) {
    let (pending, owner) =
        PendingPublications::tracked(&f.chat.backend, activity, Uuid::new_v4()).unwrap();
    owner.startup_complete().unwrap();
    (pending, owner)
}
fn update(f: &store_fixture::Fixture) -> Publication {
    Publication::Update(Box::new(super::super::tests::update_recipe(f)))
}
#[test]
fn genuine_pending_update_is_observed_and_closed_collection_refuses_new_originals() {
    let f = store_fixture::Fixture::new();
    let activity = NativeActivity::new();
    let (pending, _owner) = tracked(&f, &activity);
    let key = pending.lock().unwrap().retain(update(&f)).unwrap();
    let collection = activity.collect().unwrap();
    let observation = collection.observe_archive_publications().unwrap();
    assert!(!collection.archive_publications_empty(&observation).unwrap());
    let before = super::super::send_tests::count(&f);
    assert!(pending.lock().unwrap().retain(update(&f)).is_err());
    assert_eq!(super::super::send_tests::count(&f), before);
    let mut p = pending.lock().unwrap();
    assert_eq!(p.originals.entries.len(), 1);
    assert_eq!(p.originals.entries[&key.scope()].key(), key);
    // Already-retained original may complete; it invalidates prior collection.
    assert!(matches!(p.publish(key).unwrap(), Published::Update(_)));
    drop(p);
    assert!(collection.archive_publications_empty(&observation).is_err());
    let finished = collection.observe_archive_publications().unwrap();
    assert!(collection.archive_publications_empty(&finished).unwrap());
    assert!(collection
        .observe()
        .unwrap()
        .missing_coverage()
        .contains(&crate::native_activity::MissingCoverage::PendingPublicationsAndAdmissions));
}
#[test]
fn lost_actual_commit_ack_retains_exact_recipe_then_recovers_without_second_transition() {
    let f = store_fixture::Fixture::new();
    let activity = NativeActivity::new();
    let (pending, _owner) = tracked(&f, &activity);
    let mut p = pending.lock().unwrap();
    let key = p.retain(update(&f)).unwrap();
    let service = Arc::clone(&p.backend.service);
    let session = Arc::clone(&p.backend.session);
    let blobs = Arc::clone(&p.backend.blobs);
    let mut first = None;
    p.activity.before_existing().unwrap();
    let lost: Result<()> = p.originals.attempt(key, |recipe| {
        let Publication::Update(recipe) = recipe else {
            panic!("original update")
        };
        first = Some(
            service
                .publish_ordinary_history_update(&session, &blobs, recipe)
                .unwrap(),
        );
        Err("outer acknowledgement lost".into())
    });
    assert!(lost.is_err());
    assert_eq!(p.originals.entries[&key.scope()].key(), key);
    drop(p);
    let committed = super::super::send_tests::count(&f);
    let collection = activity.collect().unwrap();
    let held = collection.observe_archive_publications().unwrap();
    assert!(!collection.archive_publications_empty(&held).unwrap());
    let Published::Update(recovered) = pending.lock().unwrap().publish(key).unwrap() else {
        panic!()
    };
    let mut expected = first.unwrap();
    expected.receipt.duplicate = true;
    assert_eq!(recovered.publication_id, expected.publication_id);
    assert_eq!(recovered.receipt, expected.receipt);
    assert_eq!(super::super::send_tests::count(&f), committed);
    assert!(collection.archive_publications_empty(&held).is_err());
    let finished = collection.observe_archive_publications().unwrap();
    assert!(collection.archive_publications_empty(&finished).unwrap());
}
#[test]
fn ledger_retains_actual_send_writer_and_negative_control_after_service_owner_loss() {
    let f = store_fixture::Fixture::with_provider_current();
    let activity = NativeActivity::new();
    let (pending, owner) = tracked(&f, &activity);
    let consumed = super::super::send_tests::consumed(&f, super::super::send_tests::input(&f));
    let key = pending.lock().unwrap().retain_send(consumed).unwrap();
    let control;
    let identity;
    {
        let mut p = pending.lock().unwrap();
        super::super::send_tests::publish(&mut p, key);
        identity = p.send_identity(key).unwrap();
        control = p.send_control(key).unwrap();
    }
    let weak = Arc::downgrade(&pending);
    let before = super::super::send_tests::count(&f);
    let collection = activity.collect().unwrap();
    drop(pending);
    drop(owner);
    // This is the original object with its actual native writer/run/Fresh, not
    // a status-only replacement or an object reconstituted from IDs.
    let retained = weak
        .upgrade()
        .expect("ledger retains actual pending container");
    let mut p = retained.lock().unwrap();
    let Publication::Send(original) = &p.originals.entries[&key.scope()] else {
        panic!()
    };
    assert_eq!(original.identity(), &identity);
    assert_eq!(
        original.disposition(),
        codeswitch_orchestrator::ordinary_history::OrdinarySendDisposition::FreshRetained
    );
    assert!(p.advance_send(key).is_err()); // Lost ticket cannot regain effect authority.
    control.request_stop();
    assert!(control.requested());
    assert_eq!(super::super::send_tests::count(&f), before);
    drop(p);
    let observed = collection.observe_archive_publications().unwrap();
    assert!(!collection.archive_publications_empty(&observed).unwrap());
    assert!(
        collection
            .observe()
            .unwrap()
            .entries()
            .iter()
            .any(|e| e.family == Family::ArchivePublications
                && e.state == State::LostRecoveryRequired)
    );
}
#[test]
fn startup_not_returned_and_failed_original_cannot_be_reported_empty_or_reminted() {
    let f = store_fixture::Fixture::new();
    let activity = NativeActivity::new();
    let original = Uuid::new_v4();
    let (pending, owner) =
        PendingPublications::tracked(&f.chat.backend, &activity, original).unwrap();
    assert!(pending.lock().unwrap().retain(update(&f)).is_err());
    let collection = activity.collect().unwrap();
    let incomplete = collection.observe_archive_publications().unwrap();
    assert!(!collection.archive_publications_empty(&incomplete).unwrap());
    owner.startup_complete().unwrap();
    assert!(owner.startup_complete().is_err());
    assert!(collection.archive_publications_empty(&incomplete).is_err());
    let ready = collection.observe_archive_publications().unwrap();
    assert!(collection.archive_publications_empty(&ready).unwrap());
    drop(owner);
    assert!(collection.archive_publications_empty(&ready).is_err());
    let lost = collection.observe_archive_publications().unwrap();
    assert!(!collection.archive_publications_empty(&lost).unwrap());
    collection.reopen().unwrap();
    assert!(PendingPublications::tracked(&f.chat.backend, &activity, original).is_err());
}
#[test]
fn locked_or_poisoned_actual_container_never_becomes_absent() {
    let f = store_fixture::Fixture::new();
    let activity = NativeActivity::new();
    let (pending, _owner) = tracked(&f, &activity);
    let collection = activity.collect().unwrap();
    let held = pending.lock().unwrap();
    assert!(collection.observe_archive_publications().is_err());
    drop(held);
    let observed = collection.observe_archive_publications().unwrap();
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _held = pending.lock().unwrap();
        panic!("simulate original container owner failure");
    }));
    assert!(caught.is_err());
    assert!(collection.archive_publications_empty(&observed).is_err());
    assert!(collection.observe_archive_publications().is_err());
}
#[test]
fn every_registered_container_participates_and_foreign_collection_cannot_validate_it() {
    let f = store_fixture::Fixture::new();
    let activity = NativeActivity::new();
    let (_empty, _owner) = tracked(&f, &activity);
    let (held, _held_owner) = tracked(&f, &activity);
    held.lock().unwrap().retain(update(&f)).unwrap();
    let collection = activity.collect().unwrap();
    let observed = collection.observe_archive_publications().unwrap();
    assert!(!collection.archive_publications_empty(&observed).unwrap());
    let foreign = NativeActivity::new().collect().unwrap();
    assert!(foreign.archive_publications_empty(&observed).is_err());
    let absent = foreign.observe_archive_publications().unwrap();
    assert!(foreign.archive_publications_empty(&absent).unwrap());
    assert!(!foreign.observe().unwrap().missing_coverage().is_empty());
}
#[test]
fn closed_collection_prevents_container_admission_before_native_resource_cloning() {
    let f = store_fixture::Fixture::new();
    let activity = NativeActivity::new();
    let collection = activity.collect().unwrap();
    let count = Arc::strong_count(&f.chat.backend.service);
    assert!(PendingPublications::tracked(&f.chat.backend, &activity, Uuid::new_v4()).is_err());
    assert_eq!(Arc::strong_count(&f.chat.backend.service), count);
    assert!(collection.observe().unwrap().entries().is_empty());
}
#[test]
fn missing_original_container_is_unknown_even_with_bound_native_resources() {
    let f = store_fixture::Fixture::new();
    let activity = NativeActivity::new();
    let admission = native::Admission::retain(
        &activity,
        Uuid::new_v4(),
        &f.chat.backend.service,
        &f.chat.backend.session,
        &f.chat.backend.blobs,
        &f.chat.backend._application_lock,
    )
    .unwrap();
    let collection = activity.collect().unwrap();
    assert!(collection.observe_archive_publications().is_err());
    drop(admission);
    assert!(collection.observe_archive_publications().is_err());
}
#[test]
fn failed_existing_attempt_invalidates_observation_without_removing_original() {
    let f = store_fixture::Fixture::new();
    let activity = NativeActivity::new();
    let (pending, _owner) = tracked(&f, &activity);
    let key = pending.lock().unwrap().retain(update(&f)).unwrap();
    let collection = activity.collect().unwrap();
    let before = collection.observe_archive_publications().unwrap();
    // Wrong operation kind has no Store effect but still invalidates the older
    // native observation before touching the actual owned recipe.
    assert!(pending.lock().unwrap().advance_send(key).is_err());
    assert!(collection.archive_publications_empty(&before).is_err());
    assert_eq!(
        pending.lock().unwrap().originals.entries[&key.scope()].key(),
        key
    );
    let after = collection.observe_archive_publications().unwrap();
    assert!(!collection.archive_publications_empty(&after).unwrap());
}

#[test]
fn lost_container_retains_both_exact_locks_without_an_activity_reference_cycle() {
    use crate::application_lock::ApplicationOwnership;
    use codeswitch_storage::{BackupError, RetainedApplicationLock};
    use std::os::unix::fs::PermissionsExt;
    let f = store_fixture::Fixture::new();
    let temporary = tempfile::tempdir().unwrap();
    let directory = |name: &str| {
        let path = temporary.path().join(name);
        std::fs::create_dir(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path.canonicalize().unwrap()
    };
    let base = directory("base");
    let selected = directory("selected");
    let locks = ApplicationOwnership {
        base: RetainedApplicationLock::acquire(&base).unwrap(),
        selected: Some(RetainedApplicationLock::acquire(&selected).unwrap()),
    };
    let backend = Backend {
        service: Arc::clone(&f.chat.backend.service),
        session: Arc::clone(&f.chat.backend.session),
        blobs: Arc::clone(&f.chat.backend.blobs),
        workspace_root: f.chat.backend.workspace_root.clone(),
        _application_lock: locks.lease().unwrap(),
    };
    let activity = NativeActivity::new();
    let (pending, owner) =
        PendingPublications::tracked(&backend, &activity, Uuid::new_v4()).unwrap();
    owner.startup_complete().unwrap();
    pending.lock().unwrap().retain(update(&f)).unwrap();
    let weak = Arc::downgrade(&pending);
    drop(backend);
    drop(locks);
    drop(pending);
    drop(owner);
    assert!(weak.upgrade().is_some());
    for path in [&base, &selected] {
        assert!(matches!(
            RetainedApplicationLock::acquire(path),
            Err(BackupError::Busy)
        ));
    }
    // Complete app owner destruction releases this memory graph; a strong
    // container -> activity back-reference would keep both locks forever.
    drop(activity);
    assert!(weak.upgrade().is_none());
    let _base = RetainedApplicationLock::acquire(&base).unwrap();
    let _selected = RetainedApplicationLock::acquire(&selected).unwrap();
}

fn legacy_tools() -> Tools {
    Tools {
        codex: None,
        git: None,
        home: "/private/tmp".into(),
        path: "/usr/bin:/bin".into(),
        timeout: Duration::from_secs(1),
    }
}
#[test]
fn actual_service_startup_binds_before_recovery_and_marks_ready_only_after_return() {
    let f = crate::native_activity::resources::tests::Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let original = Uuid::new_v4();
    let chat = ChatService::open_tracked(
        Backend::from_runtime(&runtime).unwrap(),
        legacy_tools(),
        Arc::default(),
        &activity,
        original,
    )
    .unwrap();
    let collection = activity.collect().unwrap();
    let observed = collection.observe_archive_publications().unwrap();
    assert!(collection.archive_publications_empty(&observed).unwrap());
    assert!(collection
        .observe()
        .unwrap()
        .entries()
        .iter()
        .any(|e| e.original == original && e.attempted && e.state == State::Held));
    drop(chat);
    assert!(collection.archive_publications_empty(&observed).is_err());
    let lost = collection.observe_archive_publications().unwrap();
    assert!(!collection.archive_publications_empty(&lost).unwrap());
}
#[test]
fn actual_failed_startup_keeps_original_admission_and_cannot_retry_under_same_broker_id() {
    let f = crate::native_activity::resources::tests::Fixture::new();
    f.service
        .save_direct_chat_journal(
            &f.session,
            0,
            &serde_json::json!({"conversations": "invalid"}),
        )
        .unwrap();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let original = Uuid::new_v4();
    assert!(ChatService::open_tracked(
        Backend::from_runtime(&runtime).unwrap(),
        legacy_tools(),
        Arc::default(),
        &activity,
        original
    )
    .is_err());
    assert!(ChatService::open_tracked(
        Backend::from_runtime(&runtime).unwrap(),
        legacy_tools(),
        Arc::default(),
        &activity,
        original
    )
    .is_err());
    let collection = activity.collect().unwrap();
    let observed = collection.observe_archive_publications().unwrap();
    assert!(!collection.archive_publications_empty(&observed).unwrap());
    let all = collection.observe().unwrap();
    assert_eq!(
        all.entries()
            .iter()
            .filter(|e| e.family == Family::ArchivePublications)
            .count(),
        1
    );
    assert_eq!(all.entries()[0].state, State::LostRecoveryRequired);
}

#[test]
fn foreign_original_cannot_install_an_existing_pending_container() {
    let f = store_fixture::Fixture::new();
    let activity = NativeActivity::new();
    let (pending, _owner) = tracked(&f, &activity);
    let foreign = native::Admission::retain(
        &activity,
        Uuid::new_v4(),
        &f.chat.backend.service,
        &f.chat.backend.session,
        &f.chat.backend.blobs,
        &f.chat.backend._application_lock,
    )
    .unwrap();
    assert!(foreign.install(Arc::clone(&pending)).is_err());
    let collection = activity.collect().unwrap();
    assert!(collection.observe_archive_publications().is_err());
}

fn priority(f: &store_fixture::Fixture, activity: &Arc<NativeActivity>) -> Result<()> {
    let backend = &f.chat.backend;
    native::test_reviewer_priority(
        activity,
        &backend.service,
        &backend.session,
        &backend.blobs,
        &backend._application_lock,
    )
}
#[test]
fn reviewer_priority_excludes_actual_queued_pre_core_send_and_stopped_original() {
    let f = store_fixture::Fixture::with_provider_current();
    let activity = NativeActivity::new();
    let (pending, _owner) = tracked(&f, &activity);
    assert!(priority(&f, &activity).is_ok());
    let before = super::super::send_tests::count(&f);
    let consumed = super::super::send_tests::consumed(&f, super::super::send_tests::input(&f));
    let key = pending.lock().unwrap().retain_send(consumed).unwrap();
    assert!(priority(&f, &activity).is_err());
    let control = pending.lock().unwrap().send_control(key).unwrap();
    control.request_stop();
    assert!(control.requested());
    assert!(priority(&f, &activity).is_err());
    assert_eq!(
        pending
            .lock()
            .unwrap()
            .send_owner(key)
            .unwrap()
            .disposition(),
        codeswitch_orchestrator::ordinary_history::OrdinarySendDisposition::Prepared
    );
    assert_eq!(super::super::send_tests::count(&f), before);
}
#[test]
fn reviewer_priority_holds_exact_idle_metadata_container_without_claiming_it_settled() {
    let f = store_fixture::Fixture::with_provider_current();
    let activity = NativeActivity::new();
    let (pending, _owner) = tracked(&f, &activity);
    let key = pending.lock().unwrap().retain(update(&f)).unwrap();
    let before = super::super::send_tests::count(&f);
    assert!(priority(&f, &activity).is_ok());
    let p = pending.lock().unwrap();
    assert_eq!(p.originals.entries.len(), 1);
    assert_eq!(p.originals.entries[&key.scope()].key(), key);
    assert!(!p.activity_snapshot().is_empty());
    assert_eq!(super::super::send_tests::count(&f), before);
}
#[test]
fn reviewer_priority_refuses_pending_contention_original_link_replacement_and_lost_owner() {
    let f = store_fixture::Fixture::with_provider_current();
    let activity = NativeActivity::new();
    let (pending, owner) = tracked(&f, &activity);
    let (_other, other) = tracked(&f, &activity);
    let mut held = pending.lock().unwrap();
    assert!(priority(&f, &activity).is_err());
    let foreign = native::Admission::retain(
        &NativeActivity::new(),
        Uuid::new_v4(),
        &f.chat.backend.service,
        &f.chat.backend.session,
        &f.chat.backend.blobs,
        &f.chat.backend._application_lock,
    )
    .unwrap();
    let original = std::mem::replace(&mut held.activity, Binding::Original(foreign.link()));
    drop(held);
    assert!(priority(&f, &activity).is_err());
    pending.lock().unwrap().activity = original;
    assert!(priority(&f, &activity).is_ok());
    drop(other);
    assert!(priority(&f, &activity).is_err());
    drop(owner);
    assert!(priority(&f, &activity).is_err());
}
#[test]
fn reviewer_priority_refuses_unfinished_native_startup_and_missing_original_container() {
    let f = store_fixture::Fixture::with_provider_current();
    let activity = NativeActivity::new();
    let (_pending, owner) =
        PendingPublications::tracked(&f.chat.backend, &activity, Uuid::new_v4()).unwrap();
    assert!(priority(&f, &activity).is_err());
    owner.startup_complete().unwrap();
    assert!(priority(&f, &activity).is_ok());
    let _missing = native::Admission::retain(
        &activity,
        Uuid::new_v4(),
        &f.chat.backend.service,
        &f.chat.backend.session,
        &f.chat.backend.blobs,
        &f.chat.backend._application_lock,
    )
    .unwrap();
    assert!(priority(&f, &activity).is_err());
}
