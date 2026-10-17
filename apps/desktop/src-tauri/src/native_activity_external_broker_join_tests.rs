use super::*;
use crate::native_activity::resources::tests::Fixture;
use codeswitch_orchestrator::external_connections::{
    github::GithubReadConfiguration,
    grant::{GrantSelection, ReadRight},
};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};
fn negative(activity: &Arc<NativeActivity>, runtime: &Arc<Mutex<DesktopRuntime>>) -> Arc<Task> {
    let setup = external_credential::prepare(
        activity,
        GithubReadConfiguration::for_repository("org", "repo").unwrap(),
        || Ok(Arc::clone(runtime)),
    )
    .unwrap();
    let project = Uuid::new_v4();
    let grant_view = external_grant::retain_for_broker_join_test(
        activity,
        GrantSelection {
            setup_original: setup.original,
            project,
            project_revision: 0,
            working_copy_id: "original".into(),
            rights: vec![ReadRight::Files],
        },
    )
    .unwrap();
    let allocation = NativeBrokerAllocation::new();
    let original = allocation.original();
    let control = allocation.stop_handle();
    let current = runtime.lock().unwrap();
    let sources = resources::Resources::startup_original(
        &current.service,
        &current.execution_session,
        &current.blobs,
        &current._application_lock,
    )
    .unwrap()
    .external_broker(original, project)
    .unwrap();
    let mut inner = activity.inner.lock().unwrap();
    let generation = next(&mut inner).unwrap();
    let grant = Arc::clone(
        inner
            .external_grant_tasks
            .get(&grant_view.original)
            .unwrap(),
    );
    // Negative scheduling fixture. There is no registered credential, approved
    // consent, qualified transport or SDK worker; only an actual local thread.
    let task = Arc::new(Task {
        activity: Arc::downgrade(activity),
        runtime: Arc::downgrade(runtime),
        resources: Arc::clone(&sources),
        grant,
        original,
        approval: grant_view.original,
        project,
        generation,
        control: control.clone(),
        phase: AtomicU8::new(Phase::QualificationRequired as u8),
        owner: Mutex::new(Owner {
            allocation: Some(allocation),
            qualification: None,
            worker: None,
            starter: None,
            starter_join: None,
            starter_observer: None,
            sdk_join: None,
            sdk_observer: None,
            starter_joined: false,
            sdk_joined: false,
        }),
        handle: Mutex::new(None),
    });
    inner.entries.insert(
        (Family::ExternalBroker, original),
        Entry {
            family: Family::ExternalBroker,
            original,
            generation,
            state: State::Held,
            attempted: true,
        },
    );
    inner
        .resources
        .insert((Family::ExternalBroker, original), sources);
    inner
        .external_broker_tasks
        .insert(original, Arc::clone(&task));
    activity
        .external_broker_controls
        .lock()
        .unwrap()
        .insert(original, control);
    task
}
fn await_join(task: &Task) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !task.view().unwrap().starter_joined {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
}
struct Exit(Option<Box<dyn FnOnce()>>);
impl Drop for Exit {
    fn drop(&mut self) {
        if let Some(action) = self.0.take() {
            action();
        }
    }
}
thread_local! {static EXIT:std::cell::RefCell<Option<Exit>>=const{std::cell::RefCell::new(None)};}
#[test]
fn actual_mcp_status_and_stop_reply_before_original_starter_tls_cleanup_is_released() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let runtime = f.runtime();
    let task = negative(&activity, &runtime);
    let (release, start) = mpsc::sync_channel(1);
    let (entered, wait) = mpsc::sync_channel(1);
    let (cleanup, finish) = mpsc::sync_channel(1);
    let original = std::thread::spawn(move || {
        start.recv().unwrap();
        EXIT.with(|v| {
            *v.borrow_mut() = Some(Exit(Some(Box::new(move || {
                entered.send(()).unwrap();
                finish.recv_timeout(Duration::from_secs(5)).unwrap();
            }))))
        });
        Ok(())
    });
    task.owner.lock().unwrap().starter = Some(original);
    release.send(()).unwrap();
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !task
        .owner
        .lock()
        .unwrap()
        .starter
        .as_ref()
        .unwrap()
        .is_finished()
    {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    let other = Arc::clone(&activity);
    let id = task.original;
    let (sent, received) = mpsc::sync_channel(1);
    let caller = std::thread::spawn(move || {
        sent.send((status(&other, id), stop(&other, id))).unwrap();
    });
    let response = received.recv_timeout(Duration::from_secs(2));
    cleanup.send(()).unwrap();
    caller.join().unwrap();
    let (view, stopped) =
        response.expect("status and Stop must return before original TLS cleanup release");
    assert!(!view.unwrap().starter_joined);
    assert!(stopped.is_ok());
    await_join(&task);
    assert!(task.owner.lock().unwrap().qualification.is_none());
    assert!(task.owner.lock().unwrap().worker.is_none());
    assert!(activity
        .inner
        .lock()
        .unwrap()
        .resources
        .contains_key(&(Family::ExternalBroker, id)));
}
#[test]
fn actual_join_is_retained_before_metadata_contention_and_status_never_reschedules() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let runtime = f.runtime();
    let task = negative(&activity, &runtime);
    let original = std::thread::spawn(|| Ok(()));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !original.is_finished() {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    task.owner.lock().unwrap().starter = Some(original);
    task.observe_join().unwrap();
    let held = task.owner.lock().unwrap();
    let proof = Arc::clone(held.starter_join.as_ref().unwrap());
    while proof.outcome.load(Ordering::Acquire) == 0 {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert_eq!(proof.outcome.load(Ordering::Acquire), 1);
    assert!(task.view().is_err());
    stop(&activity, task.original).unwrap();
    drop(held);
    await_join(&task);
    for _ in 0..4 {
        task.view().unwrap();
    }
    assert!(Arc::ptr_eq(
        task.owner.lock().unwrap().starter_join.as_ref().unwrap(),
        &proof
    ));
    assert!(task.owner.lock().unwrap().starter.is_none());
}
#[test]
fn native_starter_join_result_precedes_panic_payload_destructor_and_observer_completion() {
    struct Payload(mpsc::SyncSender<()>, mpsc::Receiver<()>);
    impl Drop for Payload {
        fn drop(&mut self) {
            self.0.send(()).unwrap();
            self.1.recv_timeout(Duration::from_secs(5)).unwrap();
        }
    }
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let runtime = f.runtime();
    let task = negative(&activity, &runtime);
    let (entered, wait) = mpsc::sync_channel(1);
    let (release, finish) = mpsc::sync_channel(1);
    let original = std::thread::spawn(move || -> Result<()> {
        std::panic::panic_any(Payload(entered, finish))
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while !original.is_finished() {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    task.owner.lock().unwrap().starter = Some(original);
    task.observe_join().unwrap();
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    let proof = Arc::clone(task.owner.lock().unwrap().starter_join.as_ref().unwrap());
    assert_eq!(proof.outcome.load(Ordering::Acquire), 2);
    assert!(!status(&activity, task.original).unwrap().starter_joined);
    stop(&activity, task.original).unwrap();
    release.send(()).unwrap();
    await_join(&task);
    assert!(matches!(
        task.view().unwrap().phase,
        Phase::RecoveryRequired
    ));
}
