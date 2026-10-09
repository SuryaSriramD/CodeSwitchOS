//! Actual disposable Store/native preview and retained standard threads. No
//! application startup, native chooser, user output or process settlement.
use super::super::resources::tests::Fixture;
use super::*;
use codeswitch_orchestrator::{chat_export::*, Actor, Command, Operation};
use std::{
    sync::atomic::AtomicUsize,
    time::{Duration, Instant},
};

struct ExportFixture {
    native: Fixture,
    _project_dir: tempfile::TempDir,
    runtime: Arc<Mutex<DesktopRuntime>>,
    activity: Arc<NativeActivity>,
    broker: ChatExportBroker,
    request: ArchiveExportPreviewRequest,
}
impl ExportFixture {
    fn new() -> Self {
        let native = Fixture::new();
        let project_dir = tempfile::tempdir().unwrap();
        let state = native
            .service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Export custody fixture".into(),
                    root_path: project_dir
                        .path()
                        .canonicalize()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                },
            })
            .unwrap();
        let request = ArchiveExportPreviewRequest {
            request_id: Uuid::new_v4(),
            expected_revision: 0,
            project_id: state.project.unwrap().id.parse().unwrap(),
            expected_lifecycle_generation: 0,
        };
        let runtime = native.runtime();
        Self {
            native,
            _project_dir: project_dir,
            runtime,
            activity: NativeActivity::new(),
            broker: ChatExportBroker::default(),
            request,
        }
    }
    fn prepare(&self, request: Request) -> Result<Prepared> {
        prepare(&self.activity, self.broker.clone(), request, || {
            Ok(Arc::clone(&self.runtime))
        })
    }
    fn admission(&self) -> Admission {
        match self
            .prepare(Request::Preview(self.request.clone()))
            .unwrap()
        {
            Prepared::New(a) => a,
            _ => panic!("reminted fixture"),
        }
    }
    fn cancel(&self) -> ArchiveExportCancelRequest {
        ArchiveExportCancelRequest {
            request_id: Uuid::new_v4(),
            expected_revision: 0,
            project_id: self.request.project_id,
            operation_id: self.request.request_id,
        }
    }
}
fn poll(reply: &mut Reply) -> Poll<ReplyResult> {
    Pin::new(reply).poll(&mut Context::from_waker(Waker::noop()))
}
fn outcome(reply: &mut Reply) -> ReplyResult {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        if let Poll::Ready(result) = poll(reply) {
            return result;
        }
        assert!(Instant::now() < until, "original export did not report");
        std::thread::yield_now();
    }
}
fn joined(task: &Task) -> TaskView {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(view) = task.observe(true) {
            if view.joined.is_some() {
                return view;
            }
        }
        assert!(Instant::now() < until, "original export did not join");
        std::thread::yield_now();
    }
}
#[test]
fn lost_reply_keeps_actual_worker_work_and_same_original_receipt() {
    let f = ExportFixture::new();
    let admission = f.admission();
    let task = Arc::clone(&admission.task);
    let count = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&count);
    let (started, ready) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let mut reply = admission
        .spawn_with(None, move |work| {
            std::thread::Builder::new().spawn(move || {
                observed.fetch_add(1, Ordering::SeqCst);
                started.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(5)).unwrap();
                work();
            })
        })
        .unwrap();
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(poll(&mut reply).is_pending());
    drop(reply);
    let duplicate = match f.prepare(Request::Preview(f.request.clone())).unwrap() {
        Prepared::Existing(t) => t,
        _ => panic!("reminted original"),
    };
    assert!(Arc::ptr_eq(&task, &duplicate));
    assert!(duplicate.inspect_original().is_err());
    let collection = f.activity.collect().unwrap();
    let before = collection.observe_chat_exports().unwrap();
    assert_eq!(before.members[0].view.state, State::Held);
    release.send(()).unwrap();
    let view = joined(&task);
    assert_eq!(view.state, State::ReturnedRecoveryRequired);
    assert!(view.slot.work_retained);
    assert!(!view.slot.worker_reservation);
    assert!(!view.slot.file_retained);
    let saved = duplicate.inspect_original().unwrap();
    assert_eq!(saved.operation_id, f.request.request_id);
    assert!(matches!(saved.state, ArchiveExportPhase::Ready { .. }));
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert!(collection.revalidate_chat_exports(&before).is_err());
    let after = collection.observe_chat_exports().unwrap();
    assert!(!after.activity.missing_coverage().is_empty());
    collection.revalidate_chat_exports(&after).unwrap();
    assert!(Arc::ptr_eq(task.resources.service(), &f.native.service));
    assert!(Arc::ptr_eq(task.resources.blobs(), &f.native.blobs));
}
#[test]
fn changed_kind_scope_or_request_cannot_reuse_original_and_lost_map_blocks() {
    let f = ExportFixture::new();
    let admission = f.admission();
    let task = Arc::clone(&admission.task);
    let mut changed = f.request.clone();
    changed.expected_revision = 1;
    assert!(f.prepare(Request::Preview(changed)).is_err());
    let mut changed = f.request.clone();
    changed.project_id = Uuid::new_v4();
    assert!(f.prepare(Request::Preview(changed)).is_err());
    let foreign_kind = ArchiveExportSaveRequest {
        request_id: f.request.request_id,
        expected_revision: 0,
        project_id: f.request.project_id,
        expected_lifecycle_generation: 0,
        preview_operation_id: Uuid::new_v4(),
        expected_preview_revision: 1,
        preview_digest: "ab".repeat(32),
    };
    assert!(f.prepare(Request::Save(foreign_kind)).is_err());
    f.activity
        .inner
        .lock()
        .unwrap()
        .export_tasks
        .remove(&task.original);
    assert!(f.prepare(Request::Preview(f.request.clone())).is_err());
    assert_eq!(f.activity.inner.lock().unwrap().entries.len(), 1);
    drop(admission);
}
#[test]
fn reservation_precedes_extraction_and_absent_attempt_cannot_remint() {
    let f = ExportFixture::new();
    let calls = AtomicUsize::new(0);
    assert!(prepare(
        &f.activity,
        f.broker.clone(),
        Request::Preview(f.request.clone()),
        || {
            calls.fetch_add(1, Ordering::SeqCst);
            Err("runtime unavailable".into())
        }
    )
    .is_err());
    assert!(prepare(
        &f.activity,
        f.broker.clone(),
        Request::Preview(f.request.clone()),
        || {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(Arc::clone(&f.runtime))
        }
    )
    .is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let collection = f.activity.collect().unwrap();
    assert!(collection.observe_chat_exports().is_err());
}
#[test]
fn collection_closes_preextraction_and_postspawn_start_without_losing_handle() {
    let f = ExportFixture::new();
    let collection = f.activity.collect().unwrap();
    assert!(prepare(
        &f.activity,
        f.broker.clone(),
        Request::Preview(f.request.clone()),
        || panic!("extracted")
    )
    .is_err());
    drop(collection);
    let f = ExportFixture::new();
    let admission = f.admission();
    let task = Arc::clone(&admission.task);
    let activity = Arc::clone(&f.activity);
    let collected = Arc::new(Mutex::new(None));
    let keep = Arc::clone(&collected);
    assert!(admission
        .spawn_with(None, move |work| {
            let handle = std::thread::Builder::new().spawn(work)?;
            *keep.lock().unwrap() = Some(activity.collect().unwrap());
            Ok(handle)
        })
        .is_err());
    let view = joined(&task);
    assert!(view.thread_attached);
    assert!(!view.start_released);
    assert_eq!(view.state, State::LostRecoveryRequired);
    assert!(!view.slot.work_retained);
    assert!(task.original_owner.inspect().unwrap().is_none());
}
#[test]
fn original_stop_is_independent_of_runtime_slot_and_poisoned_ledger() {
    let f = ExportFixture::new();
    let admission = f.admission();
    let task = Arc::clone(&admission.task);
    let mut wrong = f.cancel();
    wrong.project_id = Uuid::new_v4();
    assert!(cancel_original(&f.activity, &wrong).is_err());
    assert!(!task.stop.load(Ordering::Acquire));
    let _runtime = f.runtime.lock().unwrap();
    let signal = cancel_original(&f.activity, &f.cancel()).unwrap().unwrap();
    assert!(Arc::ptr_eq(&task, &signal));
    assert!(task.stop.load(Ordering::Acquire));
    let owner = Arc::clone(&f.activity);
    let _ = std::panic::catch_unwind(move || {
        let _guard = owner.inner.lock().unwrap();
        panic!("poison original ledger");
    });
    assert!(cancel_original(&f.activity, &f.cancel()).unwrap().is_some());
    drop(admission);
}
#[test]
fn same_original_service_core_blob_base_and_runtime_are_required() {
    for field in ["service", "core", "blob", "base", "runtime", "core_restart"] {
        let f = ExportFixture::new();
        let admission = f.admission();
        let other = Fixture::new();
        if field == "runtime" {
            let replacement = f.native.runtime();
            assert!(prepare(
                &f.activity,
                f.broker.clone(),
                Request::Preview(f.request.clone()),
                || Ok(replacement)
            )
            .is_err());
            drop(admission);
            continue;
        } else if field == "core_restart" {
            f.native.service.begin_execution_lifecycle().unwrap();
            let task = Arc::clone(&admission.task);
            let mut reply = admission.spawn(None).unwrap();
            assert!(outcome(&mut reply).is_err());
            joined(&task);
            assert!(task.original_owner.inspect().is_err());
            continue;
        } else {
            let mut runtime = f.runtime.lock().unwrap();
            match field {
                "service" => runtime.service = Arc::clone(&other.service),
                "core" => runtime.execution_session = Arc::clone(&other.session),
                "blob" => runtime.blobs = Arc::clone(&other.blobs),
                "base" => runtime._application_lock = other.lease.try_clone().unwrap(),
                _ => unreachable!(),
            }
            drop(runtime);
            assert!(f.prepare(Request::Preview(f.request.clone())).is_err());
        }
        assert!(admission.spawn(None).is_err());
    }
}
#[test]
fn spawn_failure_and_unwind_keep_unknown_originals_without_replay() {
    for panic in [false, true] {
        let f = ExportFixture::new();
        let admission = f.admission();
        let task = Arc::clone(&admission.task);
        if panic {
            let mut reply = admission
                .spawn_with(None, |work| {
                    std::thread::Builder::new().spawn(move || {
                        // Panic before fixed callback; dropping its captured Run must preserve the task.
                        drop(work);
                        panic!("lost original handoff");
                    })
                })
                .unwrap();
            assert!(outcome(&mut reply).is_err());
            assert_eq!(joined(&task).joined, Some(false));
        } else {
            assert!(admission
                .spawn_with(None, |_work| Err(std::io::Error::other("spawn refused")))
                .is_err());
            assert!(!task.observe(false).unwrap().thread_attached);
        }
        let Prepared::Existing(duplicate) = f.prepare(Request::Preview(f.request.clone())).unwrap()
        else {
            panic!("reminted");
        };
        assert!(duplicate.inspect_original().is_err());
        assert!(task.original_owner.inspect().unwrap().is_none());
    }
}
#[test]
fn bounded_requests_and_session_originals_cannot_be_evicted_or_bypassed() {
    let f = ExportFixture::new();
    let oversized = Request::Save(ArchiveExportSaveRequest {
        request_id: Uuid::new_v4(),
        expected_revision: 0,
        project_id: f.request.project_id,
        expected_lifecycle_generation: 0,
        preview_operation_id: Uuid::new_v4(),
        expected_preview_revision: 0,
        preview_digest: "x".repeat(REQUEST_LIMIT + 1),
    });
    assert!(f.prepare(oversized).is_err());
    assert!(f.activity.inner.lock().unwrap().entries.is_empty());
    for _ in 0..ORIGINALS {
        let mut request = f.request.clone();
        request.request_id = Uuid::new_v4();
        let Prepared::New(admission) = f.prepare(Request::Preview(request)).unwrap() else {
            panic!("new original expected");
        };
        drop(admission);
    }
    assert!(f.prepare(Request::Preview(f.request.clone())).is_err());
    assert_eq!(f.activity.inner.lock().unwrap().entries.len(), ORIGINALS);
}
#[test]
fn retained_task_has_no_runtime_or_ledger_cycle() {
    let f = ExportFixture::new();
    let admission = f.admission();
    let task = Arc::clone(&admission.task);
    let mut reply = admission.spawn(None).unwrap();
    outcome(&mut reply).unwrap();
    joined(&task);
    drop(reply);
    let runtime = Arc::downgrade(&f.runtime);
    let ledger = Arc::downgrade(&f.activity);
    drop(f.runtime);
    drop(f.activity);
    assert!(runtime.upgrade().is_none());
    assert!(ledger.upgrade().is_none());
    assert!(task.original_owner.view().unwrap().work_retained);
}
struct Teardown(Option<Box<dyn FnOnce()>>);
impl Drop for Teardown {
    fn drop(&mut self) {
        if let Some(f) = self.0.take() {
            f();
        }
    }
}
thread_local! { static TEARDOWN: std::cell::RefCell<Option<Teardown>> = const { std::cell::RefCell::new(None) }; }
thread_local! {
    static JOIN_UNLOCKED: std::cell::RefCell<Option<mpsc::SyncSender<()>>> = const { std::cell::RefCell::new(None) };
}
pub(super) fn notify_join_unlocked() {
    let notify = JOIN_UNLOCKED.with(|slot| slot.borrow_mut().take());
    if let Some(notify) = notify {
        let _ = notify.send(());
    }
}
#[test]
fn actual_tls_join_drops_task_and_ledger_locks() {
    let f = ExportFixture::new();
    let admission = f.admission();
    let task = Arc::clone(&admission.task);
    let (entered, ready) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let reply = admission
        .spawn_with(None, move |work| {
            std::thread::Builder::new().spawn(move || {
                TEARDOWN.with(|slot| {
                    *slot.borrow_mut() = Some(Teardown(Some(Box::new(move || {
                        let _ = entered.send(());
                        let _ = wait.recv_timeout(Duration::from_secs(5));
                    }))))
                });
                work();
            })
        })
        .unwrap();
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while !task
        .state
        .lock()
        .unwrap()
        .handle
        .as_ref()
        .unwrap()
        .is_finished()
    {
        assert!(Instant::now() < until);
        std::thread::yield_now();
    }
    let collection = Arc::new(f.activity.collect().unwrap());
    let reader = Arc::clone(&collection);
    let (notify, join_unlocked) = mpsc::sync_channel(1);
    let observing = std::thread::spawn(move || {
        JOIN_UNLOCKED.with(|slot| *slot.borrow_mut() = Some(notify));
        reader.observe_chat_exports()
    });
    // Observe the actual post-guard boundary without taking the try-lock that
    // this collector must acquire. The original absolute deadline is unchanged.
    let unlocked = join_unlocked
        .recv_timeout(until.saturating_duration_since(Instant::now()))
        .is_ok();
    let task_free = task.state.try_lock().is_ok();
    let ledger_free = f.activity.inner.try_lock().is_ok();
    let _ = release.send(());
    let result = observing.join().unwrap();
    drop(reply);
    assert!(unlocked && task_free && ledger_free);
    assert_eq!(result.unwrap().members[0].view.joined, Some(true));
}

#[test]
fn fresh_native_ledger_reads_completed_original_without_recreating_native_work() {
    let f = ExportFixture::new();
    let admission = f.admission();
    let task = Arc::clone(&admission.task);
    let mut reply = admission.spawn(None).unwrap();
    outcome(&mut reply).unwrap();
    joined(&task);
    let saved = task.inspect_original().unwrap();
    let new_ledger = NativeActivity::new();
    let Prepared::New(admission) = prepare(
        &new_ledger,
        ChatExportBroker::default(),
        Request::Preview(f.request.clone()),
        || Ok(Arc::clone(&f.runtime)),
    )
    .unwrap() else {
        panic!("new accounting owner expected");
    };
    let historical = Arc::clone(&admission.task);
    let mut reply = admission.spawn(None).unwrap();
    let observed = outcome(&mut reply).unwrap();
    let view = joined(&historical);
    assert_eq!(
        serde_json::to_value(observed).unwrap(),
        serde_json::to_value(saved).unwrap()
    );
    assert!(!view.slot.work_retained);
    assert!(!view.slot.output_owner);
    assert_eq!(view.state, State::ReturnedRecoveryRequired);
    assert!(task.original_owner.view().unwrap().work_retained);
}

#[test]
fn stop_reaches_original_before_runtime_extraction_without_waiting_or_minting_receipt() {
    let f = ExportFixture::new();
    let locked = f.runtime.lock().unwrap();
    let runtime = Arc::clone(&f.runtime);
    let activity = Arc::clone(&f.activity);
    let request = f.request.clone();
    let broker = f.broker.clone();
    let worker = std::thread::spawn(move || {
        prepare(&activity, broker, Request::Preview(request), || Ok(runtime))
    });
    let until = Instant::now() + Duration::from_secs(5);
    while !f
        .activity
        .inner
        .lock()
        .unwrap()
        .export_controls
        .contains_key(&f.request.request_id)
    {
        assert!(Instant::now() < until);
        std::thread::yield_now();
    }
    let result = cancel_original(&f.activity, &f.cancel());
    let requested = f
        .activity
        .inner
        .lock()
        .unwrap()
        .export_controls
        .get(&f.request.request_id)
        .unwrap()
        .stop
        .load(Ordering::Acquire);
    drop(locked);
    let prepared = worker.join().unwrap();
    assert!(result.is_err());
    assert!(requested);
    assert!(prepared.is_err());
    assert!(f.activity.inner.lock().unwrap().export_tasks.is_empty());
    assert!(f.prepare(Request::Preview(f.request.clone())).is_err());
    assert!(f
        .native
        .service
        .inspect_chat_export(
            &f.native.session,
            &ArchiveExportInspectRequest {
                project_id: f.request.project_id,
                operation_id: f.request.request_id
            }
        )
        .unwrap()
        .is_none());
}
