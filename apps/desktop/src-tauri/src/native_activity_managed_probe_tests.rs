//! Disposable Store/paired-lock owners and real threads; no helper/probe runs.
use super::super::resources::tests::Fixture;
use super::*;
use codeswitch_orchestrator::managed_runtime_probe::StopManagedRuntimeProbeRequest;
use std::{
    sync::atomic::AtomicUsize,
    time::{Duration, Instant},
};
fn request() -> StartManagedRuntimeProbeRequest {
    StartManagedRuntimeProbeRequest {
        command_id: Uuid::new_v4(),
        probe_id: Uuid::new_v4(),
        job_id: Uuid::new_v4(),
        expected_job_revision: 1,
    }
}
fn admission(
    runtime: &Arc<Mutex<DesktopRuntime>>,
    activity: &Arc<NativeActivity>,
    broker: &Arc<ManagedRuntimeProbeBroker>,
    workspaces: &Arc<WorkspaceExecutor>,
    request: &StartManagedRuntimeProbeRequest,
) -> Admission {
    let mut ticket = activity
        .admit(Family::ManagedProbe, request.command_id)
        .unwrap();
    let stop = broker.fixture_reserve(request);
    let resources = ticket
        .bind_runtime(
            runtime,
            resources::Scope::ManagedProbe {
                command: request.command_id,
                probe: request.probe_id,
                job: request.job_id,
                revision: request.expected_job_revision,
            },
        )
        .unwrap();
    ticket.begin().unwrap();
    let original = ticket
        .managed_probe(&resources, runtime, broker, workspaces, request, &stop)
        .unwrap();
    original.bind().unwrap();
    original
}
fn joined(task: &Task) -> TaskView {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Ok(view) = task.observe(true) {
            if view.joined.is_some() {
                return view;
            }
        }
        assert!(
            Instant::now() < deadline,
            "original preparation did not join"
        );
        std::thread::yield_now();
    }
}
#[test]
fn retained_outer_thread_and_one_queue_owner_survive_lost_reply_without_repreparation() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let broker = Arc::new(ManagedRuntimeProbeBroker::default());
    let workspaces = WorkspaceExecutor::with_activity(&activity);
    let request = request();
    let original = admission(&runtime, &activity, &broker, &workspaces, &request);
    let task = Arc::clone(&original.task);
    let calls = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&calls);
    let (send, receive) = mpsc::sync_channel(1);
    original
        .spawn(move |run| {
            assert!(run
                .task
                .upgrade()
                .unwrap()
                .state
                .lock()
                .unwrap()
                .handle
                .is_some());
            count.fetch_add(1, Ordering::SeqCst);
            let queue = run.claim_queue()?;
            assert!(run.claim_queue().is_err());
            send.send(queue).unwrap();
            Ok(())
        })
        .unwrap();
    let queue = receive.recv_timeout(Duration::from_secs(3)).unwrap();
    let view = joined(&task);
    assert_eq!(view.queue, QueueState::Claimed);
    assert_eq!(view.state, State::ReturnedRecoveryRequired);
    let duplicate = broker
        .start_retained(
            &activity,
            &workspaces,
            || panic!("duplicate recaptured Inputs"),
            request.clone(),
        )
        .unwrap();
    let duplicate = serde_json::to_value(duplicate).unwrap();
    assert_eq!(
        duplicate["request"],
        serde_json::to_value(&request).unwrap()
    );
    assert_eq!(duplicate["retryableBeforeIntent"], false);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let collection = activity.collect().unwrap();
    let before = collection.observe_managed_probes().unwrap();
    let queue = queue.enter().unwrap();
    queue.returned();
    assert!(collection.revalidate_managed_probes(&before).is_err());
    let after = collection.observe_managed_probes().unwrap();
    assert_eq!(
        after.members[0].view.queue,
        QueueState::ReturnedRecoveryRequired
    );
    assert!(!after.activity.missing_coverage().is_empty());
    collection.revalidate_managed_probes(&after).unwrap();
    assert!(Arc::ptr_eq(task.resources.service(), &f.service));
    assert!(Arc::ptr_eq(task.resources.blobs(), &f.blobs));
}
#[test]
fn dropped_uninvoked_queue_keeps_original_control_and_cannot_be_reminted() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let broker = Arc::new(ManagedRuntimeProbeBroker::default());
    let workspaces = WorkspaceExecutor::with_activity(&activity);
    let request = request();
    let original = admission(&runtime, &activity, &broker, &workspaces, &request);
    let task = Arc::clone(&original.task);
    let (send, receive) = mpsc::sync_channel(1);
    original
        .spawn(move |run| {
            send.send(run.claim_queue()?).unwrap();
            Ok(())
        })
        .unwrap();
    let queued = receive.recv_timeout(Duration::from_secs(3)).unwrap();
    joined(&task);
    drop(queued);
    let view = task.observe(false).unwrap();
    assert_eq!(view.queue, QueueState::LostRecoveryRequired);
    assert!(view.stop);
    assert!(activity
        .admit(Family::ManagedProbe, request.command_id)
        .is_err());
    assert_eq!(
        serde_json::to_value(
            broker
                .start_retained(
                    &activity,
                    &workspaces,
                    || panic!("lost queue reprepared"),
                    request.clone()
                )
                .unwrap()
        )
        .unwrap()["request"],
        serde_json::to_value(&request).unwrap()
    );
}
#[test]
fn resource_or_current_core_replacement_refuses_original_before_start() {
    for change in 0..5 {
        let f = Fixture::new();
        let other = Fixture::new();
        let runtime = f.runtime();
        let activity = NativeActivity::new();
        let broker = Arc::new(ManagedRuntimeProbeBroker::default());
        let workspaces = WorkspaceExecutor::with_activity(&activity);
        let original = admission(&runtime, &activity, &broker, &workspaces, &request());
        let task = Arc::clone(&original.task);
        match change {
            0 => runtime.lock().unwrap().service = Arc::clone(&other.service),
            1 => runtime.lock().unwrap().execution_session = Arc::clone(&other.session),
            2 => runtime.lock().unwrap().blobs = Arc::clone(&other.blobs),
            3 => runtime.lock().unwrap()._application_lock = other.lease.try_clone().unwrap(),
            4 => {
                f.service.begin_execution_lifecycle().unwrap();
            }
            _ => unreachable!(),
        }
        assert!(original
            .spawn(|_| panic!("foreign original prepared probe"))
            .is_err());
        let view = task.observe(false).unwrap();
        assert!(!view.attached);
        assert_eq!(view.state, State::LostRecoveryRequired);
    }
}
#[test]
fn different_workspace_ledger_or_changed_request_cannot_bind_queue_original() {
    for foreign in [false, true] {
        let f = Fixture::new();
        let runtime = f.runtime();
        let activity = NativeActivity::new();
        let other = NativeActivity::new();
        let broker = Arc::new(ManagedRuntimeProbeBroker::default());
        let workspaces = WorkspaceExecutor::with_activity(if foreign { &other } else { &activity });
        let request = request();
        let stop = broker.fixture_reserve(&request);
        let mut ticket = activity
            .admit(Family::ManagedProbe, request.command_id)
            .unwrap();
        let resources = ticket
            .bind_runtime(
                &runtime,
                resources::Scope::ManagedProbe {
                    command: request.command_id,
                    probe: request.probe_id,
                    job: request.job_id,
                    revision: request.expected_job_revision,
                },
            )
            .unwrap();
        ticket.begin().unwrap();
        let mut changed = request.clone();
        if !foreign {
            changed.expected_job_revision += 1;
        }
        assert!(ticket
            .managed_probe(&resources, &runtime, &broker, &workspaces, &changed, &stop)
            .is_err());
        assert!(activity
            .collect()
            .unwrap()
            .observe_managed_probes()
            .is_err());
    }
}
#[test]
fn unavailable_runtime_retains_fixed_slot_before_inputs_and_never_retries_absence() {
    let activity = NativeActivity::new();
    let broker = Arc::new(ManagedRuntimeProbeBroker::default());
    let workspaces = WorkspaceExecutor::with_activity(&activity);
    let request = request();
    let failed = broker
        .start_retained(
            &activity,
            &workspaces,
            || Err("fixture missing startup".into()),
            request.clone(),
        )
        .unwrap();
    let failed = serde_json::to_value(failed).unwrap();
    assert_eq!(failed["live"], false);
    assert_eq!(failed["retryableBeforeIntent"], false);
    let same = broker
        .start_retained(
            &activity,
            &workspaces,
            || panic!("failure reminted Inputs"),
            request.clone(),
        )
        .unwrap();
    assert_eq!(
        serde_json::to_value(same).unwrap()["controlRevision"],
        failed["controlRevision"]
    );
    let mut wrong = request;
    wrong.command_id = Uuid::new_v4();
    assert!(broker
        .start_retained(
            &activity,
            &workspaces,
            || panic!("wrong UUID extracted"),
            wrong
        )
        .is_err());
    assert!(activity
        .collect()
        .unwrap()
        .observe_managed_probes()
        .is_err());
}
#[test]
fn collection_before_preparation_or_during_handoff_refuses_new_callback() {
    let activity = NativeActivity::new();
    let broker = Arc::new(ManagedRuntimeProbeBroker::default());
    let workspaces = WorkspaceExecutor::with_activity(&activity);
    let _collection = activity.collect().unwrap();
    assert!(broker
        .start_retained(
            &activity,
            &workspaces,
            || panic!("closed collection extracted"),
            request()
        )
        .is_err());
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let workspaces = WorkspaceExecutor::with_activity(&activity);
    let original = admission(&runtime, &activity, &broker, &workspaces, &request());
    let task = Arc::clone(&original.task);
    let owner = Arc::clone(&activity);
    assert!(original
        .spawn_with(
            |_| panic!("closed handoff ran callback"),
            move |work| {
                let handle = std::thread::spawn(work);
                drop(owner.collect().unwrap());
                Ok(handle)
            }
        )
        .is_err());
    let view = joined(&task);
    assert!(view.attached && !view.released);
    assert_eq!(view.returned, Some(false));
}
#[test]
fn collection_after_start_refuses_first_queue_and_never_releases_original() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let broker = Arc::new(ManagedRuntimeProbeBroker::default());
    let workspaces = WorkspaceExecutor::with_activity(&activity);
    let original = admission(&runtime, &activity, &broker, &workspaces, &request());
    let task = Arc::clone(&original.task);
    let (enter, entered) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    original
        .spawn(move |run| {
            enter.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(3)).unwrap();
            assert!(run.claim_queue().is_err());
            Ok(())
        })
        .unwrap();
    entered.recv_timeout(Duration::from_secs(3)).unwrap();
    let collection = activity.collect().unwrap();
    release.send(()).unwrap();
    let view = joined(&task);
    assert_eq!(view.queue, QueueState::Unclaimed);
    assert_eq!(view.state, State::ReturnedRecoveryRequired);
    assert!(!collection
        .observe_managed_probes()
        .unwrap()
        .activity
        .missing_coverage()
        .is_empty());
}
#[test]
fn negative_stop_does_not_wait_for_original_runtime_or_dispatch() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let broker = Arc::new(ManagedRuntimeProbeBroker::default());
    let workspaces = WorkspaceExecutor::with_activity(&activity);
    let request = request();
    let original = admission(&runtime, &activity, &broker, &workspaces, &request);
    let task = Arc::clone(&original.task);
    let runtime_lock = runtime.lock().unwrap();
    let blocking = codeswitch_storage::Store::open(
        runtime_lock.application_directory.join("state.db"),
        &[71; 32],
    )
    .unwrap();
    let dispatch = blocking.dispatch_guard().unwrap();
    let response = broker
        .stop(StopManagedRuntimeProbeRequest {
            command_id: Uuid::new_v4(),
            probe_id: request.probe_id,
            job_id: request.job_id,
        })
        .unwrap();
    let response = serde_json::to_value(response).unwrap();
    assert_eq!(response["stopRequested"], true);
    assert_eq!(response["live"], true);
    assert!(task.stop.load(Ordering::Acquire));
    drop(dispatch);
    drop(runtime_lock);
    drop(original);
    assert_eq!(
        task.observe(false).unwrap().state,
        State::LostRecoveryRequired
    );
}
#[test]
fn lost_registration_spawn_or_callback_remains_bound_recovery() {
    for failure in 0..3 {
        let f = Fixture::new();
        let runtime = f.runtime();
        let activity = NativeActivity::new();
        let broker = Arc::new(ManagedRuntimeProbeBroker::default());
        let workspaces = WorkspaceExecutor::with_activity(&activity);
        let original = admission(&runtime, &activity, &broker, &workspaces, &request());
        let task = Arc::clone(&original.task);
        match failure {
            0 => {
                task.bound.store(false, Ordering::Release);
                assert!(original.spawn(|_| panic!("unbound ran")).is_err());
            }
            1 => assert!(original
                .spawn_with(
                    |_| panic!("failed spawn ran"),
                    |_| Err(std::io::Error::other("fixture spawn refused"))
                )
                .is_err()),
            2 => {
                original.spawn(|_| panic!("fixture panic")).unwrap();
                joined(&task);
            }
            _ => unreachable!(),
        }
        let view = task.observe(false).unwrap();
        assert!(view.stop);
        assert_ne!(view.state, State::Held);
    }
}
#[test]
fn returned_outer_and_queued_owner_do_not_retain_a_ledger_cycle() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let broker = Arc::new(ManagedRuntimeProbeBroker::default());
    let workspaces = WorkspaceExecutor::with_activity(&activity);
    let original = admission(&runtime, &activity, &broker, &workspaces, &request());
    let task = Arc::clone(&original.task);
    let weak = Arc::downgrade(&task);
    let stop = Arc::clone(&task.stop);
    let (send, receive) = mpsc::sync_channel(1);
    original
        .spawn(move |run| {
            send.send(run.claim_queue()?).unwrap();
            Ok(())
        })
        .unwrap();
    let queued = receive.recv_timeout(Duration::from_secs(3)).unwrap();
    joined(&task);
    drop(task);
    assert!(weak.upgrade().is_some());
    drop(activity);
    assert!(weak.upgrade().is_none());
    assert!(stop.load(Ordering::Acquire));
    assert!(queued.enter().is_err());
}

struct Teardown(Option<Box<dyn FnOnce()>>);
impl Drop for Teardown {
    fn drop(&mut self) {
        if let Some(done) = self.0.take() {
            done();
        }
    }
}
thread_local! {static TEARDOWN:std::cell::RefCell<Option<Teardown>>=const{std::cell::RefCell::new(None)};}
#[test]
fn original_preparation_tls_teardown_never_joins_under_task_or_ledger_lock() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let broker = Arc::new(ManagedRuntimeProbeBroker::default());
    let workspaces = WorkspaceExecutor::with_activity(&activity);
    let original = admission(&runtime, &activity, &broker, &workspaces, &request());
    let task = Arc::clone(&original.task);
    let (enter, entered) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    original
        .spawn(move |_| {
            TEARDOWN.with(|slot| {
                *slot.borrow_mut() = Some(Teardown(Some(Box::new(move || {
                    let _ = enter.send(());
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
    let joining = std::thread::spawn(move || observer.observe_managed_probes());
    let unlocked = loop {
        if task.state.try_lock().is_ok_and(|s| s.joining) {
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
    assert_eq!(result.unwrap().members[0].view.joined, Some(true));
}
