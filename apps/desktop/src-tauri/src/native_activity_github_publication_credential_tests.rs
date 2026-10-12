use super::*;
use crate::native_activity::resources::tests::Fixture;
fn configuration() -> GithubPublicationConfiguration {
    GithubPublicationConfiguration::for_repository("org", "repo").unwrap()
}
#[test]
fn lost_prepare_reply_is_discoverable_without_releasing_thread_or_reminting_id() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let runtime = f.runtime();
    let view = prepare(&activity, configuration(), || Ok(Arc::clone(&runtime))).unwrap();
    let recovered = list(&activity).unwrap();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].original, view.original);
    assert!(!recovered[0].thread_attached);
    assert!(!recovered[0].start_released);
    assert_eq!(recovered[0].phase, SetupPhase::Retained);
    assert!(status(&activity, Uuid::new_v4()).is_err());
    assert_eq!(list(&NativeActivity::new()).unwrap().len(), 0);
}
#[test]
fn stop_survives_runtime_activity_task_and_store_contention() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let runtime = f.runtime();
    let view = prepare(&activity, configuration(), || Ok(Arc::clone(&runtime))).unwrap();
    let original = task(&activity, view.original).unwrap();
    let held_runtime = runtime.lock().unwrap();
    let held_activity = activity.lock().unwrap();
    let held_setup = original.setup.lock().unwrap();
    let held_handle = original.handle.lock().unwrap();
    let (send, receive) = mpsc::channel();
    let activity_copy = Arc::clone(&activity);
    let worker = std::thread::spawn(move || {
        send.send(stop(&activity_copy, view.original)).unwrap();
    });
    let result = receive.recv_timeout(std::time::Duration::from_secs(5));
    drop(held_handle);
    drop(held_setup);
    drop(held_activity);
    drop(held_runtime);
    worker.join().unwrap();
    assert!(result.unwrap().is_ok());
    assert!(original.view().stopped);
    assert!(original
        .start(|_, _| panic!("stopped entry must not run"))
        .is_err());
}
#[test]
fn runtime_replacement_refuses_before_prompt_but_keeps_original_resources() {
    let f = Fixture::new();
    let other = Fixture::new();
    let activity = NativeActivity::new();
    let runtime = f.runtime();
    let view = prepare(&activity, configuration(), || Ok(Arc::clone(&runtime))).unwrap();
    let original = task(&activity, view.original).unwrap();
    runtime.lock().unwrap().service = Arc::clone(&other.service);
    assert!(original
        .start(|_, _| panic!("replacement cannot open entry"))
        .is_err());
    assert_eq!(original.view().phase, SetupPhase::RecoveryRequired);
    assert!(!original.view().worker_returned);
    assert!(!original.view().thread_attached);
    assert!(original.view().stopped);
    assert!(activity
        .lock()
        .unwrap()
        .resources
        .contains_key(&(Family::GithubPublicationCredential, view.original)));
}
#[test]
fn original_worker_is_retained_before_entry_and_repeat_submit_never_spawns_again() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let runtime = f.runtime();
    let view = prepare(&activity, configuration(), || Ok(Arc::clone(&runtime))).unwrap();
    let original = task(&activity, view.original).unwrap();
    let (entered, wait) = mpsc::channel();
    let (release, continue_entry) = mpsc::channel();
    original
        .start(move |task, _permit| {
            assert!(task.view().thread_attached);
            assert!(task.view().start_released);
            entered.send(()).unwrap();
            continue_entry.recv().unwrap();
            Err("synthetic cancellation".into())
        })
        .unwrap();
    let outcome = wait.recv_timeout(std::time::Duration::from_secs(5));
    assert!(original
        .start(|_, _| panic!("repeat must not execute"))
        .is_ok());
    stop(&activity, view.original).unwrap();
    release.send(()).unwrap();
    let handle = original.handle.lock().unwrap().take().unwrap();
    handle.join().unwrap();
    outcome.unwrap();
    assert!(original.view().worker_returned);
    assert!(original.view().original_thread_joined.is_none());
    assert_eq!(
        activity.lock().unwrap().entries[&(Family::GithubPublicationCredential, view.original)]
            .state,
        State::ReturnedRecoveryRequired
    );
}
#[test]
fn collection_and_capacity_refuse_before_backend_extraction() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let runtime = f.runtime();
    for _ in 0..16 {
        prepare(&activity, configuration(), || Ok(Arc::clone(&runtime))).unwrap();
    }
    assert!(prepare(&activity, configuration(), || panic!(
        "capacity must reject before backend"
    ))
    .is_err());
    let activity = NativeActivity::new();
    let collection = activity.collect().unwrap();
    assert!(prepare(&activity, configuration(), || panic!(
        "collection must reject before backend"
    ))
    .is_err());
    drop(collection);
}

#[test]
fn actual_effect_sources_stay_locked_while_negative_stop_remains_available() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let runtime = f.runtime();
    let view = prepare(&activity, configuration(), || Ok(Arc::clone(&runtime))).unwrap();
    let original = task(&activity, view.original).unwrap();
    let (entered, entered_rx) = mpsc::channel();
    let (release, release_rx) = mpsc::channel();
    let held = Arc::clone(&original);
    let worker = std::thread::spawn(move || {
        let runtime = held.runtime.upgrade().unwrap();
        let runtime = runtime.lock().unwrap();
        let mut setup = held.setup.lock().unwrap();
        let permit = setup.begin_entry().unwrap();
        setup
            .retain_entry(
                permit
                    .enter(zeroize::Zeroizing::new(b"synthetic_token".to_vec()))
                    .unwrap(),
            )
            .unwrap();
        let submission = setup.prepare_native_submission().unwrap();
        let activity = held.activity.upgrade().unwrap();
        let inner = activity.inner.try_lock().unwrap();
        held.validate_sources(&runtime, &inner).unwrap();
        entered.send(()).unwrap();
        release_rx.recv().unwrap();
        drop(submission); // No OS call; a dropped submission cannot be prepared again.
        assert!(setup.prepare_native_submission().is_err());
    });
    entered_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    assert!(runtime.try_lock().is_err());
    assert!(activity.inner.try_lock().is_err());
    let (stopped, stopped_rx) = mpsc::channel();
    let controller = Arc::clone(&activity);
    let control =
        std::thread::spawn(move || stopped.send(stop(&controller, view.original)).unwrap());
    let outcome = stopped_rx.recv_timeout(std::time::Duration::from_secs(5));
    release.send(()).unwrap();
    worker.join().unwrap();
    control.join().unwrap();
    assert!(outcome.unwrap().is_ok());
    assert!(original.view().stopped);
}

#[test]
fn native_submission_refuses_ledger_contention_without_wait_or_os_call() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let runtime = f.runtime();
    let view = prepare(&activity, configuration(), || Ok(Arc::clone(&runtime))).unwrap();
    let original = task(&activity, view.original).unwrap();
    {
        let mut setup = original.setup.lock().unwrap();
        let permit = setup.begin_entry().unwrap();
        setup
            .retain_entry(
                permit
                    .enter(zeroize::Zeroizing::new(b"synthetic_token".to_vec()))
                    .unwrap(),
            )
            .unwrap();
    }
    let ledger = activity.lock().unwrap();
    let held = Arc::clone(&original);
    let (send, receive) = mpsc::channel();
    let worker =
        std::thread::spawn(move || send.send(held.add_native_credential().is_err()).unwrap());
    let result = receive.recv_timeout(std::time::Duration::from_secs(5));
    drop(ledger);
    worker.join().unwrap();
    assert!(result.unwrap());
    assert_eq!(original.control.phase(), SetupPhase::NativeAttempted);
    assert!(original
        .setup
        .lock()
        .unwrap()
        .prepare_native_submission()
        .is_err());
    assert!(original.setup.lock().unwrap().register().is_err());
}

#[test]
fn read_setup_identity_never_resolves_as_publication_setup() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let runtime = f.runtime();
    let read = super::super::external_credential::prepare(&activity, codeswitch_orchestrator::external_connections::github::GithubReadConfiguration::for_repository("org", "repo").unwrap(), || Ok(Arc::clone(&runtime))).unwrap();
    assert!(status(&activity, read.original).is_err());
    assert!(stop(&activity, read.original).is_err());
    assert!(list(&activity).unwrap().is_empty());
}
