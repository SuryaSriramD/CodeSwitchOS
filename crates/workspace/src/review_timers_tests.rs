use super::*;
use std::time::Duration;
fn joined(owner: &NativeReviewTimers) {
    let end = Instant::now() + Duration::from_secs(3);
    while !owner.join_finished().unwrap() {
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
}
#[test]
fn original_scope_retains_actual_handle_until_wake_and_outer_join() {
    let owner = NativeReviewTimers::new();
    let scope = owner.enter().unwrap();
    let stop = VolumeCancellation::default();
    let timer =
        ReviewDeadline::new(Instant::now() + Duration::from_secs(30), stop.clone(), None).unwrap();
    assert!(owner.0.lock().unwrap().timers[&1].handle.is_some());
    assert!(!owner.join_finished().unwrap());
    drop(scope);
    assert!(!owner.join_finished().unwrap());
    drop(timer);
    joined(&owner);
    assert!(!stop.is_cancelled());
}
#[test]
fn timeout_only_signals_exact_original_and_cannot_reenter_or_rearm() {
    let owner = NativeReviewTimers::new();
    let scope = owner.enter().unwrap();
    assert!(owner.enter().is_err());
    assert!(NativeReviewTimers::new().enter().is_err());
    let stop = VolumeCancellation::default();
    let other = VolumeCancellation::default();
    let requested = Arc::new(AtomicBool::new(false));
    let timer =
        ReviewDeadline::new(Instant::now(), stop.clone(), Some(Arc::clone(&requested))).unwrap();
    let end = Instant::now() + Duration::from_secs(3);
    while !stop.is_cancelled() {
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
    assert!(requested.load(Ordering::Acquire));
    assert!(!other.is_cancelled());
    drop(timer);
    drop(scope);
    joined(&owner);
    assert!(owner.enter().is_err());
}
#[test]
fn unwind_wakes_but_never_joins_under_original_inner_mutex() {
    let owner = NativeReviewTimers::new();
    let inner = Mutex::new(());
    let result = std::panic::catch_unwind(|| {
        let _scope = owner.enter().unwrap();
        let _guard = inner.lock().unwrap();
        let _timer = ReviewDeadline::new(
            Instant::now() + Duration::from_secs(30),
            VolumeCancellation::default(),
            None,
        )
        .unwrap();
        panic!("fixture unwind");
    });
    assert!(result.is_err());
    let state = owner.0.lock().unwrap();
    assert!(state.timers[&1].owner_dropped);
    assert!(state.timers[&1].joined.is_none());
    drop(state);
    joined(&owner);
}
#[test]
fn bounded_original_timer_count_refuses_without_untracked_fallback() {
    let owner = NativeReviewTimers::new();
    let scope = owner.enter().unwrap();
    let mut timers = Vec::new();
    for _ in 0..MAX_TIMERS {
        timers.push(
            ReviewDeadline::new(
                Instant::now() + Duration::from_secs(30),
                VolumeCancellation::default(),
                None,
            )
            .unwrap(),
        );
    }
    assert!(ReviewDeadline::new(Instant::now(), VolumeCancellation::default(), None).is_err());
    assert_eq!(owner.0.lock().unwrap().timers.len(), MAX_TIMERS);
    drop(timers);
    drop(scope);
    joined(&owner);
}

#[test]
fn fixed_outer_drain_joins_only_closed_and_owner_dropped_original_timers() {
    let owner = NativeReviewTimers::new();
    let scope = owner.enter().unwrap();
    let stop = VolumeCancellation::default();
    let timer =
        ReviewDeadline::new(Instant::now() + Duration::from_secs(30), stop.clone(), None).unwrap();
    assert!(!owner.join_after_original().unwrap());
    drop(scope);
    assert!(!owner.join_after_original().unwrap());
    drop(timer);
    assert!(owner.join_after_original().unwrap());
    let state = owner.0.lock().unwrap();
    assert_eq!(state.timers.len(), 1);
    let original = state.timers.get(&1).unwrap();
    assert!(original.handle.is_none() && original.joined == Some(true) && !original.joining);
    assert!(!stop.is_cancelled());
    drop(state);
    assert!(owner.join_after_original().unwrap());
}
#[test]
fn missing_original_timer_handle_never_becomes_a_successful_outer_drain() {
    let owner = NativeReviewTimers::new();
    let scope = owner.enter().unwrap();
    let timer = ReviewDeadline::new(
        Instant::now() + Duration::from_secs(30),
        VolumeCancellation::default(),
        None,
    )
    .unwrap();
    drop(timer);
    drop(scope);
    let missing = owner
        .0
        .lock()
        .unwrap()
        .timers
        .get_mut(&1)
        .unwrap()
        .handle
        .take()
        .unwrap();
    missing.join().unwrap(); // Fixture cleanup cannot create retained native proof.
    assert!(!owner.join_after_original().unwrap());
    assert!(owner.0.lock().unwrap().timers[&1].joined.is_none());
}
