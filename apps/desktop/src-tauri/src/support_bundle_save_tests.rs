use super::*;
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};
pub(super) struct Cleanup {
    entered: mpsc::SyncSender<()>,
    release: mpsc::Receiver<()>,
    clean: Arc<AtomicBool>,
}
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = self.entered.try_send(());
        self.clean.store(
            self.release.recv_timeout(Duration::from_secs(5)).is_ok(),
            Ordering::Release,
        );
    }
}
thread_local! { static CLEANUP:RefCell<Option<Cleanup>>=const { RefCell::new(None) }; }
pub(super) fn install(cleanup: Cleanup) {
    CLEANUP.with(|held| *held.borrow_mut() = Some(cleanup));
}
struct Release(Option<mpsc::SyncSender<()>>);
impl Release {
    fn release(&mut self) {
        if let Some(sender) = self.0.take() {
            let _ = sender.try_send(());
        }
    }
}
impl Drop for Release {
    fn drop(&mut self) {
        self.release();
    }
}
fn task() -> Arc<SaveTask> {
    use sha2::{Digest, Sha256};
    let content = "{\"privateContent\":false}\n".to_string();
    SaveTask::new(SaveWork {
        report_id: uuid::Uuid::new_v4(),
        hash: format!("{:x}", Sha256::digest(content.as_bytes())),
        content,
    })
}
fn complete(task: &SaveTask) -> Outcome {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(Some(result)) = task.inspect() {
            return result;
        }
        assert!(
            Instant::now() < deadline,
            "original support join unavailable"
        );
        std::thread::yield_now();
    }
}
#[test]
fn lost_reply_retains_exact_native_worker_and_original_file_without_second_write() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("report.json");
    let task = task();
    task.start_local(Some(path.clone())).unwrap();
    let result = complete(&task).unwrap().unwrap();
    assert_eq!(result, "report.json");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), task.work.content);
    let held = task.output.lock().unwrap();
    assert_eq!(
        held.as_ref().unwrap().written_bytes(),
        task.work.content.len()
    );
    drop(held);
    assert!(task.start_local(Some(path)).is_err());
    assert_eq!(complete(&task).unwrap().as_deref(), Some("report.json"));
}
#[test]
fn actual_tls_cleanup_keeps_status_responsive_and_saved_outcome_unpublished_until_real_join() {
    let task = task();
    let (entered, entry) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let mut release = Release(Some(release));
    let clean = Arc::new(AtomicBool::new(false));
    *task.cleanup.lock().unwrap() = Some(Cleanup {
        entered,
        release: wait,
        clean: Arc::clone(&clean),
    });
    task.start_local(None).unwrap();
    entry.recv_timeout(Duration::from_secs(5)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut observed = false;
    while Instant::now() < deadline {
        if let Ok(view) = task.inspect() {
            assert!(view.is_none());
            observed = true;
            break;
        }
        std::thread::yield_now();
    }
    assert!(observed, "status blocked on original TLS cleanup");
    assert!(!task
        .slot
        .lock()
        .unwrap()
        .original
        .as_ref()
        .unwrap()
        .native_joined
        .load(Ordering::Acquire));
    release.release();
    assert_eq!(complete(&task).unwrap(), None);
    assert!(clean.load(Ordering::Acquire));
}
#[test]
fn native_join_survives_status_slot_contention_without_another_observer() {
    let task = task();
    task.start_local(None).unwrap();
    let slot = task.slot.lock().unwrap();
    let original = Arc::clone(slot.original.as_ref().unwrap());
    let deadline = Instant::now() + Duration::from_secs(5);
    while !original.native_joined.load(Ordering::Acquire)
        || original.outcome.lock().unwrap().is_none()
    {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert!(task.inspect().is_err());
    assert!(original.outcome.lock().unwrap().is_some());
    drop(slot);
    assert_eq!(complete(&task).unwrap(), None);
    assert!(Arc::ptr_eq(
        task.slot.lock().unwrap().original.as_ref().unwrap(),
        &original
    ));
}
