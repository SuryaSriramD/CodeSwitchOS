//! Actual saved native originals; response workers never repeat sampling.
use super::*;
use std::{sync::mpsc, task::Wake};
fn join_delivery(task: &candidate_read::Task) {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        if task.joined_deliveries().unwrap_or(false) {
            return;
        }
        assert!(Instant::now() < end, "original delivery did not join");
        std::thread::yield_now();
    }
}
fn boundary(task: &candidate_read::Task) -> (mpsc::Receiver<()>, mpsc::SyncSender<()>) {
    let (entered, wait_entered) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    task.delivery_hooks(
        Some(Box::new(move || {
            entered.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(30)).unwrap();
        })),
        None,
    );
    (wait_entered, release)
}
#[test]
fn actual_delivery_poll_never_enters_runtime_or_store_and_published_reply_is_one_use() {
    let f = Fixture::new();
    let request = candidate(&f);
    let (p, _shutdown) = parent();
    saved(&p, &f, &request);
    let (runtime, _lease) = runtime(&f);
    let activity = NativeActivity::new();
    let original = complete_inspection(&activity, &p, &runtime, &request);
    let task = candidate_read::original(&activity, &original)
        .unwrap()
        .unwrap();
    join_delivery(&task);
    let (entered, release) = boundary(&task);
    let mut response = Box::pin(tracked_reads::status(&activity, &p, &original));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(response.as_mut().poll(&mut cx).is_pending());
    entered.recv_timeout(Duration::from_secs(30)).unwrap();
    {
        let _dispatch = f.store.dispatch_guard().unwrap();
        let _runtime = runtime.lock().unwrap();
        assert!(response.as_mut().poll(&mut cx).is_pending());
    }
    release.send(()).unwrap();
    join_delivery(&task); // actual publication has already happened
    lifecycle(&f.store, request.project_id, "deleting");
    {
        let _dispatch = f.store.dispatch_guard().unwrap();
        let _runtime = runtime.lock().unwrap();
        assert!(
            matches!(response.as_mut().poll(&mut cx), Poll::Ready(Ok(Some(v))) if v.read_id == original.read_id)
        );
    }
    drop(response);
    assert!(read_to_end(tracked_reads::status(&activity, &p, &original)).is_err());
}
#[test]
fn queued_response_refuses_core_lifecycle_and_runtime_drift_without_new_sampling() {
    for change in 0..3 {
        let f = Fixture::new();
        let request = candidate(&f);
        let (p, _shutdown) = parent();
        saved(&p, &f, &request);
        let (runtime, _lease) = runtime(&f);
        let activity = NativeActivity::new();
        let original = complete_inspection(&activity, &p, &runtime, &request);
        let task = candidate_read::original(&activity, &original)
            .unwrap()
            .unwrap();
        join_delivery(&task);
        let repeated = Arc::new(AtomicBool::new(false));
        let recorded = Arc::clone(&repeated);
        *p.reviews.hook.lock().unwrap() = Some(Arc::new(move |point| {
            if point == "readReservationsReleased" {
                recorded.store(true, Ordering::SeqCst);
            }
        }));
        let (entered, release) = boundary(&task);
        let mut response = Box::pin(tracked_reads::status(&activity, &p, &original));
        assert!(response
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        entered.recv_timeout(Duration::from_secs(30)).unwrap();
        match change {
            0 => {
                f.service.begin_execution_lifecycle().unwrap();
            }
            1 => lifecycle(&f.store, request.project_id, "deleting"),
            _ => {
                runtime.lock().unwrap().blobs =
                    Arc::new(BlobStore::open(f._temp.path().join("blobs"), &KEY).unwrap());
            }
        }
        release.send(()).unwrap();
        join_delivery(&task);
        assert!(read_to_end(response).is_err());
        assert!(!repeated.load(Ordering::SeqCst));
        assert!(read_to_end(tracked_reads::stop(&activity, &p, &original)).is_err());
        assert!(task.stop.is_cancelled() && task.requested.load(Ordering::Acquire));
    }
}
#[test]
fn opposing_activity_then_store_gate_refuses_publication_without_waiting_on_activity() {
    let f = Fixture::new();
    let request = candidate(&f);
    let (p, _shutdown) = parent();
    saved(&p, &f, &request);
    let (runtime, _lease) = runtime(&f);
    let activity = NativeActivity::new();
    let original = complete_inspection(&activity, &p, &runtime, &request);
    let task = candidate_read::original(&activity, &original)
        .unwrap()
        .unwrap();
    join_delivery(&task);
    let (entered, waited) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let (inside, reached) = mpsc::sync_channel(1);
    task.delivery_hooks(
        Some(Box::new(move || {
            entered.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(30)).unwrap();
        })),
        Some(Box::new(move || {
            inside.send(()).unwrap();
        })),
    );
    let mut response = Box::pin(tracked_reads::status(&activity, &p, &original));
    assert!(response
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending());
    waited.recv_timeout(Duration::from_secs(30)).unwrap();
    task.with_activity_for_test(|| {
        release.send(()).unwrap();
        reached.recv_timeout(Duration::from_secs(30)).unwrap();
        let _dispatch = f.store.dispatch_guard().unwrap();
        // This acquisition precedes activity release: Store publication must
        // already have refused the actual opposing gate, not waited for it.
    });
    join_delivery(&task);
    assert!(read_to_end(response).is_err());
    assert!(Arc::ptr_eq(
        &task,
        &candidate_read::original(&activity, &original)
            .unwrap()
            .unwrap()
    ));
}
#[test]
fn actual_wake_reenters_store_runtime_and_reply_drop_outside_native_guards() {
    struct Reenter {
        runtime: Arc<Mutex<crate::DesktopRuntime>>,
        store: Store,
        woke: mpsc::SyncSender<bool>,
    }
    impl Wake for Reenter {
        fn wake(self: Arc<Self>) {
            let free = self.runtime.try_lock().is_ok() && self.store.dispatch_guard().is_ok();
            let _ = self.woke.send(free);
        }
    }
    let f = Fixture::new();
    let request = candidate(&f);
    let (p, _shutdown) = parent();
    saved(&p, &f, &request);
    let (runtime, _lease) = runtime(&f);
    let activity = NativeActivity::new();
    let original = complete_inspection(&activity, &p, &runtime, &request);
    let task = candidate_read::original(&activity, &original)
        .unwrap()
        .unwrap();
    join_delivery(&task);
    let (entered, release) = boundary(&task);
    let (woke, wait) = mpsc::sync_channel(1);
    let waker = Waker::from(Arc::new(Reenter {
        runtime: Arc::clone(&runtime),
        store: Store::open(f._temp.path().join("store.db"), &KEY).unwrap(),
        woke,
    }));
    let mut response = Box::pin(tracked_reads::status(&activity, &p, &original));
    assert!(response
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    entered.recv_timeout(Duration::from_secs(30)).unwrap();
    drop(waker);
    release.send(()).unwrap();
    let free = wait.recv_timeout(Duration::from_secs(30)).unwrap();
    join_delivery(&task);
    assert!(free);
    assert!(read_to_end(response).unwrap().is_some());
}
#[test]
fn dropped_delivery_keeps_sampling_identity_and_foreign_broker_cannot_supply_a_cache() {
    let f = Fixture::new();
    let request = candidate(&f);
    let (p, _shutdown) = parent();
    saved(&p, &f, &request);
    let (runtime, _lease) = runtime(&f);
    let activity = NativeActivity::new();
    let original = complete_inspection(&activity, &p, &runtime, &request);
    let task = candidate_read::original(&activity, &original)
        .unwrap()
        .unwrap();
    join_delivery(&task);
    let (entered, release) = boundary(&task);
    let mut response = Box::pin(tracked_reads::status(&activity, &p, &original));
    assert!(response
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending());
    entered.recv_timeout(Duration::from_secs(30)).unwrap();
    drop(response);
    release.send(()).unwrap();
    join_delivery(&task);
    let (foreign, _foreign_shutdown) = parent();
    assert!(read_to_end(tracked_reads::status(&activity, &foreign, &original)).is_err());
    assert!(read_to_end(tracked_reads::status(&activity, &p, &original))
        .unwrap()
        .is_some());
    join_delivery(&task);
    let collection = activity.collect().unwrap();
    assert!(read_to_end(tracked_reads::stop(&activity, &p, &original)).is_err());
    assert!(task.stop.is_cancelled());
    let observed = collection.observe_candidate_reads().unwrap();
    collection.revalidate_candidate_reads(&observed).unwrap();
}
#[test]
fn bounded_delivery_handles_join_consumed_predecessors_without_lifetime_cap() {
    let f = Fixture::new();
    let request = candidate(&f);
    let (p, _shutdown) = parent();
    saved(&p, &f, &request);
    let (runtime, _lease) = runtime(&f);
    let activity = NativeActivity::new();
    let originals: Vec<_> = (0..8)
        .map(|_| complete_inspection(&activity, &p, &runtime, &request))
        .collect();
    for original in &originals {
        join_delivery(
            &candidate_read::original(&activity, original)
                .unwrap()
                .unwrap(),
        );
    }
    let mut replies = Vec::new();
    let mut releases = Vec::new();
    for original in &originals[..7] {
        let task = candidate_read::original(&activity, original)
            .unwrap()
            .unwrap();
        let (entered, release) = boundary(&task);
        let mut reply = Box::pin(tracked_reads::status(&activity, &p, original));
        assert!(reply
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        entered.recv_timeout(Duration::from_secs(30)).unwrap();
        replies.push(reply);
        releases.push(release);
    }
    assert!(read_to_end(tracked_reads::status(&activity, &p, &originals[7])).is_err());
    for ((release, reply), original) in releases.into_iter().zip(replies).zip(&originals[..7]) {
        release.send(()).unwrap();
        let task = candidate_read::original(&activity, original)
            .unwrap()
            .unwrap();
        let end = Instant::now() + Duration::from_secs(30);
        while !task.finished_deliveries() {
            assert!(Instant::now() < end);
            std::thread::yield_now();
        }
        assert!(read_to_end(reply).unwrap().is_some());
    }
    let end = Instant::now() + Duration::from_secs(30);
    for original in &originals[..7] {
        let task = candidate_read::original(&activity, original)
            .unwrap()
            .unwrap();
        while !task.finished_deliveries() {
            assert!(Instant::now() < end);
            std::thread::yield_now();
        }
    }
    // Seven actual finished handles are still unjoined; the eighth slot lets
    // the next real worker join them without a caller-side join or lifetime cap.
    for _ in 0..10 {
        assert!(
            read_to_end(tracked_reads::status(&activity, &p, &originals[7]))
                .unwrap()
                .is_some()
        );
        join_delivery(
            &candidate_read::original(&activity, &originals[7])
                .unwrap()
                .unwrap(),
        );
    }
}

#[test]
fn failed_original_delivery_scheduling_stays_occupied_and_stop_still_signals() {
    let f = Fixture::new();
    let request = candidate(&f);
    let (p, _shutdown) = parent();
    saved(&p, &f, &request);
    let (runtime, _lease) = runtime(&f);
    let activity = NativeActivity::new();
    let original = complete_inspection(&activity, &p, &runtime, &request);
    let task = candidate_read::original(&activity, &original)
        .unwrap()
        .unwrap();
    join_delivery(&task);
    assert!(task.refuse_delivery_schedule(&p).is_err());
    assert!(read_to_end(tracked_reads::status(&activity, &p, &original)).is_err());
    assert!(read_to_end(tracked_reads::stop(&activity, &p, &original)).is_err());
    assert!(task.stop.is_cancelled());
    assert!(Arc::ptr_eq(
        &task,
        &candidate_read::original(&activity, &original)
            .unwrap()
            .unwrap()
    ));
}

#[test]
fn actual_delivery_waker_replacement_and_drop_reenter_only_after_slot_release() {
    struct Probe {
        task: std::sync::Weak<candidate_read::Task>,
        drops: Arc<std::sync::atomic::AtomicUsize>,
        woke: Arc<AtomicBool>,
    }
    impl Wake for Probe {
        fn wake(self: Arc<Self>) {
            self.woke.store(true, Ordering::Release);
        }
    }
    impl Drop for Probe {
        fn drop(&mut self) {
            assert!(self.task.upgrade().unwrap().delivery_locks_free());
            self.drops.fetch_add(1, Ordering::AcqRel);
        }
    }
    let f = Fixture::new();
    let request = candidate(&f);
    let (p, _shutdown) = parent();
    saved(&p, &f, &request);
    let (runtime, _lease) = runtime(&f);
    let activity = NativeActivity::new();
    let original = complete_inspection(&activity, &p, &runtime, &request);
    let task = candidate_read::original(&activity, &original)
        .unwrap()
        .unwrap();
    join_delivery(&task);
    let (entered, release) = boundary(&task);
    let drops = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let woke = Arc::new(AtomicBool::new(false));
    let waker = || {
        Waker::from(Arc::new(Probe {
            task: Arc::downgrade(&task),
            drops: Arc::clone(&drops),
            woke: Arc::clone(&woke),
        }))
    };
    let mut response = Box::pin(tracked_reads::status(&activity, &p, &original));
    let first = waker();
    assert!(response
        .as_mut()
        .poll(&mut Context::from_waker(&first))
        .is_pending());
    drop(first);
    entered.recv_timeout(Duration::from_secs(30)).unwrap();
    let second = waker();
    assert!(response
        .as_mut()
        .poll(&mut Context::from_waker(&second))
        .is_pending());
    drop(second);
    drop(response);
    let dropped = drops.load(Ordering::Acquire);
    release.send(()).unwrap();
    join_delivery(&task);
    assert_eq!(dropped, 2);
    assert!(!woke.load(Ordering::Acquire));
}
#[test]
fn poisoned_activity_after_read_finishes_reply_with_error_and_retains_original() {
    let f = Fixture::new();
    let request = candidate(&f);
    let (p, _shutdown) = parent();
    saved(&p, &f, &request);
    let (runtime, _lease) = runtime(&f);
    let activity = NativeActivity::new();
    let original = complete_inspection(&activity, &p, &runtime, &request);
    let task = candidate_read::original(&activity, &original)
        .unwrap()
        .unwrap();
    join_delivery(&task);
    let (entered, release) = boundary(&task);
    let mut response = Box::pin(tracked_reads::status(&activity, &p, &original));
    assert!(response
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending());
    entered.recv_timeout(Duration::from_secs(30)).unwrap();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        task.with_activity_for_test(|| panic!("fixture lost final ledger custody"));
    }));
    release.send(()).unwrap();
    join_delivery(&task);
    assert!(read_to_end(response).is_err());
    assert!(activity.collect().is_err());
    assert!(p
        .reviews
        .read_view(&original)
        .unwrap()
        .unwrap()
        .result
        .is_some());
}

#[test]
fn actual_failed_worker_joins_remain_charged_after_the_reply_is_consumed() {
    struct FailedWake(mpsc::SyncSender<()>);
    impl Wake for FailedWake {
        fn wake(self: Arc<Self>) {
            self.0.send(()).unwrap();
            panic!("actual response worker Wake failed");
        }
    }
    let f = Fixture::new();
    let request = candidate(&f);
    let (p, _shutdown) = parent();
    saved(&p, &f, &request);
    let (runtime, _lease) = runtime(&f);
    let activity = NativeActivity::new();
    let originals: Vec<_> = (0..8)
        .map(|_| complete_inspection(&activity, &p, &runtime, &request))
        .collect();
    for original in &originals {
        join_delivery(
            &candidate_read::original(&activity, original)
                .unwrap()
                .unwrap(),
        );
    }
    for original in &originals[..7] {
        let task = candidate_read::original(&activity, original)
            .unwrap()
            .unwrap();
        let (entered, release) = boundary(&task);
        let (failed, failure) = mpsc::sync_channel(1);
        let waker = Waker::from(Arc::new(FailedWake(failed)));
        let mut reply = Box::pin(tracked_reads::status(&activity, &p, original));
        assert!(reply
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        entered.recv_timeout(Duration::from_secs(30)).unwrap();
        release.send(()).unwrap();
        failure.recv_timeout(Duration::from_secs(30)).unwrap();
        let end = Instant::now() + Duration::from_secs(30);
        while !task.failed_delivery_joined().unwrap() {
            assert!(
                Instant::now() < end,
                "actual failed response worker did not join"
            );
            std::thread::yield_now();
        }
        // One response was published before the actual Wake panic. Taking it
        // cannot erase the failed native handle observation or its charge.
        assert!(read_to_end(reply).unwrap().is_some());
        assert!(read_to_end(tracked_reads::status(&activity, &p, original)).is_err());
        assert!(Arc::ptr_eq(
            &task,
            &candidate_read::original(&activity, original)
                .unwrap()
                .unwrap(),
        ));
    }
    // No successful finished predecessor exists to earn the eighth progress
    // slot. The seventh failed join must still count after its payload is gone.
    assert!(read_to_end(tracked_reads::status(&activity, &p, &originals[7])).is_err());
}
