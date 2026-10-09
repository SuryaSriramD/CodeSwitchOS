//! Real native resources and retained threads; callbacks are disposable decisions.
//! No Keychain, mount, helper, provider, signing or production startup is invoked.
use super::super::resources::tests::Fixture;
use super::*;
use codeswitch_orchestrator::experiment_workspace::ExperimentPositiveControlRequest;
use std::{
    sync::atomic::AtomicUsize,
    time::{Duration, Instant},
};

fn request() -> PrepareExperiment {
    PrepareExperiment {
        command_id: Uuid::new_v4(),
        expected_capacity_revision: 0,
    }
}
fn ids() -> Identities {
    Identities {
        experiment: Uuid::new_v4(),
        volume: Uuid::new_v4(),
        workspace: Uuid::new_v4(),
        intent: Uuid::new_v4(),
        attempt: Uuid::new_v4(),
    }
}
fn admission(
    runtime: &Arc<Mutex<DesktopRuntime>>,
    activity: &Arc<NativeActivity>,
    broker: &Arc<DesktopExperimentBroker>,
    request: &PrepareExperiment,
) -> (Admission, impl Fn() -> Result<Uuid>) {
    let ids = ids();
    let (controls, receive) = broker.activity_fixture(request, &ids);
    let mut ticket = activity
        .admit(Family::Experiment, request.command_id)
        .unwrap();
    let resources = ticket
        .bind_runtime(
            runtime,
            resources::Scope::Experiment {
                command: request.command_id,
                experiment: ids.experiment,
            },
        )
        .unwrap();
    ticket.begin().unwrap();
    let admission = ticket
        .experiment_task(&resources, runtime, broker, &ids, request, &controls)
        .unwrap();
    admission.bind_lane().unwrap();
    (admission, receive)
}
fn joined(task: &Task) -> TaskView {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Ok(view) = task.observe(true) {
            if view.original_thread_joined.is_some() {
                return view;
            }
        }
        assert!(
            Instant::now() < deadline,
            "original experiment thread did not join"
        );
        std::thread::yield_now();
    }
}
fn positive() -> ExperimentPositiveControlRequest {
    ExperimentPositiveControlRequest {
        command_id: Uuid::new_v4(),
        expected_intent_revision: 1,
        expected_intent_digest: "a".repeat(64),
    }
}
#[test]
fn original_handle_precedes_callback_and_lost_reply_never_starts_another_worker() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let broker = DesktopExperimentBroker::new();
    let request = request();
    let (original, _receive) = admission(&runtime, &activity, &broker, &request);
    let task = Arc::clone(&original.task);
    let calls = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&calls);
    let (entered, ready) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    original
        .spawn(move |run| {
            let task = run.task.upgrade().unwrap();
            assert!(task.state.lock().unwrap().handle.is_some());
            assert!(Arc::ptr_eq(&run.resources, &task.resources));
            assert!(Arc::ptr_eq(
                run.resources.service(),
                task.resources.service()
            ));
            count.fetch_add(1, Ordering::SeqCst);
            entered.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(3)).unwrap();
            Ok(())
        })
        .unwrap();
    ready.recv_timeout(Duration::from_secs(3)).unwrap();
    // Simulate a discarded IPC response: the same original is a status-only read.
    let recovered = broker
        .prepare(
            &activity,
            || panic!("duplicate extracted runtime"),
            request.clone(),
        )
        .unwrap();
    assert_eq!(recovered.prepare, request);
    assert!(Arc::ptr_eq(task.resources.service(), &f.service));
    let collection = activity.collect().unwrap();
    let before = collection.observe_experiment_tasks().unwrap();
    assert_eq!(before.members[0].view.state, State::Held);
    release.send(()).unwrap();
    let view = joined(&task);
    assert_eq!(view.state, State::ReturnedRecoveryRequired);
    assert_eq!(view.callback_returned, Some(true));
    assert!(view.stop_requested);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(collection.revalidate_experiment_tasks(&before).is_err());
    let after = collection.observe_experiment_tasks().unwrap();
    assert!(!after.activity.missing_coverage().is_empty());
    collection.revalidate_experiment_tasks(&after).unwrap();
    assert!(activity
        .admit(Family::Experiment, request.command_id)
        .is_err());
}
#[test]
fn collection_closes_actual_positive_mailbox_but_original_stop_stays_available() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let broker = DesktopExperimentBroker::new();
    let request = request();
    let (original, receive) = admission(&runtime, &activity, &broker, &request);
    let task = Arc::clone(&original.task);
    broker.fixture_prepared(&task.ids, &request);
    let command = positive();
    let accepted = broker.positive(command.clone()).unwrap();
    assert_eq!(accepted.active_command_id, Some(command.command_id));
    assert_eq!(receive().unwrap(), command.command_id);
    // Duplicate is a read even though the positive command is still held.
    assert_eq!(
        broker.positive(command.clone()).unwrap().active_command_id,
        Some(command.command_id)
    );
    broker.fixture_prepared(&task.ids, &request);
    let collection = activity.collect().unwrap();
    let before = collection.observe_experiment_tasks().unwrap();
    assert!(broker.positive(positive()).is_err());
    let stopped = broker.stop(task.ids.experiment).unwrap();
    assert!(stopped.stop_requested);
    assert!(collection.revalidate_experiment_tasks(&before).is_err());
    assert_eq!(task.observe(false).unwrap().state, State::Held);
    drop(original);
}
#[test]
fn current_service_core_blob_base_or_directory_replacement_refuses_start() {
    for change in 0..6 {
        let f = Fixture::new();
        let other = Fixture::new();
        let runtime = f.runtime();
        let activity = NativeActivity::new();
        let broker = DesktopExperimentBroker::new();
        let (original, _receive) = admission(&runtime, &activity, &broker, &request());
        let task = Arc::clone(&original.task);
        match change {
            0 => runtime.lock().unwrap().service = Arc::clone(&other.service),
            1 => runtime.lock().unwrap().execution_session = Arc::clone(&other.session),
            2 => runtime.lock().unwrap().blobs = Arc::clone(&other.blobs),
            3 => runtime.lock().unwrap()._application_lock = other.lease.try_clone().unwrap(),
            4 => {
                f.service.begin_execution_lifecycle().unwrap();
            }
            5 => runtime
                .lock()
                .unwrap()
                .application_directory
                .push("different"),
            _ => unreachable!(),
        }
        assert!(original
            .spawn(|_| panic!("replacement reached native callback"))
            .is_err());
        let view = task.observe(false).unwrap();
        assert!(!view.thread_attached);
        assert_eq!(view.state, State::LostRecoveryRequired);
    }
}
#[test]
fn wrong_original_request_or_native_experiment_cannot_bind_another_lane() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let broker = DesktopExperimentBroker::new();
    let request = request();
    let ids = ids();
    let (controls, _receive) = broker.activity_fixture(&request, &ids);
    let mut ticket = activity
        .admit(Family::Experiment, request.command_id)
        .unwrap();
    let resources = ticket
        .bind_runtime(
            &runtime,
            resources::Scope::Experiment {
                command: request.command_id,
                experiment: ids.experiment,
            },
        )
        .unwrap();
    ticket.begin().unwrap();
    let mut wrong = ids.clone();
    wrong.experiment = Uuid::new_v4();
    assert!(ticket
        .experiment_task(&resources, &runtime, &broker, &wrong, &request, &controls)
        .is_err());
    assert!(activity
        .admit(Family::Experiment, request.command_id)
        .is_err());
    assert!(activity
        .collect()
        .unwrap()
        .observe_experiment_tasks()
        .is_err());
    assert!(broker
        .prepare(
            &activity,
            || panic!("wrong request extracted runtime"),
            self::request()
        )
        .is_err());
}
#[test]
fn startup_failure_retains_fixed_lane_and_never_reextracts_or_remints() {
    let activity = NativeActivity::new();
    let broker = DesktopExperimentBroker::new();
    let request = request();
    let first = broker
        .prepare(
            &activity,
            || Err("fixture extraction failed".into()),
            request.clone(),
        )
        .unwrap();
    assert!(first.stop_requested);
    assert!(!first.owner_retained);
    assert_eq!(first.prepare, request);
    let same = broker
        .prepare(
            &activity,
            || panic!("unknown original repeated extraction"),
            request,
        )
        .unwrap();
    assert_eq!(same.experiment_id, first.experiment_id);
    assert_eq!(same.volume_id, first.volume_id);
    assert!(broker
        .prepare(
            &activity,
            || panic!("second request extracted runtime"),
            self::request()
        )
        .is_err());
    let collection = activity.collect().unwrap();
    assert_eq!(collection.observe().unwrap().entries().len(), 1);
    assert!(collection.observe_experiment_tasks().is_err());
}
#[test]
fn missing_registration_spawn_failure_and_panic_keep_native_obligations() {
    for failure in 0..3 {
        let f = Fixture::new();
        let runtime = f.runtime();
        let activity = NativeActivity::new();
        let broker = DesktopExperimentBroker::new();
        let (original, _receive) = admission(&runtime, &activity, &broker, &request());
        let task = Arc::clone(&original.task);
        match failure {
            0 => {
                task.lane_bound.store(false, Ordering::Release);
                assert!(original
                    .spawn(|_| panic!("unregistered worker started"))
                    .is_err());
            }
            1 => assert!(original
                .spawn_with(
                    |_| panic!("failed spawn ran callback"),
                    |_| Err(std::io::Error::other("fixture spawn refusal"))
                )
                .is_err()),
            2 => {
                original
                    .spawn(|_| panic!("fixture callback panic"))
                    .unwrap();
                joined(&task);
            }
            _ => unreachable!(),
        }
        let view = task.observe(false).unwrap();
        assert!(view.stop_requested);
        assert_ne!(view.state, State::Held);
        assert!(!activity
            .collect()
            .unwrap()
            .observe_experiment_tasks()
            .unwrap()
            .activity
            .missing_coverage()
            .is_empty());
    }
}
#[test]
fn collection_between_spawn_and_handoff_retains_handle_without_releasing_callback() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let broker = DesktopExperimentBroker::new();
    let (original, _receive) = admission(&runtime, &activity, &broker, &request());
    let task = Arc::clone(&original.task);
    let owner = Arc::clone(&activity);
    assert!(original
        .spawn_with(
            |_| panic!("closed handoff started callback"),
            move |work| {
                let handle = std::thread::spawn(work);
                drop(owner.collect().unwrap()); // Drop does not reopen admission.
                Ok(handle)
            }
        )
        .is_err());
    let view = joined(&task);
    assert!(view.thread_attached);
    assert!(!view.start_released);
    assert_eq!(view.callback_returned, Some(false));
    assert_eq!(view.state, State::ReturnedRecoveryRequired);
}
#[test]
fn collection_before_prepare_refuses_before_runtime_extraction_and_lane_installation() {
    let activity = NativeActivity::new();
    let broker = DesktopExperimentBroker::new();
    let _collection = activity.collect().unwrap();
    assert!(broker
        .prepare(
            &activity,
            || panic!("closed collection extracted runtime"),
            request()
        )
        .is_err());
    assert!(broker.status().unwrap().is_none());
}
#[test]
fn ledger_has_no_task_broker_callback_cycle_and_drop_only_requests_shutdown() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let broker = DesktopExperimentBroker::new();
    let (original, _receive) = admission(&runtime, &activity, &broker, &request());
    let task = Arc::clone(&original.task);
    let weak = Arc::downgrade(&task);
    let controls = Arc::clone(&task.controls);
    original.spawn(|_| Ok(())).unwrap();
    joined(&task);
    drop(task);
    assert!(weak.upgrade().is_some());
    drop(activity);
    assert!(weak.upgrade().is_none());
    assert!(controls.shutdown_requested());
    assert!(broker.status().unwrap().is_some()); // Historical lane does not own Task.
}

struct Teardown(Option<Box<dyn FnOnce()>>);
impl Drop for Teardown {
    fn drop(&mut self) {
        if let Some(done) = self.0.take() {
            done();
        }
    }
}
thread_local! { static TEARDOWN: std::cell::RefCell<Option<Teardown>> = const { std::cell::RefCell::new(None) }; }
#[test]
fn original_tls_teardown_joins_outside_task_and_activity_locks() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let broker = DesktopExperimentBroker::new();
    let (original, _receive) = admission(&runtime, &activity, &broker, &request());
    let task = Arc::clone(&original.task);
    let (teardown, entered) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    original
        .spawn(move |_| {
            TEARDOWN.with(|slot| {
                *slot.borrow_mut() = Some(Teardown(Some(Box::new(move || {
                    let _ = teardown.send(());
                    let _ = wait.recv_timeout(Duration::from_secs(3));
                }))));
            });
            Ok(())
        })
        .unwrap();
    entered.recv_timeout(Duration::from_secs(3)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    let finished = loop {
        if task
            .state
            .lock()
            .unwrap()
            .handle
            .as_ref()
            .unwrap()
            .is_finished()
        {
            break true;
        }
        if Instant::now() >= deadline {
            break false;
        }
        std::thread::yield_now();
    };
    let collection = Arc::new(activity.collect().unwrap());
    let observer = Arc::clone(&collection);
    let joining = std::thread::spawn(move || observer.observe_experiment_tasks());
    let unlocked = loop {
        if task.state.try_lock().is_ok_and(|state| state.joining) {
            break true;
        }
        if Instant::now() >= deadline {
            break false;
        }
        std::thread::yield_now();
    };
    let ledger_unlocked = activity.inner.try_lock().is_ok();
    let _ = release.send(());
    let result = joining.join().unwrap();
    assert!(finished && unlocked && ledger_unlocked);
    let observed = result.unwrap();
    assert_eq!(observed.members[0].view.original_thread_joined, Some(true));
    assert_eq!(
        observed.members[0].view.state,
        State::ReturnedRecoveryRequired
    );
}

#[test]
fn stop_remains_independent_while_positive_enqueue_waits_for_original_runtime() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let broker = DesktopExperimentBroker::new();
    let request = request();
    let (original, _receive) = admission(&runtime, &activity, &broker, &request);
    let task = Arc::clone(&original.task);
    broker.fixture_prepared(&task.ids, &request);
    let runtime_guard = runtime.lock().unwrap();
    let b = Arc::clone(&broker);
    let (enter, entered) = mpsc::sync_channel(1);
    let worker = std::thread::spawn(move || {
        enter.send(()).unwrap();
        b.positive(positive())
    });
    entered.recv_timeout(Duration::from_secs(3)).unwrap();
    let stopped = broker.stop(task.ids.experiment).unwrap();
    assert!(stopped.stop_requested);
    assert!(task.controls.cancelled());
    drop(runtime_guard);
    assert!(worker.join().unwrap().is_err());
    assert_eq!(task.observe(false).unwrap().state, State::Held);
    drop(original);
}
