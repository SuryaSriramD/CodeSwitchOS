//! Genuine native thread/Store/paired-lock custody; synthetic startup callbacks
//! do not open the user app, run backup, launch children or grant readiness.
use super::super::resources::tests::Fixture;
use super::*;
use crate::startup::{Startup, StartupPhase, StartupStage};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

fn until_joined(collection: &Collection) -> StartupObservation {
    until_joined_before(collection, Instant::now() + Duration::from_secs(3))
}
fn until_joined_before(collection: &Collection, deadline: Instant) -> StartupObservation {
    loop {
        // Publication/return may briefly hold the task mutex. An unavailable
        // observation is never success; retain the original finite deadline.
        match collection.observe_startup_workers() {
            Ok(view)
                if view.workers().all(|v| {
                    v.state != WorkerState::Running && v.state != WorkerState::Unknown
                }) =>
            {
                return view
            }
            _ => {}
        }
        assert!(
            Instant::now() < deadline,
            "original startup did not finish and join"
        );
        std::thread::yield_now();
    }
}
fn start_published(
    f: &Fixture,
    activity: &Arc<NativeActivity>,
    deadline: Instant,
) -> Arc<Startup<()>> {
    let startup = Arc::new(Startup::new());
    let service = Arc::clone(&f.service);
    let session = Arc::clone(&f.session);
    let blobs = Arc::clone(&f.blobs);
    let lease = f.lease.try_clone().unwrap();
    let (published, observed) = mpsc::sync_channel(1);
    startup
        .start_tracked(activity, move |control| {
            control.retain_published(&service, &session, &blobs, &lease)?;
            let _ = published.send(());
            Ok(())
        })
        .unwrap();
    // Closing admission before this exact publication would intentionally
    // reject it. Wait for the actual original write, within the join budget.
    observed
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .unwrap();
    startup
}
#[test]
fn original_handle_is_retained_before_initializer_and_joined_with_actual_published_sources() {
    let f = Fixture::new();
    let owner = NativeActivity::new();
    let (entered, ready) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let startup = Arc::new(Startup::new());
    let expected = Arc::clone(&owner);
    let service = Arc::clone(&f.service);
    let session = Arc::clone(&f.session);
    let blobs = Arc::clone(&f.blobs);
    let lease = f.lease.try_clone().unwrap();
    let status = startup
        .start_tracked(&owner, move |control| {
            let task = expected
                .lock()
                .unwrap()
                .startup_workers
                .get(&control.original_id()?)
                .cloned()
                .unwrap();
            assert!(task.state.lock().unwrap().handle.is_some());
            control.retain_published(&service, &session, &blobs, &lease)?;
            entered.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(3)).unwrap();
            Ok(())
        })
        .unwrap();
    ready.recv_timeout(Duration::from_secs(3)).unwrap();
    let collection = owner.collect().unwrap();
    let observed = collection.observe_startup_workers().unwrap();
    assert_eq!(
        observed.workers().next().unwrap().state,
        WorkerState::Running
    );
    assert!(!observed.all_joined_and_published());
    assert_eq!(
        observed.workers().next().unwrap().original,
        status.progress.unwrap().attempt_id
    );
    release.send(()).unwrap();
    let joined = until_joined(&collection);
    assert!(joined.all_joined_and_published());
    assert!(collection.revalidate_startup_workers(&observed).is_err());
    collection.revalidate_startup_workers(&joined).unwrap();
    assert_eq!(startup.status().unwrap().phase, StartupPhase::Ready);
    let sources =
        &joined.activity.resources[&(Family::Startup, joined.workers().next().unwrap().original)];
    assert!(Arc::ptr_eq(sources.service(), &f.service));
    assert!(Arc::ptr_eq(sources.session(), &f.session));
    assert!(Arc::ptr_eq(sources.blobs(), &f.blobs));
    assert!(!joined.activity.missing_coverage().is_empty());
}
#[test]
fn ready_without_original_published_sources_is_still_recovery_only() {
    let owner = NativeActivity::new();
    let startup = Arc::new(Startup::<()>::new());
    startup.start_tracked(&owner, |_| Ok(())).unwrap();
    let collection = owner.collect().unwrap();
    let joined = until_joined(&collection);
    assert_eq!(startup.status().unwrap().phase, StartupPhase::Ready);
    assert_eq!(
        joined.workers().next().unwrap().state,
        WorkerState::JoinedRecoveryRequired
    );
    assert!(!joined.all_joined_and_published());
}
#[test]
fn failed_or_panicked_initializer_never_becomes_published_from_phase_or_thread_exit() {
    for panics in [false, true] {
        let owner = NativeActivity::new();
        let startup = Arc::new(Startup::<()>::new());
        startup
            .start_tracked(&owner, move |_| {
                if panics {
                    panic!("disposable startup failure");
                }
                Err("failed before publication".into())
            })
            .unwrap();
        let collection = owner.collect().unwrap();
        let joined = until_joined(&collection);
        assert_eq!(startup.status().unwrap().phase, StartupPhase::Failed);
        assert!(!joined.all_joined_and_published());
    }
}
#[test]
fn collection_closes_new_startup_before_any_initializer_or_handle() {
    let owner = NativeActivity::new();
    let collection = owner.collect().unwrap();
    let startup = Arc::new(Startup::<()>::new());
    assert!(startup
        .start_tracked(&owner, |_| panic!("closed admission must not spawn"))
        .is_err());
    let empty = collection.observe_startup_workers().unwrap();
    assert_eq!(empty.workers().count(), 0);
    assert_eq!(startup.status().unwrap().phase, StartupPhase::Choice);
    assert!(owner.lock().unwrap().startup_workers.is_empty());
}
#[test]
fn original_negative_control_does_not_wait_for_held_task_or_collection() {
    let owner = NativeActivity::new();
    let startup = Arc::new(Startup::<()>::new());
    let (entered, ready) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let status = startup
        .start_tracked(&owner, move |control| {
            control.stage(StartupStage::BackingUp)?;
            entered.send(control.clone()).unwrap();
            wait.recv_timeout(Duration::from_secs(3)).unwrap();
            control.stage(StartupStage::Migrating)?;
            panic!("cancelled startup cannot migrate")
        })
        .unwrap();
    let control = ready.recv_timeout(Duration::from_secs(3)).unwrap();
    let id = status.progress.unwrap().attempt_id;
    let task = owner.lock().unwrap().startup_workers[&id].clone();
    let collection = owner.collect().unwrap();
    let held = task.state.lock().unwrap();
    startup.cancel(status.attempt, id).unwrap();
    assert!(control.stop_token().is_cancelled());
    assert!(collection.observe_startup_workers().is_err());
    drop(held);
    release.send(()).unwrap();
    assert!(!until_joined(&collection).all_joined_and_published());
}
#[test]
fn lost_original_ticket_retains_actual_thread_and_never_counts_as_empty() {
    let owner = NativeActivity::new();
    let startup = Arc::new(Startup::<()>::new());
    let (entered, ready) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let status = startup
        .start_tracked(&owner, move |control| {
            entered.send(control).unwrap();
            wait.recv_timeout(Duration::from_secs(3)).unwrap();
            Ok(())
        })
        .unwrap();
    let control = ready.recv_timeout(Duration::from_secs(3)).unwrap();
    let original = status.progress.unwrap().attempt_id;
    // Disposable one-sided metadata loss is not a replacement task/receipt.
    {
        let mut inner = owner.lock().unwrap();
        next(&mut inner).unwrap();
        inner
            .entries
            .get_mut(&(Family::Startup, original))
            .unwrap()
            .state = State::LostRecoveryRequired;
    }
    let collection = owner.collect().unwrap();
    let observed = collection.observe_startup_workers().unwrap();
    assert_eq!(
        observed.workers().next().unwrap().state,
        WorkerState::Unknown
    );
    assert!(!observed.all_joined_and_published());
    assert!(owner.lock().unwrap().startup_workers[&original]
        .state
        .lock()
        .unwrap()
        .handle
        .is_some());
    control.stop_token().cancel();
    release.send(()).unwrap();
}
#[test]
fn raw_startup_ticket_or_missing_task_cannot_prove_complete_registered_worker_coverage() {
    let owner = NativeActivity::new();
    let mut metadata = owner.admit(Family::Startup, Uuid::new_v4()).unwrap();
    metadata.begin().unwrap();
    let collection = owner.collect().unwrap();
    assert!(collection.observe_startup_workers().is_err());
}
#[test]
fn original_published_resources_cannot_be_rebound_to_foreign_objects() {
    let first = Fixture::new();
    let other = Fixture::new();
    let owner = NativeActivity::new();
    let startup = Arc::new(Startup::<()>::new());
    let (entered, ready) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    startup
        .start_tracked(&owner, move |control| {
            entered.send(control).unwrap();
            wait.recv_timeout(Duration::from_secs(3)).unwrap();
            Ok(())
        })
        .unwrap();
    let control = ready.recv_timeout(Duration::from_secs(3)).unwrap();
    control
        .retain_published(&first.service, &first.session, &first.blobs, &first.lease)
        .unwrap();
    assert!(control
        .retain_published(&other.service, &other.session, &other.blobs, &other.lease)
        .is_err());
    release.send(()).unwrap();
    let collection = owner.collect().unwrap();
    assert!(until_joined(&collection).all_joined_and_published());
}
#[test]
fn published_owner_survives_lost_runtime_reply_without_activity_cycle() {
    let f = Fixture::new();
    let owner = NativeActivity::new();
    let weak = Arc::downgrade(&owner);
    let deadline = Instant::now() + Duration::from_secs(3);
    let startup = start_published(&f, &owner, deadline);
    let collection = owner.collect().unwrap();
    let joined = until_joined_before(&collection, deadline);
    drop(startup);
    assert!(joined.all_joined_and_published());
    collection.revalidate_startup_workers(&joined).unwrap();
    drop(joined);
    drop(collection);
    drop(owner);
    assert!(weak.upgrade().is_none());
}
#[test]
fn task_poison_and_foreign_collection_refuse_instead_of_reporting_absence() {
    let f = Fixture::new();
    let owner = NativeActivity::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    let _startup = start_published(&f, &owner, deadline);
    let collection = owner.collect().unwrap();
    let joined = until_joined_before(&collection, deadline);
    let foreign = NativeActivity::new();
    let foreign_collection = foreign.collect().unwrap();
    assert!(foreign_collection
        .revalidate_startup_workers(&joined)
        .is_err());
    let task = Arc::clone(&joined.members[0].task);
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _held = task.state.lock().unwrap();
        panic!("disposable task poison");
    }));
    assert!(collection.observe_startup_workers().is_err());
    assert!(collection.revalidate_startup_workers(&joined).is_err());
}

#[test]
fn failure_after_publication_retains_sources_without_joined_publication_success() {
    let f = Fixture::new();
    let owner = NativeActivity::new();
    let startup = Arc::new(Startup::<()>::new());
    let service = Arc::clone(&f.service);
    let session = Arc::clone(&f.session);
    let blobs = Arc::clone(&f.blobs);
    let lease = f.lease.try_clone().unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    let (published, observed) = mpsc::sync_channel(1);
    startup
        .start_tracked(&owner, move |control| {
            control.retain_published(&service, &session, &blobs, &lease)?;
            let _ = published.send(());
            Err("original recovery handoff failed".into())
        })
        .unwrap();
    observed
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .unwrap();
    let collection = owner.collect().unwrap();
    let joined = until_joined_before(&collection, deadline);
    assert!(!joined.all_joined_and_published());
    let original = joined.workers().next().unwrap().original;
    assert!(Arc::ptr_eq(
        joined.activity.resources[&(Family::Startup, original)].service(),
        &f.service
    ));
    assert_eq!(startup.status().unwrap().phase, StartupPhase::Failed);
}
#[test]
fn missing_original_handle_is_unknown_even_after_successful_native_publication() {
    let f = Fixture::new();
    let owner = NativeActivity::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    let startup = start_published(&f, &owner, deadline);
    let task = loop {
        let task = owner
            .lock()
            .unwrap()
            .startup_workers
            .values()
            .next()
            .cloned()
            .unwrap();
        if task
            .state
            .lock()
            .unwrap()
            .handle
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
        {
            break task;
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    };
    // Disposable one-sided native custody loss, not a public adoption path.
    let handle = task.state.lock().unwrap().handle.take().unwrap();
    drop(handle);
    let collection = owner.collect().unwrap();
    let view = collection.observe_startup_workers().unwrap();
    assert_eq!(startup.status().unwrap().phase, StartupPhase::Ready);
    assert_eq!(view.workers().next().unwrap().state, WorkerState::Unknown);
    assert!(!view.all_joined_and_published());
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
thread_local! { static JOIN_BOUNDARY: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) }; }
pub(super) fn after_native_join() {
    JOIN_BOUNDARY.with(|slot| {
        if let Some(boundary) = slot.borrow_mut().take() {
            boundary();
        }
    });
}

#[test]
fn actual_join_result_survives_task_lock_contention_before_ledger_publication() {
    let f = Fixture::new();
    let owner = NativeActivity::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    let _startup = start_published(&f, &owner, deadline);
    let collection = Arc::new(owner.collect().unwrap());
    let task = owner
        .lock()
        .unwrap()
        .startup_workers
        .values()
        .next()
        .unwrap()
        .clone();
    while !task
        .state
        .lock()
        .unwrap()
        .handle
        .as_ref()
        .unwrap()
        .is_finished()
    {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    let (joined, ready) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let (done, outcome) = mpsc::sync_channel(1);
    let observed = Arc::clone(&collection);
    let observer = std::thread::spawn(move || {
        JOIN_BOUNDARY.with(|slot| {
            *slot.borrow_mut() = Some(Box::new(move || {
                joined.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(3)).unwrap();
            }))
        });
        let result = observed.observe_startup_workers();
        let _ = done.send(result);
    });
    ready.recv_timeout(Duration::from_secs(3)).unwrap();
    let held = task.state.lock().unwrap();
    assert!(held.handle.is_none());
    assert!(held.joining);
    assert!(held.joined.is_none());
    release.send(()).unwrap();
    assert!(outcome
        .recv_timeout(Duration::from_secs(3))
        .unwrap()
        .is_err());
    observer.join().unwrap();
    assert_eq!(task.native_join.load(Ordering::Acquire), 1);
    drop(held);
    let recovered = collection.observe_startup_workers().unwrap();
    assert!(recovered.all_joined_and_published());
    collection.revalidate_startup_workers(&recovered).unwrap();
    assert_eq!(owner.lock().unwrap().startup_workers.len(), 1);
    assert_eq!(task.state.lock().unwrap().joined, Some(true));
}

#[test]
fn startup_thread_teardown_does_not_hold_task_or_ledger_mutex() {
    let owner = NativeActivity::new();
    let startup = Arc::new(Startup::<()>::new());
    let (teardown, entered) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let (finished, completion) = mpsc::sync_channel(1);
    startup
        .start_tracked(&owner, move |_| {
            TEARDOWN.with(|slot| {
                *slot.borrow_mut() = Some(Teardown(Some(Box::new(move || {
                    // A failed main-thread assertion must remain an ordinary
                    // test failure, never a second panic in a TLS destructor.
                    let _ = teardown.send(());
                    let released = wait.recv_timeout(Duration::from_secs(3)).is_ok();
                    let _ = finished.send(released);
                }))))
            });
            Ok(())
        })
        .unwrap();
    entered.recv_timeout(Duration::from_secs(3)).unwrap();
    let task = Arc::clone(
        owner
            .lock()
            .unwrap()
            .startup_workers
            .values()
            .next()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    let collection = Arc::new(owner.collect().unwrap());
    let observer = Arc::clone(&collection);
    let (observed, observation) = mpsc::sync_channel(1);
    let joined = std::thread::spawn(move || {
        loop {
            // The main thread intentionally inspects the task's try-lock while
            // this observer starts. Contention is unavailable, never a joined
            // result; retry only this read within the same original deadline.
            let result = observer.observe_startup_workers();
            if result.is_ok() || Instant::now() >= deadline {
                let _ = observed.send(result);
                break;
            }
            std::thread::yield_now();
        }
    });
    // Rust may report is_finished either before or after TLS cleanup. Exercise
    // the actual observer in both cases: it may join without the mutexes, or
    // return an unsettled observation retaining the original native handle.
    let mut before_release = None;
    loop {
        if let Ok(result) = observation.try_recv() {
            let value = result.unwrap();
            assert!(value
                .workers()
                .all(|worker| matches!(worker.state, WorkerState::Running | WorkerState::Unknown)));
            assert!(!value.all_joined_and_published());
            let state = task.state.try_lock().unwrap();
            assert!(state.handle.is_some());
            assert!(state.joined.is_none());
            before_release = Some(value);
            break;
        }
        if task.state.try_lock().is_ok_and(|state| state.joining) {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert!(owner.inner.try_lock().is_ok());
    assert!(task.state.try_lock().is_ok());
    release.send(()).unwrap();
    assert!(completion.recv_timeout(Duration::from_secs(3)).unwrap());
    joined.join().unwrap();
    let observed = if before_release.is_some() {
        until_joined(&collection)
    } else {
        observation
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .unwrap()
    };
    assert_eq!(
        observed.workers().next().unwrap().state,
        WorkerState::JoinedRecoveryRequired
    );
    assert!(!collection.startup_workers_joined(&observed).unwrap());
}
