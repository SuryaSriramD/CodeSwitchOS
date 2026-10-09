//! Real retained threads and disposable Store/paired application locks; no
//! provider probe, real runtime startup, or user profile is opened by these tests.
use super::super::resources::tests::Fixture;
use super::*;
use codeswitch_orchestrator::runtime_evidence::InspectionState;
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

fn request() -> InspectCodexRuntimeRequest {
    InspectCodexRuntimeRequest {
        command_id: Uuid::new_v4(),
    }
}
fn admission(
    f: &Fixture,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    activity: &Arc<NativeActivity>,
    broker: &Arc<RuntimeInspectionBroker>,
    request: &InspectCodexRuntimeRequest,
) -> Admission {
    assert!(Arc::ptr_eq(&runtime.lock().unwrap().service, &f.service));
    match prepare(activity, broker, request, || Ok(Arc::clone(runtime))).unwrap() {
        Prepared::New(admission) => admission,
        Prepared::Existing(_) => panic!("original unexpectedly existed"),
    }
}
fn result(run: &Run) -> InspectionResult {
    run.broker.inspect_with(
        run.resources.service(),
        run.resources.session(),
        &run.request()?,
        || None,
    )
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
            "original inspection did not return and join"
        );
        std::thread::yield_now();
    }
}
fn poll(reply: &mut Reply) -> Poll<InspectionResult> {
    Pin::new(reply).poll(&mut Context::from_waker(Waker::noop()))
}
#[test]
fn dropped_ipc_reply_retains_actual_task_resources_and_exact_result_without_reprobe() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let broker = Arc::new(RuntimeInspectionBroker::default());
    let request = request();
    let admission = admission(&f, &runtime, &activity, &broker, &request);
    let task = Arc::clone(&admission.task);
    let calls = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&calls);
    let (entered, ready) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let mut reply = admission
        .spawn(move |run| {
            let task = run.task.upgrade().unwrap();
            assert!(task.state.lock().unwrap().handle.is_some());
            assert!(Arc::ptr_eq(&run.resources, &task.resources));
            count.fetch_add(1, Ordering::SeqCst);
            entered.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(3)).unwrap();
            result(run)
        })
        .unwrap();
    ready.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(poll(&mut reply).is_pending());
    drop(reply); // Lost original IPC response does not drop/cancel the thread.
    let duplicate =
        match prepare(&activity, &broker, &request, || Ok(Arc::clone(&runtime))).unwrap() {
            Prepared::Existing(task) => task,
            _ => panic!("duplicate scheduled a second original"),
        };
    assert!(Arc::ptr_eq(&task, &duplicate));
    assert!(duplicate.recover().is_err());
    let collection = activity.collect().unwrap();
    let before = collection.observe_runtime_inspections().unwrap();
    assert_eq!(before.members[0].view.state, State::Held);
    release.send(()).unwrap();
    assert_eq!(joined(&task).state, State::ReturnedRecoveryRequired);
    let saved = duplicate.recover().unwrap();
    assert_eq!(saved.command_id, request.command_id);
    assert_eq!(saved.state, InspectionState::Failed);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(collection.revalidate_runtime_inspections(&before).is_err());
    let observed = collection.observe_runtime_inspections().unwrap();
    assert!(!observed.activity.missing_coverage().is_empty());
    collection
        .revalidate_runtime_inspections(&observed)
        .unwrap();
    assert!(Arc::ptr_eq(task.resources.service(), &f.service));
    assert!(Arc::ptr_eq(task.resources.blobs(), &f.blobs));
    assert!(activity
        .admit(Family::RuntimeInspection, request.command_id)
        .is_err());
}
#[test]
fn wrong_nil_reused_or_foreign_broker_identity_cannot_substitute_an_original() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let broker = Arc::new(RuntimeInspectionBroker::default());
    let request = request();
    let mut ticket = activity
        .admit(Family::RuntimeInspection, request.command_id)
        .unwrap();
    let resources = ticket
        .bind_runtime(
            &runtime,
            Scope::RuntimeInspection {
                command: request.command_id,
            },
        )
        .unwrap();
    ticket.begin().unwrap();
    assert!(ticket
        .inspection_task(&resources, &runtime, &broker, &self::request())
        .is_err());
    assert!(prepare(&activity, &broker, &request, || Ok(Arc::clone(&runtime))).is_err());
    assert!(prepare(
        &activity,
        &broker,
        &InspectCodexRuntimeRequest {
            command_id: Uuid::nil()
        },
        || panic!("nil extracted resources")
    )
    .is_err());
    let request2 = self::request();
    let admission = admission(&f, &runtime, &activity, &broker, &request2);
    let task = Arc::clone(&admission.task);
    drop(admission);
    assert!(prepare(
        &activity,
        &Arc::new(RuntimeInspectionBroker::default()),
        &request2,
        || Ok(Arc::clone(&runtime))
    )
    .is_err());
    assert!(task.recover().is_err()); // All-absent original stays lost, never prepare.
    assert_eq!(
        task.observe(false).unwrap().state,
        State::LostRecoveryRequired
    );
}
#[test]
fn replacement_service_core_blob_or_base_refuses_before_original_worker_start() {
    for change in 0..5 {
        let f = Fixture::new();
        let other = Fixture::new();
        let runtime = f.runtime();
        let activity = NativeActivity::new();
        let broker = Arc::new(RuntimeInspectionBroker::default());
        let request = request();
        let admission = admission(&f, &runtime, &activity, &broker, &request);
        let task = Arc::clone(&admission.task);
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
        assert!(admission
            .spawn(|_| panic!("replacement must not run probe"))
            .is_err());
        assert!(!task.observe(false).unwrap().thread_attached);
        assert_eq!(
            task.observe(false).unwrap().state,
            State::LostRecoveryRequired
        );
        assert!(prepare(&activity, &broker, &request, || Ok(Arc::clone(&runtime))).is_err());
    }
}
#[test]
fn foreign_runtime_container_and_selected_lease_loss_are_not_current_binding() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let broker = Arc::new(RuntimeInspectionBroker::default());
    let request = request();
    let admission = admission(&f, &runtime, &activity, &broker, &request);
    assert!(prepare(&activity, &broker, &request, || Ok(f.runtime())).is_err());
    {
        let mut runtime = runtime.lock().unwrap();
        let ApplicationLockLease::Retained { selected, .. } = &mut runtime._application_lock else {
            panic!("typed fixture")
        };
        *selected = None;
    }
    assert!(admission
        .spawn(|_| panic!("selection loss launched inspection"))
        .is_err());
}
#[test]
fn start_failure_and_closed_registration_keep_original_unavailable() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let broker = Arc::new(RuntimeInspectionBroker::default());
    let request = request();
    let admission = admission(&f, &runtime, &activity, &broker, &request);
    let task = Arc::clone(&admission.task);
    assert!(admission
        .spawn_with(
            |_| panic!("failed spawn ran"),
            |work| {
                drop(work);
                Err(std::io::Error::other("fixture spawn refusal"))
            }
        )
        .is_err());
    assert_eq!(
        task.observe(false).unwrap().state,
        State::LostRecoveryRequired
    );
    assert!(!task.observe(false).unwrap().thread_attached);
    assert!(task.recover().is_err());
    let collection = activity.collect().unwrap();
    assert!(prepare(&activity, &broker, &self::request(), || panic!(
        "closed collection extracted resources"
    ))
    .is_err());
    assert!(!collection
        .observe_runtime_inspections()
        .unwrap()
        .activity
        .missing_coverage()
        .is_empty());
}
#[test]
fn collection_closing_after_spawn_keeps_original_handle_but_never_releases_start() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let broker = Arc::new(RuntimeInspectionBroker::default());
    let admission = admission(&f, &runtime, &activity, &broker, &request());
    let task = Arc::clone(&admission.task);
    let mut collection = None;
    assert!(admission
        .spawn_with(
            |_| panic!("failed registration released probe"),
            |work| {
                let handle = std::thread::spawn(work);
                collection = Some(activity.collect().unwrap());
                Ok(handle)
            }
        )
        .is_err());
    let view = joined(&task);
    assert!(view.thread_attached);
    assert!(!view.start_released);
    assert_eq!(view.state, State::ReturnedRecoveryRequired);
    assert!(collection.unwrap().observe_runtime_inspections().is_ok());
}
#[test]
fn registration_failure_before_runtime_extraction_is_sticky_and_never_reminted() {
    let activity = NativeActivity::new();
    let broker = Arc::new(RuntimeInspectionBroker::default());
    let request = request();
    assert!(prepare(&activity, &broker, &request, || Err(
        "fixture unavailable runtime".into()
    ))
    .is_err());
    assert!(prepare(&activity, &broker, &request, || panic!(
        "lost original extracted again"
    ))
    .is_err());
    let collection = activity.collect().unwrap();
    assert_eq!(
        collection.observe().unwrap().entries()[0].state,
        State::LostRecoveryRequired
    );
    assert!(collection.observe_runtime_inspections().is_err()); // Not falsely empty.
}
#[test]
fn callback_panic_and_ordinary_return_keep_recovery_even_after_actual_join() {
    for panic in [true, false] {
        let f = Fixture::new();
        let runtime = f.runtime();
        let activity = NativeActivity::new();
        let broker = Arc::new(RuntimeInspectionBroker::default());
        let request = request();
        let admission = admission(&f, &runtime, &activity, &broker, &request);
        let task = Arc::clone(&admission.task);
        let mut reply = admission
            .spawn(move |run| {
                assert!(!panic, "fixture callback unwind");
                result(run)
            })
            .unwrap();
        let view = joined(&task);
        assert_eq!(view.state, State::ReturnedRecoveryRequired);
        assert!(matches!(poll(&mut reply), Poll::Ready(value) if value.is_err() == panic));
        assert!(activity
            .admit(Family::RuntimeInspection, request.command_id)
            .is_err());
        assert!(!activity
            .collect()
            .unwrap()
            .observe_runtime_inspections()
            .unwrap()
            .activity
            .missing_coverage()
            .is_empty());
    }
}
#[test]
fn completed_result_cannot_be_recovered_under_replaced_service_or_new_core() {
    for change in 0..2 {
        let f = Fixture::new();
        let other = Fixture::new();
        let runtime = f.runtime();
        let activity = NativeActivity::new();
        let broker = Arc::new(RuntimeInspectionBroker::default());
        let request = request();
        let admission = admission(&f, &runtime, &activity, &broker, &request);
        let task = Arc::clone(&admission.task);
        let reply = admission.spawn(result).unwrap();
        joined(&task);
        drop(reply);
        match change {
            0 => runtime.lock().unwrap().service = Arc::clone(&other.service),
            1 => {
                f.service.begin_execution_lifecycle().unwrap();
            }
            _ => unreachable!(),
        }
        assert!(task.recover().is_err());
        assert!(task.observe(false).unwrap().callback_returned);
    }
}
#[test]
fn original_native_resources_do_not_cycle_through_thread_or_reply() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let broker = Arc::new(RuntimeInspectionBroker::default());
    let request = request();
    let admission = admission(&f, &runtime, &activity, &broker, &request);
    let task = Arc::clone(&admission.task);
    let weak = Arc::downgrade(&task);
    let reply = admission.spawn(result).unwrap();
    joined(&task);
    drop(reply);
    drop(task);
    assert!(weak.upgrade().is_some());
    drop(activity);
    assert!(weak.upgrade().is_none());
}

#[test]
fn historical_pending_and_completed_records_never_recreate_a_native_probe() {
    for pending in [false, true] {
        let f = Fixture::new();
        let runtime = f.runtime();
        let activity = NativeActivity::new();
        let broker = Arc::new(RuntimeInspectionBroker::default());
        let request = request();
        if pending {
            // A saved Pending has no retained native InspectionTicket/worker.
            let original = f
                .service
                .runtime_evidence()
                .prepare(&f.session, &request)
                .unwrap();
            drop(original);
        } else {
            broker
                .inspect_with(&f.service, &f.session, &request, || None)
                .unwrap();
        }
        let admission = admission(&f, &runtime, &activity, &broker, &request);
        let task = Arc::clone(&admission.task);
        assert!(task.saved().unwrap().is_some());
        let saved = task.recover_saved().unwrap();
        assert_eq!(
            saved.state,
            if pending {
                InspectionState::Pending
            } else {
                InspectionState::Failed
            }
        );
        admission.run.complete(Ok(saved.clone()));
        let duplicate = task.recover().unwrap();
        assert_eq!(
            serde_json::to_value(duplicate).unwrap(),
            serde_json::to_value(saved).unwrap()
        );
        let view = task.observe(true).unwrap();
        assert!(
            !view.thread_attached && !view.start_released && view.original_thread_joined.is_none()
        );
        assert_eq!(view.state, State::ReturnedRecoveryRequired);
        assert!(activity
            .admit(Family::RuntimeInspection, request.command_id)
            .is_err());
    }
}
#[test]
fn complete_original_task_retention_is_bounded_and_overflow_remains_unknown() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let broker = Arc::new(RuntimeInspectionBroker::default());
    for _ in 0..RETAINED_LIMIT {
        drop(admission(&f, &runtime, &activity, &broker, &request()));
    }
    let overflow = request();
    assert!(prepare(&activity, &broker, &overflow, || Ok(Arc::clone(&runtime))).is_err());
    assert!(prepare(&activity, &broker, &overflow, || panic!(
        "overflow original cannot retry extraction"
    ))
    .is_err());
    let collection = activity.collect().unwrap();
    assert_eq!(
        collection.observe().unwrap().entries().len(),
        RETAINED_LIMIT + 1
    );
    assert!(collection.observe_runtime_inspections().is_err());
    assert_eq!(
        activity.lock().unwrap().runtime_inspections.len(),
        RETAINED_LIMIT
    );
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
thread_local! {
    static JOIN_UNLOCKED: std::cell::RefCell<Option<mpsc::SyncSender<()>>> = const { std::cell::RefCell::new(None) };
}
pub(super) fn notify_join_unlocked() {
    JOIN_UNLOCKED.with(|slot| {
        if let Some(notify) = slot.borrow_mut().take() {
            let _ = notify.send(());
        }
    });
}
#[test]
fn original_thread_tls_teardown_never_joins_under_task_or_ledger_mutex() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let broker = Arc::new(RuntimeInspectionBroker::default());
    let admission = admission(&f, &runtime, &activity, &broker, &request());
    let task = Arc::clone(&admission.task);
    let (teardown, entered) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let reply = admission
        .spawn(move |run| {
            TEARDOWN.with(|slot| {
                *slot.borrow_mut() = Some(Teardown(Some(Box::new(move || {
                    let _ = teardown.send(());
                    // Bounded exit even if the assertion thread fails; never panic
                    // from a TLS destructor or leave a detached blocked test thread.
                    let _ = wait.recv_timeout(Duration::from_secs(3));
                }))));
            });
            result(run)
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
    let (join_entered, join_ready) = mpsc::sync_channel(1);
    let joining = std::thread::spawn(move || {
        JOIN_UNLOCKED.with(|slot| *slot.borrow_mut() = Some(join_entered));
        observer.observe_runtime_inspections()
    });
    // Do not contend with the observer's deliberate fail-closed try_lock.
    // The signal is emitted only after both real guards drop, before join.
    let signalled = join_ready
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .is_ok();
    let unlocked_join = task.state.try_lock().is_ok_and(|state| state.joining);
    let task_unlocked = task.state.try_lock().is_ok();
    let ledger_unlocked = activity.inner.try_lock().is_ok();
    let _ = release.send(());
    let observed = joining.join().unwrap();
    drop(reply);
    assert!(finished && signalled && unlocked_join && task_unlocked && ledger_unlocked);
    let observed = observed.unwrap();
    assert_eq!(observed.members[0].view.original_thread_joined, Some(true));
    assert_eq!(
        observed.members[0].view.state,
        State::ReturnedRecoveryRequired
    );
}
