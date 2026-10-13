use super::*;
use crate::native_activity::resources::tests::Fixture as Sources;
use codeswitch_orchestrator::{Actor, Command, Operation};
use codeswitch_workspace::source_control::ScmAction;
use std::{
    path::Path,
    time::{Duration, Instant},
};

pub(super) struct Fixture {
    pub(super) sources: Sources,
    pub(super) root: tempfile::TempDir,
    pub(super) activity: Arc<NativeActivity>,
    registry: owners::Registry,
    pub(super) request: ScmOperationRequest,
}
impl Fixture {
    pub(super) fn new() -> Self {
        let sources = Sources::new();
        let root = tempfile::tempdir().unwrap();
        git2::Repository::init(root.path()).unwrap();
        std::fs::write(root.path().join("original.txt"), "original Git input\n").unwrap();
        let created = sources
            .service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Retained SCM task fixture".into(),
                    root_path: root.path().to_string_lossy().into_owned(),
                },
            })
            .unwrap();
        let scope = codeswitch_orchestrator::source_control::ScmScope {
            expected_project_id: created.project.unwrap().id.parse().unwrap(),
            expected_project_revision: created.revision,
            repository_id: "original".into(),
        };
        let status = sources
            .service
            .source_control_status(&sources.session, &scope)
            .unwrap();
        let request = ScmOperationRequest {
            scope: codeswitch_orchestrator::source_control::ScmScope {
                repository_id: status.repository_id,
                ..scope
            },
            request_id: Uuid::new_v4(),
            state_token: status.git.state_token,
            action: ScmAction::Stage {
                paths: vec!["original.txt".into()],
            },
        };
        Self {
            sources,
            root,
            request,
            activity: NativeActivity::new(),
            registry: Arc::new(Mutex::new(owners::Owners::default())),
        }
    }
    pub(super) fn task(&self) -> Arc<Task> {
        let workbench::Admission::New(pending) = workbench::admit(
            &self.activity,
            Family::Scm,
            self.request.request_id,
            self.request.scope.expected_project_id,
            &self.request,
        )
        .unwrap() else {
            panic!("fresh original")
        };
        let original = pending.bind_runtime(&self.sources.runtime()).unwrap();
        let owners::Admission::New(token) = owners::admit(&self.registry, self.request.request_id)
        else {
            panic!("fresh registry")
        };
        let task = original.retain_scm_task(&self.request, token).unwrap();
        task.native
            .lock()
            .unwrap()
            .token
            .attach_activity(original)
            .unwrap();
        task
    }
    pub(super) fn lookup(&self) -> ScmOperationLookup {
        ScmOperationLookup {
            scope: self.request.scope.clone(),
            request_id: self.request.request_id,
        }
    }
    pub(super) fn indexed(&self) -> Option<Vec<u8>> {
        let repo = git2::Repository::open(self.root.path()).unwrap();
        let index = repo.index().unwrap();
        index
            .get_path(Path::new("original.txt"), 0)
            .map(|entry| repo.find_blob(entry.id).unwrap().content().to_vec())
    }
}
pub(super) fn wait_return(task: &Task) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if task
            .state
            .lock()
            .unwrap()
            .handle
            .as_ref()
            .is_some_and(|h| h.is_finished())
        {
            break;
        }
        assert!(Instant::now() < deadline, "original SCM task deadline");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(task.observe(true).unwrap().joined.unwrap());
}
#[test]
fn actual_mutation_retains_handle_work_completion_and_receipt_after_reply_drop() {
    let f = Fixture::new();
    let task = f.task();
    let reply = task.spawn().unwrap();
    drop(reply);
    wait_return(&task);
    assert_eq!(f.indexed().unwrap(), b"original Git input\n");
    let native = task.native.lock().unwrap();
    assert!(native.work.is_some());
    assert!(native.completion.is_some());
    assert!(native.persistence.as_ref().unwrap().is_ok());
    drop(native);
    assert!(task.spawn().is_err());
    let view = task.inspect(&f.lookup()).unwrap().unwrap();
    assert_eq!(
        view.phase,
        codeswitch_orchestrator::source_control::ScmOperationPhase::Succeeded
    );
    assert!(f
        .sources
        .service
        .prepare_source_control_operation(&f.sources.session, &f.request)
        .unwrap()
        .work
        .is_none());
    let capture = f.activity.collect().unwrap();
    let observed = capture.observe_scm_tasks().unwrap();
    assert_eq!(
        observed.members[0].view.state,
        State::ReturnedRecoveryRequired
    );
    capture.revalidate_scm_tasks(&observed).unwrap();
}
#[test]
fn scheduling_failure_keeps_spent_original_and_cannot_prepare_again() {
    let f = Fixture::new();
    let task = f.task();
    assert!(task
        .spawn_with(|_| Err(std::io::Error::other("fixture scheduler refusal")))
        .is_err());
    assert!(task.state.lock().unwrap().attached);
    assert!(task.state.lock().unwrap().handle.is_none());
    assert!(!task.native.lock().unwrap().preparation_attempted);
    assert!(task.spawn().is_err());
    assert!(task
        .inspect(&f.lookup())
        .unwrap_err()
        .contains("unresolved"));
    assert!(f.indexed().is_none());
    assert!(matches!(
        workbench::admit(
            &f.activity,
            Family::Scm,
            f.request.request_id,
            f.request.scope.expected_project_id,
            &f.request
        ),
        Ok(workbench::Admission::Existing)
    ));
}
#[test]
fn collection_closes_actual_scheduler_before_any_thread_or_prepare() {
    let f = Fixture::new();
    let task = f.task();
    let capture = f.activity.collect().unwrap();
    let mut called = false;
    assert!(task
        .spawn_with(|_| {
            called = true;
            Err(std::io::Error::other("must not schedule"))
        })
        .is_err());
    assert!(!called);
    assert!(!task.state.lock().unwrap().attached);
    assert!(!task.native.lock().unwrap().preparation_attempted);
    assert!(f.indexed().is_none());
    assert_eq!(
        capture.observe_scm_tasks().unwrap().members[0].view.state,
        State::Held
    );
}
#[test]
fn poisoned_work_slot_refuses_before_native_prepare_without_losing_task() {
    let f = Fixture::new();
    let task = f.task();
    let clone = Arc::clone(&task);
    let _ = std::thread::spawn(move || {
        let _guard = clone.native.lock().unwrap();
        panic!("fixture original slot poison")
    })
    .join();
    drop(task.spawn().unwrap());
    wait_return(&task);
    assert!(task.state.lock().unwrap().reply.as_ref().unwrap().is_err());
    let native = match task.native.lock() {
        Err(poison) => poison.into_inner(),
        Ok(_) => panic!("expected original poison"),
    };
    assert!(!native.preparation_attempted);
    assert!(native.work.is_none());
    drop(native);
    assert!(f.indexed().is_none());
    assert!(owners::resources(&f.registry, f.request.request_id).is_some());
}
#[test]
fn core_revocation_after_real_prepare_retains_original_work_and_never_mutates_index() {
    let f = Fixture::new();
    let task = f.task();
    let (reached, ready) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    *task.after_prepare.lock().unwrap() = Some(Box::new(move || {
        reached.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(10)).unwrap();
    }));
    drop(task.spawn().unwrap());
    ready.recv_timeout(Duration::from_secs(10)).unwrap();
    let _replacement = f.sources.service.begin_execution_lifecycle().unwrap();
    release.send(()).unwrap();
    wait_return(&task);
    let native = task.native.lock().unwrap();
    assert!(native.preparation_attempted);
    assert!(native.work.is_some());
    assert!(native.completion.is_none());
    drop(native);
    assert!(f.indexed().is_none());
    assert!(task.spawn().is_err());
    assert!(task.inspect(&f.lookup()).is_err());
    assert!(owners::resources(&f.registry, f.request.request_id).is_some());
}
#[test]
fn original_allocation_survives_caller_drop_but_no_replacement_can_take_it() {
    let f = Fixture::new();
    let task = f.task();
    let mut other = f.request.clone();
    other.request_id = Uuid::new_v4();
    assert!(task
        .inspect(&ScmOperationLookup {
            scope: other.scope,
            request_id: other.request_id
        })
        .is_err());
    let mut foreign = f.lookup();
    foreign.scope.repository_id = "foreign".into();
    assert!(task.inspect(&foreign).is_err());
    let weak = Arc::downgrade(&task);
    drop(task);
    assert!(weak.upgrade().is_some());
    assert!(Arc::ptr_eq(
        &original(&f.activity, f.request.request_id)
            .unwrap()
            .unwrap(),
        &weak.upgrade().unwrap()
    ));
}
#[test]
fn original_task_ledger_backlink_is_weak_and_does_not_cycle_through_registry() {
    let f = Fixture::new();
    let task = f.task();
    let ledger = Arc::downgrade(&f.activity);
    let retained = Arc::downgrade(&task);
    drop(task);
    drop(f);
    assert!(ledger.upgrade().is_none());
    assert!(retained.upgrade().is_none());
}
#[test]
fn joined_original_thread_does_not_authorize_removing_unknown_git_activity() {
    let f = Fixture::new();
    let task = f.task();
    drop(task.spawn().unwrap());
    wait_return(&task);
    let capture = f.activity.collect().unwrap();
    let observed = capture.observe_scm_tasks().unwrap();
    assert_eq!(observed.members[0].view.joined, Some(true));
    assert_eq!(
        observed.activity.entries()[0].state,
        State::ReturnedRecoveryRequired
    );
    assert!(Arc::ptr_eq(
        &original(&f.activity, f.request.request_id)
            .unwrap()
            .unwrap(),
        &task
    ));
}

#[test]
fn failed_actual_persistence_keeps_same_completion_and_retry_never_restages() {
    let f = Fixture::new();
    let task = f.task();
    let runtime = f.sources.runtime();
    let database = runtime
        .lock()
        .unwrap()
        .application_directory
        .join("state.db");
    let sql = rusqlite::Connection::open(database).unwrap();
    sql.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
        .unwrap();
    sql.execute_batch(&format!("CREATE TRIGGER reject_original_scm_result BEFORE INSERT ON commands WHEN NEW.command_id = 'scm:{}:3' BEGIN SELECT RAISE(ABORT, 'fixture original result refusal'); END;",f.request.request_id)).unwrap();
    drop(task.spawn().unwrap());
    wait_return(&task);
    let original = {
        let native = task.native.lock().unwrap();
        assert!(native.persistence.as_ref().unwrap().is_err());
        Arc::clone(native.completion.as_ref().unwrap())
    };
    assert!(owners::contains(&f.registry, f.request.request_id));
    std::fs::write(f.root.path().join("original.txt"), "later human bytes\n").unwrap();
    sql.execute_batch("DROP TRIGGER reject_original_scm_result")
        .unwrap();
    assert_eq!(
        task.observe(false).unwrap().state,
        State::ReturnedRecoveryRequired
    );
    let saved = task.inspect(&f.lookup()).unwrap().unwrap();
    assert_eq!(
        task.observe(false).unwrap().state,
        State::ReturnedRecoveryRequired
    );
    assert_eq!(
        saved.phase,
        codeswitch_orchestrator::source_control::ScmOperationPhase::Succeeded
    );
    assert!(!owners::contains(&f.registry, f.request.request_id));
    assert!(Arc::ptr_eq(
        &original,
        task.native.lock().unwrap().completion.as_ref().unwrap()
    ));
    assert_eq!(f.indexed().unwrap(), b"original Git input\n");
    assert!(task.spawn().is_err());
}

struct DropProbe {
    task: Weak<Task>,
    observed: Arc<std::sync::atomic::AtomicBool>,
    awakened: Arc<std::sync::atomic::AtomicBool>,
}
impl std::task::Wake for DropProbe {
    fn wake(self: Arc<Self>) {
        self.awakened
            .store(true, std::sync::atomic::Ordering::Release);
    }
}
impl Drop for DropProbe {
    fn drop(&mut self) {
        if let Some(task) = self.task.upgrade() {
            let task_free = task.state.try_lock().is_ok();
            let ledger_free = task
                .owner
                .upgrade()
                .is_some_and(|owner| owner.inner.try_lock().is_ok());
            if task_free && ledger_free && task.observe(false).is_ok() {
                self.observed
                    .store(true, std::sync::atomic::Ordering::Release);
            }
        }
    }
}
#[test]
fn replacing_and_dropping_actual_reply_wakers_can_reenter_without_custody_locks() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let f = Fixture::new();
    let task = f.task();
    let native = task.native.lock().unwrap();
    let mut reply = task.spawn().unwrap();
    let first = Arc::new(AtomicBool::new(false));
    let second = Arc::new(AtomicBool::new(false));
    let awakened = Arc::new(AtomicBool::new(false));
    let waker = Waker::from(Arc::new(DropProbe {
        task: Arc::downgrade(&task),
        observed: Arc::clone(&first),
        awakened: Arc::clone(&awakened),
    }));
    {
        let mut cx = Context::from_waker(&waker);
        assert!(Pin::new(&mut reply).poll(&mut cx).is_pending());
    }
    drop(waker);
    let waker = Waker::from(Arc::new(DropProbe {
        task: Arc::downgrade(&task),
        observed: Arc::clone(&second),
        awakened: Arc::clone(&awakened),
    }));
    {
        let mut cx = Context::from_waker(&waker);
        assert!(Pin::new(&mut reply).poll(&mut cx).is_pending());
    }
    drop(waker);
    let first_reentered = first.load(Ordering::Acquire);
    drop(reply);
    let second_reentered = second.load(Ordering::Acquire);
    drop(native);
    wait_return(&task);
    assert!(first_reentered && second_reentered);
    assert!(!awakened.load(Ordering::Acquire));
}

struct Teardown(Option<Box<dyn FnOnce()>>);
impl Drop for Teardown {
    fn drop(&mut self) {
        if let Some(callback) = self.0.take() {
            callback();
        }
    }
}
thread_local! {static TEARDOWN:std::cell::RefCell<Option<Teardown>>=const{std::cell::RefCell::new(None)};}
thread_local! { static JOIN_BOUNDARY: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) }; }
pub(super) fn after_native_join() {
    JOIN_BOUNDARY.with(|slot| {
        if let Some(boundary) = slot.borrow_mut().take() {
            boundary();
        }
    });
}
struct ReleaseOnDrop(Option<mpsc::SyncSender<()>>);
impl ReleaseOnDrop {
    fn release(&mut self) {
        if let Some(release) = self.0.take() {
            let _ = release.try_send(());
        }
    }
}
impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        self.release();
    }
}
#[test]
fn original_os_join_releases_task_and_activity_locks_during_actual_tls_teardown() {
    let f = Fixture::new();
    let task = f.task();
    let (entered, wait_entered) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let mut release = ReleaseOnDrop(Some(release));
    let (released, cleanup) = mpsc::sync_channel(1);
    let reply = task
        .spawn_with(move |run| {
            Ok(std::thread::spawn(move || {
                TEARDOWN.with(|slot| {
                    *slot.borrow_mut() = Some(Teardown(Some(Box::new(move || {
                        let _ = entered.send(());
                        let result = wait.recv_timeout(Duration::from_secs(3)).is_ok();
                        let _ = released.send(result);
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
    let collection = Arc::new(f.activity.collect().unwrap());
    let observe = Arc::clone(&collection);
    let joining = std::thread::spawn(move || loop {
        if let Ok(view) = observe.observe_scm_tasks() {
            if view.members.iter().all(|m| m.view.joined.is_some()) {
                break Ok(view);
            }
        }
        if Instant::now() >= deadline {
            break Err(UNAVAILABLE.to_string());
        }
        std::thread::yield_now();
    });
    let unlocked = loop {
        if task.state.try_lock().is_ok_and(|s| s.joining) {
            break true;
        }
        if Instant::now() >= deadline {
            break false;
        }
        std::thread::yield_now();
    };
    let state_free = task.state.try_lock().is_ok();
    let ledger_free = f.activity.inner.try_lock().is_ok();
    release.release();
    let observed = joining.join().unwrap().unwrap();
    assert!(
        cleanup.try_recv().unwrap(),
        "original TLS cleanup was not released"
    );
    drop(reply);
    assert!(finished && unlocked && state_free && ledger_free);
    assert_eq!(observed.members[0].view.joined, Some(true));
}

#[test]
fn failed_completion_bookkeeping_never_discards_original_registry_or_resources() {
    for fault in ["lost", "missing", "poison"] {
        let f = Fixture::new();
        let task = f.task();
        let runtime = f.sources.runtime();
        let database = runtime
            .lock()
            .unwrap()
            .application_directory
            .join("state.db");
        let sql = rusqlite::Connection::open(database).unwrap();
        sql.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
            .unwrap();
        sql.execute_batch(&format!("CREATE TRIGGER reject_original_scm_result BEFORE INSERT ON commands WHEN NEW.command_id = 'scm:{}:3' BEGIN SELECT RAISE(ABORT, 'fixture original result refusal'); END;", f.request.request_id)).unwrap();
        drop(task.spawn().unwrap());
        wait_return(&task);
        let completion = Arc::clone(task.native.lock().unwrap().completion.as_ref().unwrap());
        sql.execute_batch("DROP TRIGGER reject_original_scm_result")
            .unwrap();
        let removed = if fault == "missing" {
            f.activity
                .lock()
                .unwrap()
                .resources
                .remove(&(Family::Scm, task.original))
        } else {
            None
        };
        if fault == "lost" {
            f.activity
                .lock()
                .unwrap()
                .entries
                .get_mut(&(Family::Scm, task.original))
                .unwrap()
                .state = State::LostRecoveryRequired;
        } else if fault == "poison" {
            let activity = Arc::clone(&f.activity);
            assert!(std::thread::spawn(move || {
                let _guard = activity.inner.lock().unwrap();
                panic!("fixture ledger poison");
            })
            .join()
            .is_err());
        }
        assert!(task.inspect(&f.lookup()).is_err());
        assert!(owners::contains(&f.registry, f.request.request_id));
        assert!(Arc::ptr_eq(
            &owners::resources(&f.registry, f.request.request_id).unwrap(),
            &task.resources
        ));
        assert!(Arc::ptr_eq(
            &completion,
            task.native.lock().unwrap().completion.as_ref().unwrap()
        ));
        assert_eq!(f.indexed().unwrap(), b"original Git input\n");
        assert!(task.spawn().is_err());
        if fault == "lost" {
            // The receipt was actually saved before acknowledgement refused.
            // Exact durable recovery must not erase the unresolved activity.
            let saved = f
                .sources
                .service
                .source_control_operation(&f.sources.session, &f.lookup())
                .unwrap()
                .unwrap();
            assert_eq!(
                saved.phase,
                codeswitch_orchestrator::source_control::ScmOperationPhase::Succeeded
            );
            assert!(task.inspect(&f.lookup()).is_err());
            assert!(owners::contains(&f.registry, f.request.request_id));
            assert_eq!(
                task.observe(false).unwrap().state,
                State::LostRecoveryRequired
            );
        }
        drop(removed);
    }
}

#[test]
fn actual_join_result_survives_task_lock_contention_without_a_second_join() {
    let f = Fixture::new();
    let task = f.task();
    let reply = task.spawn().unwrap();
    let activity = Arc::clone(&f.activity);
    let collection = Arc::new(activity.collect().unwrap());
    let deadline = Instant::now() + Duration::from_secs(3);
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
    let mut release = ReleaseOnDrop(Some(release));
    let (done, outcome) = mpsc::sync_channel(1);
    let observed = Arc::clone(&collection);
    let observer = std::thread::spawn(move || {
        JOIN_BOUNDARY.with(|slot| {
            *slot.borrow_mut() = Some(Box::new(move || {
                let _ = joined.send(());
                let _ = wait.recv_timeout(deadline.saturating_duration_since(Instant::now()));
            }));
        });
        let result = observed.observe_scm_tasks();
        let _ = done.send(result);
    });
    ready
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .unwrap();
    let held = task.state.lock().unwrap();
    assert!(held.handle.is_none());
    assert!(held.joining);
    assert!(held.joined.is_none());
    release.release();
    assert!(outcome
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .unwrap()
        .is_err());
    observer.join().unwrap();
    assert_eq!(task.native_join.load(Ordering::Acquire), 1);
    drop(held);
    let recovered = collection.observe_scm_tasks().unwrap();
    assert_eq!(recovered.members[0].view.joined, Some(true));
    collection.revalidate_scm_tasks(&recovered).unwrap();
    assert_eq!(activity.lock().unwrap().scm_tasks.len(), 1);
    let state = task.state.lock().unwrap();
    assert!(state.handle.is_none());
    assert!(!state.joining);
    assert_eq!(state.joined, Some(true));
    drop(state);
    drop(reply);
}
