//! Shared regressions instantiated against each real consent family's private
//! Task and Outcome. Loaded once; no duplicate source-module registration.
macro_rules! consent_join_regressions {
    () => {
use super::*;
struct Cleanup(mpsc::SyncSender<()>, mpsc::Receiver<()>);
impl Drop for Cleanup {
    fn drop(&mut self) {
        self.0.send(()).unwrap();
        self.1.recv_timeout(Duration::from_secs(5)).unwrap();
    }
}
thread_local! {static CLEANUP: std::cell::RefCell<Option<Cleanup>>=const{std::cell::RefCell::new(None)};}
#[test]
fn status_list_and_stop_return_before_original_consent_tls_teardown() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let runtime = f.runtime();
    let setup_id = setup(&activity, &runtime);
    let task = retain(&activity, selection(setup_id)).unwrap();
    let (entered, wait) = mpsc::sync_channel(1);
    let (release, finish_cleanup) = mpsc::sync_channel(1);
    *task.before_work.lock().unwrap() = Some(Box::new(move || {
        CLEANUP.with(|v| *v.borrow_mut() = Some(Cleanup(entered, finish_cleanup)));
    }));
    task.start(&activity, Stage::Preview, None).unwrap();
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !task
        .workers
        .lock()
        .unwrap()
        .preview
        .handle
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
        sent.send((status(&other, id), list(&other), stop(&other, id)))
            .unwrap();
    });
    let reply = received.recv_timeout(Duration::from_secs(2));
    let still_unjoined = !task
        .workers
        .try_lock()
        .map(|w| w.preview.joined)
        .unwrap_or(false);
    release.send(()).unwrap();
    caller.join().unwrap();
    let (status_result, list_result, stop_result) =
        reply.expect("status/list/Stop must precede cleanup release");
    assert!(status_result.is_ok() && list_result.is_ok() && stop_result.is_ok());
    assert!(still_unjoined);
    finish(&task, &activity, Stage::Preview);
    assert!(task.view().stopped);
    assert_eq!(task.view().phase, Phase::RecoveryRequired);
    assert!(task.owner.lock().unwrap().grant.is_none());
    let workers = task.workers.lock().unwrap();
    assert!(workers.preview.observer_complete && workers.preview.joined);
    assert!(workers.preview.observer.is_none() && workers.preview.handle.is_none());
    assert!(workers.preview.join.is_some());
}
#[test]
fn original_consent_result_survives_ledger_contention_without_another_observer() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let runtime = f.runtime();
    let setup_id = setup(&activity, &runtime);
    let task = retain(&activity, selection(setup_id)).unwrap();
    task.start(&activity, Stage::Inspection, None).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !task
        .workers
        .lock()
        .unwrap()
        .inspection
        .handle
        .as_ref()
        .unwrap()
        .is_finished()
    {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    let ledger = activity.inner.lock().unwrap();
    loop {
        task.advance(&activity);
        if task.workers.lock().unwrap().inspection.joined {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    let (original, owner) = {
        let workers = task.workers.lock().unwrap();
        assert!(workers.inspection.pending.is_some());
        assert!(workers.inspection.observer.is_none());
        (
            workers.inspection.original,
            Arc::clone(workers.inspection.join.as_ref().unwrap()),
        )
    };
    stop(&activity, task.original).unwrap();
    drop(ledger);
    for _ in 0..4 {
        task.advance(&activity);
    }
    let workers = task.workers.lock().unwrap();
    assert_eq!(workers.inspection.original, original);
    assert!(Arc::ptr_eq(
        workers.inspection.join.as_ref().unwrap(),
        &owner
    ));
    assert!(workers.inspection.pending.is_none());
    assert!(workers.inspection.observer.is_none());
    assert_eq!(task.view().phase, Phase::RecoveryRequired);
    assert!(task.owner.lock().unwrap().grant.is_none());
}

    };
}
pub(crate) use consent_join_regressions;
