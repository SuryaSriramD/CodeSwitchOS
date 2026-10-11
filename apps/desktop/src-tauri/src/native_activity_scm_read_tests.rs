use super::*;
use crate::native_activity::resources::tests::Fixture as Sources;
use codeswitch_orchestrator::{Actor, Command, Operation};
use std::{
    task::Wake,
    time::{Duration, Instant},
};
struct Fixture {
    sources: Sources,
    _root: tempfile::TempDir,
    activity: Arc<NativeActivity>,
    runtime: Arc<Mutex<DesktopRuntime>>,
    scope: ScmScope,
}
impl Fixture {
    fn new() -> Self {
        let sources = Sources::new();
        let root = tempfile::tempdir().unwrap();
        git2::Repository::init(root.path()).unwrap();
        std::fs::write(root.path().join("read.txt"), "original content\n").unwrap();
        let created = sources
            .service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "SCM read custody".into(),
                    root_path: root.path().to_string_lossy().into_owned(),
                },
            })
            .unwrap();
        let scope = ScmScope {
            expected_project_id: created.project.unwrap().id.parse().unwrap(),
            expected_project_revision: created.revision,
            repository_id: "original".into(),
        };
        let runtime = sources.runtime();
        Self {
            sources,
            _root: root,
            activity: NativeActivity::new(),
            runtime,
            scope,
        }
    }
    fn task(&self) -> Arc<Task> {
        self.task_request(Request::Status(self.scope.clone()))
    }
    fn task_request(&self, request: Request) -> Arc<Task> {
        let pending = workbench::admit_scm_read(&self.activity, &request).unwrap();
        pending
            .bind_runtime(&self.runtime)
            .unwrap()
            .retain_scm_read(&self.runtime, request)
            .unwrap()
    }
    fn store(&self) -> codeswitch_storage::Store {
        let path = self
            .runtime
            .lock()
            .unwrap()
            .application_directory
            .join("state.db");
        codeswitch_storage::Store::open(path, &[71; 32]).unwrap()
    }
    fn deleting(&self) {
        let project = self.scope.expected_project_id;
        self.store().commit_with_inventory(
            &format!("project.lifecycle.v1.{project}"), 0,
            "scm-read-fixture-delete", &serde_json::json!({"schema_version":1,"project_id":project,"generation":1,"state":"deleting"}),
            &[], &[], &[], &codeswitch_storage::CommitInventory::project(&project.to_string(), 0),
        ).unwrap();
    }
}
struct Notified(AtomicBool);
impl Wake for Notified {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Release);
    }
}
fn poll(reply: &mut Reply) -> Poll<Result<Delivered>> {
    let waker = Waker::from(Arc::new(Notified(AtomicBool::new(false))));
    Pin::new(reply).poll(&mut Context::from_waker(&waker))
}
fn join(task: &Task) {
    let end = Instant::now() + Duration::from_secs(10);
    // Test polling must not steal the reply slot from the production try_lock
    // publication. This is only a completion notification, never a fake join.
    while !task.publication_finished.load(Ordering::Acquire) {
        assert!(
            Instant::now() < end,
            "original SCM publication did not finish"
        );
        std::thread::yield_now();
    }
    loop {
        if task
            .slot
            .lock()
            .unwrap()
            .handle
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
        {
            break;
        }
        assert!(Instant::now() < end, "actual SCM read did not return");
        std::thread::yield_now();
    }
    assert_eq!(task.observe(true).unwrap().joined, Some(true));
}
// This barrier is after the actual native read and before final Store/runtime
// validation. It never carries a Store guard to the test/executor thread.
fn before_publication(task: &Task) -> (mpsc::Receiver<()>, mpsc::SyncSender<()>) {
    let (entered, entered_wait) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    *task.before_publish.lock().unwrap() = Some(Box::new(move || {
        entered.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(10)).unwrap();
    }));
    (entered_wait, release)
}
#[test]
fn actual_read_retains_original_handle_and_only_delivers_once() {
    let f = Fixture::new();
    let task = f.task();
    let mut reply = task.spawn().unwrap();
    assert!(task.slot.lock().unwrap().handle.is_some());
    join(&task);
    assert!(
        matches!(poll(&mut reply), Poll::Ready(Ok(Delivered::Status(v))) if v.project_id == f.scope.expected_project_id)
    );
    assert!(matches!(poll(&mut reply), Poll::Ready(Err(_))));
    let capture = f.activity.collect().unwrap();
    let observed = capture.observe_scm_reads().unwrap();
    assert!(observed.members.is_empty());
    assert_eq!(observed.retired, (1, task.generation));
    assert!(task.retired.load(Ordering::Acquire));
    assert!(task.observe(false).is_err());
    capture.revalidate_scm_reads(&observed).unwrap();
}
#[test]
fn queued_native_content_is_discarded_when_revoked_before_publication() {
    for core in [false, true] {
        let f = Fixture::new();
        let task = f.task();
        let (entered, release) = before_publication(&task);
        let mut reply = task.spawn().unwrap();
        entered.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(!task.slot.lock().unwrap().returned);
        assert!(poll(&mut reply).is_pending());
        if core {
            f.sources.service.begin_execution_lifecycle().unwrap();
        } else {
            f.deleting();
        }
        release.send(()).unwrap();
        join(&task);
        assert!(matches!(poll(&mut reply), Poll::Ready(Err(_))));
        assert!(Arc::ptr_eq(
            &f.activity.lock().unwrap().scm_reads[&task.original],
            &task
        ));
    }
}
#[test]
fn published_reply_is_one_use_and_poll_does_no_store_or_runtime_work() {
    for core in [false, true] {
        let f = Fixture::new();
        let store = f.store();
        let task = f.task();
        let mut reply = task.spawn().unwrap();
        join(&task);
        assert!(task.slot.lock().unwrap().reply.as_ref().unwrap().is_ok());
        // Publication already happened under current runtime + Store guards.
        if core {
            f.sources.service.begin_execution_lifecycle().unwrap();
        } else {
            f.deleting();
        }
        let dispatch = store.dispatch_guard().unwrap();
        let runtime = f.runtime.lock().unwrap();
        assert!(
            matches!(poll(&mut reply), Poll::Ready(Ok(Delivered::Status(v)))
            if v.project_id == f.scope.expected_project_id)
        );
        assert!(matches!(poll(&mut reply), Poll::Ready(Err(_))));
        drop(runtime);
        drop(dispatch);
        // A later IPC has its own original read and current authorization. The
        // already-published response is never reused as a cached authorization.
        let fresh = f.task();
        let mut later = fresh.spawn().unwrap();
        join(&fresh);
        assert!(matches!(poll(&mut later), Poll::Ready(Err(_))));
    }
}
#[test]
fn worker_wakes_only_after_releasing_runtime_store_and_custody_guards() {
    struct Reenter {
        task: Weak<Task>,
        store: codeswitch_storage::Store,
        awakened: mpsc::SyncSender<bool>,
    }
    impl Wake for Reenter {
        fn wake(self: Arc<Self>) {
            let task = self.task.upgrade().unwrap();
            let runtime = task.runtime.upgrade().unwrap();
            let runtime_free = runtime.try_lock().is_ok();
            let slot_free = task.slot.try_lock().is_ok();
            let owner = task.owner.upgrade().unwrap();
            let ledger_free = owner.inner.try_lock().is_ok();
            let store_free = self.store.dispatch_guard().is_ok();
            self.awakened
                .send(runtime_free && slot_free && ledger_free && store_free)
                .unwrap();
        }
    }
    let f = Fixture::new();
    let task = f.task();
    let (entered, release) = before_publication(&task);
    let mut reply = task.spawn().unwrap();
    entered.recv_timeout(Duration::from_secs(10)).unwrap();
    let (awakened, wait) = mpsc::sync_channel(1);
    let waker = Waker::from(Arc::new(Reenter {
        task: Arc::downgrade(&task),
        store: f.store(),
        awakened,
    }));
    assert!(Pin::new(&mut reply)
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    drop(waker);
    release.send(()).unwrap();
    let locks_free = wait.recv_timeout(Duration::from_secs(10)).unwrap();
    join(&task);
    assert!(locks_free);
    assert!(matches!(poll(&mut reply), Poll::Ready(Ok(_))));
}
#[test]
fn closed_collection_or_cancelled_reply_cannot_release_fresh_read_work() {
    let f = Fixture::new();
    let task = f.task();
    let capture = f.activity.collect().unwrap();
    let attempted = AtomicBool::new(false);
    assert!(task
        .spawn_with(|_| {
            attempted.store(true, Ordering::Release);
            Err(std::io::Error::other("unexpected scheduler"))
        })
        .is_err());
    assert!(!attempted.load(Ordering::Acquire));
    assert!(!task.slot.lock().unwrap().attempted);
    drop(capture);
    // Dropping collection never reopens admission. The abandoned-reply case
    // uses a separate actual app instance, not fresh identity inside that gate.
    assert!(task.spawn().is_err());
    let f = Fixture::new();
    let task = f.task();
    let (release, wait) = mpsc::sync_channel(1);
    let reply = task
        .spawn_with(|run| {
            Ok(std::thread::spawn(move || {
                wait.recv_timeout(Duration::from_secs(10)).unwrap();
                run();
            }))
        })
        .unwrap();
    drop(reply);
    release.send(()).unwrap();
    join(&task);
    assert!(task.cancelled.load(Ordering::Acquire));
    assert!(task.slot.lock().unwrap().reply.is_none());
    assert_eq!(
        task.observe(false).unwrap().state,
        State::ReturnedRecoveryRequired
    );
}
#[test]
fn lost_scheduler_reply_never_resubmits_same_native_original() {
    let f = Fixture::new();
    let task = f.task();
    assert!(task
        .spawn_with(|_| Err(std::io::Error::other("original scheduling failure")))
        .is_err());
    assert!(task.slot.lock().unwrap().attempted);
    assert!(task.spawn().is_err());
    assert!(task.slot.lock().unwrap().handle.is_none());
    assert!(Arc::ptr_eq(
        &f.activity.lock().unwrap().scm_reads[&task.original],
        &task
    ));
}
#[test]
fn dropped_ready_reply_sheds_content_but_keeps_resources_and_recovery_identity() {
    let f = Fixture::new();
    let task = f.task();
    let reply = task.spawn().unwrap();
    join(&task);
    let resources = task.resources().unwrap();
    assert!(task.slot.lock().unwrap().reply.is_some());
    drop(reply);
    assert!(task.slot.lock().unwrap().reply.is_none());
    assert!(Arc::ptr_eq(
        &f.activity.lock().unwrap().resources[&(Family::ScmRead, task.original)],
        &resources
    ));
    assert!(task.spawn().is_err());
}
#[test]
fn joined_and_delivered_stack_does_not_exhaust_outstanding_read_slots() {
    let f = Fixture::new();
    let mut completed = Vec::new();
    for _ in 0..ACTIVE + 2 {
        let task = f.task();
        let mut reply = task.spawn().unwrap();
        join(&task);
        assert!(matches!(poll(&mut reply), Poll::Ready(Ok(_))));
        drop(reply);
        completed.push(task);
    }
    let last = completed.last().unwrap();
    let inner = f.activity.lock().unwrap();
    assert_eq!(inner.scm_reads.len(), 1);
    assert_eq!(inner.entries.len(), 1);
    assert_eq!(inner.scm_reads_retired, (ACTIVE + 1) as u64);
    assert!(Arc::ptr_eq(&inner.scm_reads[&last.original], last));
    assert_eq!(
        inner.entries[&(Family::ScmRead, last.original)].state,
        State::ReturnedRecoveryRequired
    );
    drop(inner);
    for old in &completed[..completed.len() - 1] {
        assert!(old.retired.load(Ordering::Acquire));
        assert!(old.resources_shed.load(Ordering::Acquire));
        assert_eq!(old.slot.lock().unwrap().joined, Some(true));
        assert!(old.observe(false).is_err());
        assert!(old.spawn().is_err());
    }
    let capture = f.activity.collect().unwrap();
    let observed = capture.observe_scm_reads().unwrap();
    assert!(observed.members.is_empty());
    assert_eq!(observed.retired, ((ACTIVE + 2) as u64, last.generation));
    assert!(last.retired.load(Ordering::Acquire));
    capture.revalidate_scm_reads(&observed).unwrap();
}
#[test]
fn custom_waker_drop_reenters_without_custody_lock_and_is_not_awakened() {
    struct Probe {
        task: Weak<Task>,
        dropped: Arc<AtomicBool>,
        awakened: Arc<AtomicBool>,
    }
    impl Wake for Probe {
        fn wake(self: Arc<Self>) {
            self.awakened.store(true, Ordering::Release);
        }
    }
    impl Drop for Probe {
        fn drop(&mut self) {
            let task = self.task.upgrade().unwrap();
            assert!(task.slot.try_lock().is_ok());
            assert!(task.owner.upgrade().unwrap().lock().is_ok());
            self.dropped.store(true, Ordering::Release);
        }
    }
    let f = Fixture::new();
    let task = f.task();
    let (release, wait) = mpsc::sync_channel(1);
    let mut reply = task
        .spawn_with(|run| {
            Ok(std::thread::spawn(move || {
                wait.recv_timeout(Duration::from_secs(10)).unwrap();
                run();
            }))
        })
        .unwrap();
    let dropped = Arc::new(AtomicBool::new(false));
    let awakened = Arc::new(AtomicBool::new(false));
    let waker = Waker::from(Arc::new(Probe {
        task: Arc::downgrade(&task),
        dropped: Arc::clone(&dropped),
        awakened: Arc::clone(&awakened),
    }));
    assert!(Pin::new(&mut reply)
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    drop(waker);
    drop(reply);
    assert!(dropped.load(Ordering::Acquire));
    release.send(()).unwrap();
    join(&task);
    assert!(!awakened.load(Ordering::Acquire));
}

#[test]
fn actual_diff_refuses_runtime_replacement_before_original_publication() {
    for replace in [false, true] {
        let f = Fixture::new();
        let status = f
            .sources
            .service
            .source_control_status(&f.sources.session, &f.scope)
            .unwrap();
        let task = f.task_request(Request::Diff(ScmDiffRequest {
            scope: f.scope.clone(),
            state_token: status.git.state_token,
            path: "read.txt".into(),
            layer: codeswitch_workspace::source_control::ScmLayer::Working,
        }));
        let (entered, release) = before_publication(&task);
        let mut reply = task.spawn().unwrap();
        entered.recv_timeout(Duration::from_secs(10)).unwrap();
        if replace {
            let replacement = Sources::new();
            f.runtime.lock().unwrap().blobs = Arc::clone(&replacement.blobs);
        }
        release.send(()).unwrap();
        join(&task);
        if replace {
            assert!(matches!(poll(&mut reply), Poll::Ready(Err(_))));
        } else {
            assert!(
                matches!(poll(&mut reply), Poll::Ready(Ok(Delivered::Diff(v))) if v.git.patch.contains("original content"))
            );
        }
        assert_eq!(
            task.observe(false).unwrap().state,
            State::ReturnedRecoveryRequired
        );
    }
}

struct Teardown(Option<Box<dyn FnOnce()>>);
impl Drop for Teardown {
    fn drop(&mut self) {
        if let Some(callback) = self.0.take() {
            callback();
        }
    }
}
thread_local! { static TEARDOWN: std::cell::RefCell<Option<Teardown>> = const {std::cell::RefCell::new(None)}; }
#[test]
fn actual_join_keeps_custody_locks_free_until_original_tls_destructors_finish() {
    let f = Fixture::new();
    let task = f.task();
    let (entered, wait_entered) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let reply = task
        .spawn_with(move |run| {
            Ok(std::thread::spawn(move || {
                TEARDOWN.with(|slot| {
                    *slot.borrow_mut() = Some(Teardown(Some(Box::new(move || {
                        let _ = entered.send(());
                        let _ = wait.recv_timeout(Duration::from_secs(3));
                    }))))
                });
                run();
            }))
        })
        .unwrap();
    wait_entered.recv_timeout(Duration::from_secs(10)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    let finished = loop {
        if task
            .slot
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
    let (joining, before_join) = mpsc::sync_channel(1);
    *task.before_join.lock().unwrap() = Some(Box::new(move || {
        let _ = joining.send(());
    }));
    let capture = Arc::new(f.activity.collect().unwrap());
    let observation = Arc::clone(&capture);
    let worker = std::thread::spawn(move || observation.observe_scm_reads());
    // The hook is after both actual guards are dropped. No test polling contends
    // with the collector's entry try_lock or simulates a finished native handle.
    let reached_join = before_join.recv_timeout(Duration::from_secs(3)).is_ok();
    let slot_free = task.slot.try_lock().is_ok();
    let ledger_free = f.activity.inner.try_lock().is_ok();
    let _ = release.send(());
    let result = worker.join().unwrap();
    drop(reply);
    assert!(finished && reached_join && slot_free && ledger_free);
    let observed = result.unwrap();
    assert_eq!(observed.members[0].1.joined, Some(true));
}

#[test]
fn opposing_activity_then_store_gate_refuses_publication_without_deadlock_or_content() {
    for block_activity in [false, true] {
        let f = Fixture::new();
        let store = f.store();
        let task = f.task();
        let (entered, release) = before_publication(&task);
        let (inside_store, reached_store) = mpsc::sync_channel(1);
        *task.before_commit.lock().unwrap() = Some(Box::new(move || {
            inside_store.send(()).unwrap();
        }));
        let mut reply = task.spawn().unwrap();
        entered.recv_timeout(Duration::from_secs(10)).unwrap();
        // This is the same actual shared activity->Store order as IDE's effect
        // gate. The alternative also proves a held reply slot cannot keep Store.
        let activity = block_activity.then(|| f.activity.inner.lock().unwrap());
        let slot = (!block_activity).then(|| task.slot.lock().unwrap());
        release.send(()).unwrap();
        reached_store.recv_timeout(Duration::from_secs(10)).unwrap();
        let dispatch = store.dispatch_guard().unwrap();
        // Neither waiter is released to allow this acquisition: publication
        // must refuse its nonblocking custody attempt and first release Store.
        drop(dispatch);
        drop(slot);
        drop(activity);
        join(&task);
        assert!(matches!(poll(&mut reply), Poll::Ready(Err(_))));
        assert!(task.slot.lock().unwrap().reply.is_none());
        assert!(task.spawn().is_err());
    }
}

#[test]
fn poisoned_activity_still_finishes_waiting_reply_negatively_and_keeps_original() {
    let f = Fixture::new();
    let task = f.task();
    let (entered, release) = before_publication(&task);
    let mut reply = task.spawn().unwrap();
    entered.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(poll(&mut reply).is_pending());
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ledger = f.activity.inner.lock().unwrap();
        panic!("fixture loses activity guard");
    }));
    release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !task.publication_finished.load(Ordering::Acquire) {
        assert!(
            Instant::now() < deadline,
            "negative publication remained pending"
        );
        std::thread::yield_now();
    }
    loop {
        if task
            .slot
            .lock()
            .unwrap()
            .handle
            .as_ref()
            .unwrap()
            .is_finished()
        {
            break;
        }
        assert!(Instant::now() < deadline, "negative reply remained pending");
        std::thread::yield_now();
    }
    let handle = task.slot.lock().unwrap().handle.take().unwrap();
    handle.join().unwrap(); // Actual fixture cleanup, never ledger settlement.
    assert!(matches!(poll(&mut reply), Poll::Ready(Err(_))));
    assert!(task.observe(false).is_err());
    assert!(f.activity.inner.is_poisoned());
    let ledger = f.activity.inner.lock().unwrap_or_else(|p| p.into_inner());
    assert!(Arc::ptr_eq(&ledger.scm_reads[&task.original], &task));
    assert_eq!(
        ledger.entries[&(Family::ScmRead, task.original)].state,
        State::Held
    );
}

#[path = "native_activity_scm_read_shedding_tests.rs"]
mod shedding;

#[path = "native_activity_scm_read_retirement_tests.rs"]
mod retirement;

#[path = "native_activity_scm_worktree_read_tests.rs"]
mod worktree_reads;

#[path = "native_activity_scm_history_read_tests.rs"]
mod history_reads;

#[path = "native_activity_scm_repository_read_tests.rs"]
mod repository_reads;
