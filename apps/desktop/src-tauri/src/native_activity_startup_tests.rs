//! Synthetic initializer callbacks only; no Store, child process or app opening.
use super::*;
use crate::native_activity::{Family, NativeActivity, State};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[test]
fn closed_native_epoch_refuses_startup_before_initializer_or_phase_change() {
    let startup = Arc::new(Startup::<()>::new());
    let activity = NativeActivity::new();
    let collection = activity.collect().unwrap();
    assert!(startup
        .start_tracked(&activity, |_| panic!("must not initialize"))
        .is_err());
    assert_eq!(startup.status().unwrap().phase, StartupPhase::Choice);
    assert!(collection.observe().unwrap().entries().is_empty());
}

#[test]
fn original_startup_ticket_survives_lost_reply_and_blocks_capture_until_return() {
    let startup = Arc::new(Startup::<()>::new());
    let activity = NativeActivity::new();
    let (entered, began) = mpsc::sync_channel(1);
    let (release, waiting) = mpsc::sync_channel(1);
    let status = startup
        .start_tracked(&activity, move |_| {
            entered.send(()).unwrap();
            waiting.recv_timeout(Duration::from_secs(2)).unwrap();
            Ok(())
        })
        .unwrap();
    let original = status.progress.unwrap().attempt_id;
    began.recv_timeout(Duration::from_secs(2)).unwrap();
    // A retry only returns the existing attempt; it cannot mint another ticket.
    startup
        .start_tracked(&activity, |_| panic!("duplicate initializer"))
        .unwrap();
    let collection = activity.collect().unwrap();
    let observed = collection.observe().unwrap();
    assert_eq!(observed.entries().len(), 1);
    assert_eq!(observed.entries()[0].original, original);
    assert_eq!(observed.entries()[0].family, Family::Startup);
    assert_eq!(observed.entries()[0].state, State::Held);
    release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if collection.observe().unwrap().entries()[0].state == State::ReturnedRecoveryRequired {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert!(collection.revalidate(&observed).is_err());
    assert_eq!(startup.status().unwrap().phase, StartupPhase::Ready);
    // Ready is not child/resource settlement or complete live-family coverage.
    assert!(!collection.observe().unwrap().missing_coverage().is_empty());
}
