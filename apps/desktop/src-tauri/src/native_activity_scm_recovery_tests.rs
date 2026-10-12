use super::*;
use crate::native_activity::resources::tests::Fixture as Sources;
use codeswitch_orchestrator::{Actor, Command, Operation};
use codeswitch_workspace::source_control::ScmAction;
use std::time::{Duration, Instant};
struct Fixture {
    sources: Sources,
    _root: tempfile::TempDir,
    activity: Arc<NativeActivity>,
    runtime: Arc<Mutex<DesktopRuntime>>,
    registry: source_control::owners::Registry,
    request: ScmOperationRequest,
}
impl Fixture {
    fn new() -> Self {
        let sources = Sources::new();
        let root = tempfile::tempdir().unwrap();
        git2::Repository::init(root.path()).unwrap();
        std::fs::write(root.path().join("a"), "original").unwrap();
        let created = sources
            .service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Retained Git recovery".into(),
                    root_path: root.path().to_string_lossy().into(),
                },
            })
            .unwrap();
        let mut scope = codeswitch_orchestrator::source_control::ScmScope {
            expected_project_id: created.project.unwrap().id.parse().unwrap(),
            expected_project_revision: created.revision,
            repository_id: "original".into(),
        };
        let status = sources
            .service
            .source_control_status(&sources.session, &scope)
            .unwrap();
        scope.repository_id = status.repository_id;
        let request = ScmOperationRequest {
            scope,
            request_id: Uuid::new_v4(),
            state_token: status.git.state_token,
            action: ScmAction::Stage {
                paths: vec!["a".into()],
            },
        };
        sources
            .service
            .reject_source_control_capacity(&sources.session, &request)
            .unwrap();
        let activity = NativeActivity::new();
        let runtime = sources.runtime();
        let workbench::Admission::New(original) = workbench::admit(
            &activity,
            Family::Scm,
            request.request_id,
            request.scope.expected_project_id,
            &request,
        )
        .unwrap() else {
            panic!("fresh mutation original");
        };
        original.bind_runtime(&runtime).unwrap().returned().unwrap();
        Self {
            sources,
            _root: root,
            activity,
            runtime,
            registry: Arc::new(Mutex::new(source_control::owners::Owners::default())),
            request,
        }
    }
    fn task(&self, request: Request) -> Arc<Task> {
        let workbench::Admission::New(original) = workbench::admit(
            &self.activity,
            Family::ScmRecovery,
            Uuid::new_v4(),
            request.lookup().scope.expected_project_id,
            &request,
        )
        .unwrap() else {
            panic!("fresh poll original");
        };
        original
            .bind_runtime(&self.runtime)
            .unwrap()
            .retain_scm_recovery(&self.runtime, request, Arc::clone(&self.registry))
            .unwrap()
    }
    fn lookup(&self) -> Request {
        Request::Lookup(ScmOperationLookup {
            scope: self.request.scope.clone(),
            request_id: self.request.request_id,
        })
    }
}
fn poll(reply: &mut Reply) -> Poll<Result<Option<ScmOperation>>> {
    Pin::new(reply).poll(&mut Context::from_waker(Waker::noop()))
}
fn finished(task: &Task) {
    let end = Instant::now() + Duration::from_secs(10);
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
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
}
#[test]
fn exact_fallback_receipts_retain_handle_before_release_and_retire_only_actual_joined_poll() {
    let f = Fixture::new();
    for request in [Request::Existing(f.request.clone()), f.lookup()] {
        let task = f.task(request);
        let mut reply = task.spawn().unwrap();
        assert!(task.slot.lock().unwrap().handle.is_some());
        finished(&task);
        assert!(
            matches!(poll(&mut reply), Poll::Ready(Ok(Some(v))) if v.request_id == f.request.request_id)
        );
        assert_eq!(task.slot.lock().unwrap().joined, None);
        assert!(f
            .activity
            .lock()
            .unwrap()
            .scm_recoveries
            .contains_key(&task.id));
        assert!(matches!(poll(&mut reply), Poll::Ready(Err(_))));
        drop(reply);
        task.join_and_retire().unwrap();
        let ledger = f.activity.lock().unwrap();
        assert!(!ledger.scm_recoveries.contains_key(&task.id));
        assert!(ledger
            .entries
            .contains_key(&(Family::Scm, f.request.request_id)));
        assert!(ledger
            .resources
            .contains_key(&(Family::Scm, f.request.request_id)));
        drop(ledger);
        assert!(task.spawn().is_err());
    }
}
#[test]
fn changed_core_abandoned_missing_and_panicking_replies_keep_recovery_resources() {
    for mode in 0..4 {
        let f = Fixture::new();
        let request = if mode == 2 {
            let Request::Lookup(mut r) = f.lookup() else {
                unreachable!()
            };
            r.request_id = Uuid::new_v4();
            Request::Lookup(r)
        } else {
            f.lookup()
        };
        let task = f.task(request);
        let (entered, observed) = mpsc::sync_channel(1);
        let (release, wait) = mpsc::sync_channel(1);
        *task.before_publish.lock().unwrap() = Some(Box::new(move || {
            entered.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            assert_ne!(mode, 3, "injected original recovery worker panic");
        }));
        let reply = task.spawn().unwrap();
        observed.recv_timeout(Duration::from_secs(10)).unwrap();
        let mut reply = Some(reply);
        match mode {
            0 => {
                f.sources.service.begin_execution_lifecycle().unwrap();
            }
            1 => drop(reply.take()),
            _ => {}
        }
        release.send(()).unwrap();
        finished(&task);
        if let Some(mut reply) = reply {
            if mode == 2 {
                assert!(matches!(poll(&mut reply), Poll::Ready(Ok(None))));
            } else {
                assert!(matches!(poll(&mut reply), Poll::Ready(Err(_))));
            }
        }
        assert!(!task.joinable());
        let ledger = f.activity.lock().unwrap();
        assert!(ledger.scm_recoveries.contains_key(&task.id));
        assert!(ledger
            .resources
            .contains_key(&(Family::ScmRecovery, task.id)));
        assert!(ledger
            .entries
            .contains_key(&(Family::Scm, f.request.request_id)));
        drop(ledger);
        let handle = task.slot.lock().unwrap().handle.take().unwrap();
        handle.join().unwrap(); // fixture cleanup, not a product settlement grant
    }
}
#[test]
fn reserved_recovery_worker_joins_consumed_predecessors_and_never_replays_original() {
    let f = Fixture::new();
    let mut prior: Option<Arc<Task>> = None;
    for n in 0..24 {
        let request = if n % 2 == 0 {
            f.lookup()
        } else {
            Request::Existing(f.request.clone())
        };
        let task = f.task(request);
        let mut reply = task.spawn().unwrap();
        finished(&task);
        let outcome = poll(&mut reply);
        assert!(
            matches!(outcome, Poll::Ready(Ok(Some(_)))),
            "poll {n}: {outcome:?}"
        );
        drop(reply);
        if let Some(old) = prior.take() {
            assert_eq!(old.slot.lock().unwrap().joined, Some(true));
            assert!(!f
                .activity
                .lock()
                .unwrap()
                .scm_recoveries
                .contains_key(&old.id));
        }
        assert_eq!(f.activity.lock().unwrap().scm_recoveries.len(), 1);
        prior = Some(task);
    }
    assert!(git2::Repository::open(f._root.path())
        .unwrap()
        .index()
        .unwrap()
        .is_empty());
    assert!(f
        .activity
        .lock()
        .unwrap()
        .entries
        .contains_key(&(Family::Scm, f.request.request_id)));
}

#[test]
fn store_gated_publication_refuses_busy_ledger_without_waiting_or_releasing_custody() {
    let f = Fixture::new();
    let task = f.task(f.lookup());
    let expected = f
        .sources
        .service
        .source_control_existing_request(&f.sources.session, &f.request)
        .unwrap();
    let service = Arc::clone(&f.sources.service);
    let session = Arc::clone(&f.sources.session);
    let lookup = task.request.lookup();
    let retained = Arc::clone(&task);
    let (entered, entered_rx) = mpsc::sync_channel(1);
    let (finished, finished_rx) = mpsc::sync_channel(1);
    let ledger = f.activity.lock().unwrap();
    let worker = std::thread::spawn(move || {
        let mut slot = retained.slot.lock().unwrap();
        let result = service.publish_source_control_recovery_receipt(
            &session,
            &lookup,
            None,
            &expected,
            |value| {
                entered.send(()).unwrap();
                retained.publish(&mut slot, Ok(value), true)
            },
        );
        finished
            .send(result.is_ok_and(|inner| inner.is_err()))
            .unwrap();
    });
    let entered = entered_rx.recv_timeout(Duration::from_secs(5));
    let result = finished_rx.recv_timeout(Duration::from_secs(5));
    // Always release before fixture joins, including a regression that blocks.
    drop(ledger);
    worker.join().unwrap();
    entered.unwrap();
    assert!(result.unwrap());
    assert!(!task.slot.lock().unwrap().published);
    assert!(f
        .activity
        .lock()
        .unwrap()
        .scm_recoveries
        .contains_key(&task.id));
    assert!(f
        .activity
        .lock()
        .unwrap()
        .resources
        .contains_key(&(Family::ScmRecovery, task.id)));
}

#[test]
fn poisoned_ledger_ends_original_waiter_negatively_and_keeps_all_custody() {
    let f = Fixture::new();
    let task = f.task(f.lookup());
    let (entered, observed) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    *task.before_publish.lock().unwrap() = Some(Box::new(move || {
        entered.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(10)).unwrap();
    }));
    let mut reply = task.spawn().unwrap();
    observed.recv_timeout(Duration::from_secs(10)).unwrap();
    struct WakeSignal(mpsc::SyncSender<()>);
    impl std::task::Wake for WakeSignal {
        fn wake(self: Arc<Self>) {
            let _ = self.0.try_send(());
        }
    }
    let (wake, woken) = mpsc::sync_channel(1);
    let wake = Waker::from(Arc::new(WakeSignal(wake)));
    assert!(matches!(
        Pin::new(&mut reply).poll(&mut Context::from_waker(&wake)),
        Poll::Pending
    ));
    let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _held = f.activity.inner.lock().unwrap();
        panic!("injected original ledger poison");
    }));
    assert!(poisoned.is_err());
    release.send(()).unwrap();
    let wake_result = woken.recv_timeout(Duration::from_secs(10));
    finished(&task);
    wake_result.unwrap();
    assert!(matches!(poll(&mut reply), Poll::Ready(Err(_))));
    assert!(!task.joinable());
    let ledger = f.activity.inner.lock().unwrap_or_else(|p| p.into_inner());
    assert!(ledger.scm_recoveries.contains_key(&task.id));
    assert!(ledger
        .resources
        .contains_key(&(Family::ScmRecovery, task.id)));
    assert!(ledger
        .entries
        .contains_key(&(Family::Scm, f.request.request_id)));
    drop(ledger);
    task.slot
        .lock()
        .unwrap()
        .handle
        .take()
        .unwrap()
        .join()
        .unwrap();
}
