//! Real native thread handles and disposable Store/paired-lock resources. The
//! synthetic callback never performs volume, provider, or filesystem effects.
use super::super::resources::tests::Fixture;
use super::*;
use codeswitch_orchestrator::workspace_jobs::PrepareAssignmentWorkspaceRequest;
use std::time::{Duration, Instant};

fn job(f: &Fixture) -> WorkspacePreparationView {
    let project = Uuid::new_v4();
    let team = Uuid::new_v4();
    serde_json::from_value(serde_json::json!({
        "revision":1,"jobId":Uuid::new_v4(),
        "request":{"commandId":"task-original","selection":{"expectedProjectId":project,"expectedSelectionRevision":1,"expectedTeamId":team},"approvedPlanRevision":1,"approvedPlanHash":"a".repeat(64),"assignmentId":Uuid::new_v4(),"assignmentGeneration":1,"expectedCaptureSelectionRevision":1,"expectedRevision":0},
        "projectId":project,"teamId":team,"captureId":Uuid::new_v4(),"snapshotId":"fixture","captureDigest":"b".repeat(64),"workspaceId":Uuid::new_v4(),"volumeId":Uuid::new_v4(),"volumeSizeMib":4096,"stage":"journaled","status":"pending","executionEligible":false,"originatingCore":f.session.instance(),"originatingGeneration":f.session.generation()
    })).unwrap()
}
fn ticket(
    f: &Fixture,
    activity: &Arc<NativeActivity>,
    request: &PrepareAssignmentWorkspaceRequest,
) -> (Ticket, Arc<Resources>) {
    let mut ticket = activity
        .admit(Family::WorkspacePreparation, Uuid::new_v4())
        .unwrap();
    let resources = ticket
        .bind_original(
            &f.service,
            &f.session,
            &f.blobs,
            &f.lease,
            resources::Scope::workspace(request).unwrap(),
        )
        .unwrap();
    ticket.begin().unwrap();
    (ticket, resources)
}
fn admission(f: &Fixture, activity: &Arc<NativeActivity>) -> Admission {
    let job = job(f);
    let (ticket, resources) = ticket(f, activity, &job.request);
    ticket
        .workspace_task(
            &resources,
            &job,
            &WorkspaceExecutor::with_activity(activity),
            &Controls::default(),
        )
        .unwrap()
}
fn joined(collection: &Collection) -> WorkspaceObservation {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Ok(view) = collection.observe_workspace_tasks() {
            if view
                .tasks()
                .all(|v| v.status == TaskStatus::JoinedRecoveryRequired)
            {
                return view;
            }
        }
        assert!(
            Instant::now() < deadline,
            "original workspace thread did not return and join"
        );
        std::thread::yield_now();
    }
}
#[test]
fn actual_thread_resources_controls_and_executor_are_retained_before_work() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let admission = admission(&f, &activity);
    let task = Arc::clone(&admission.task);
    let expected = Arc::downgrade(&task);
    let (entered, ready) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    admission
        .spawn(move |run| {
            let original = expected.upgrade().unwrap();
            assert!(original.state.lock().unwrap().handle.is_some());
            assert!(Arc::ptr_eq(&run.resources, &original.resources));
            assert!(Arc::ptr_eq(&run.executor, &original.executor));
            assert!(run.controls.same(&original.controls));
            entered.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(3)).unwrap();
            Ok(())
        })
        .unwrap();
    ready.recv_timeout(Duration::from_secs(3)).unwrap();
    let collection = activity.collect().unwrap();
    let before = collection.observe_workspace_tasks().unwrap();
    assert_eq!(before.tasks().next().unwrap().status, TaskStatus::Running);
    release.send(()).unwrap();
    let after = joined(&collection);
    collection.revalidate_workspace_tasks(&after).unwrap();
    assert!(collection.revalidate_workspace_tasks(&before).is_err());
    assert_eq!(
        after.activity.entries()[0].state,
        State::ReturnedRecoveryRequired
    );
    assert!(Arc::ptr_eq(task.resources.service(), &f.service));
    assert!(Arc::ptr_eq(task.resources.blobs(), &f.blobs));
    assert!(!after.activity.missing_coverage().is_empty());
}
#[test]
fn lost_handoff_preserves_original_resources_and_cannot_remint() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let admission = admission(&f, &activity);
    let original = admission.task.original;
    let task = Arc::downgrade(&admission.task);
    drop(admission);
    let collection = activity.collect().unwrap();
    let view = collection.observe_workspace_tasks().unwrap();
    assert_eq!(view.tasks().next().unwrap().status, TaskStatus::Unknown);
    assert_eq!(
        view.activity.entries()[0].state,
        State::LostRecoveryRequired
    );
    assert!(task.upgrade().is_some());
    assert!(activity
        .admit(Family::WorkspacePreparation, original)
        .is_err());
}
#[test]
fn closed_collection_refuses_scheduling_and_new_queue_mutation() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let admission = admission(&f, &activity);
    let task = Arc::clone(&admission.task);
    task.before_queue().unwrap();
    let collection = activity.collect().unwrap();
    assert!(task.before_queue().is_err());
    assert!(admission
        .spawn(|_| panic!("closed collection launched"))
        .is_err());
    assert_eq!(
        collection
            .observe_workspace_tasks()
            .unwrap()
            .tasks()
            .next()
            .unwrap()
            .status,
        TaskStatus::Unknown
    );
}
#[test]
fn returned_or_panicked_thread_never_settles_a_writer() {
    for panic in [false, true] {
        let f = Fixture::new();
        let activity = NativeActivity::new();
        let admission = admission(&f, &activity);
        let task = Arc::clone(&admission.task);
        admission
            .spawn(move |_| {
                assert!(!panic, "synthetic callback panic");
                Err("original failure".into())
            })
            .unwrap();
        let collection = activity.collect().unwrap();
        let view = joined(&collection);
        assert_eq!(task.state.lock().unwrap().returned, Some(false));
        assert_eq!(
            view.activity.entries()[0].state,
            State::ReturnedRecoveryRequired
        );
    }
}
#[test]
fn negative_controls_do_not_wait_on_retained_task_or_collection() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let admission = admission(&f, &activity);
    let task = Arc::clone(&admission.task);
    let (entered, ready) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    admission
        .spawn(move |run| {
            entered.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(3)).unwrap();
            assert!(run.controls.turn.load(Ordering::Acquire));
            Ok(())
        })
        .unwrap();
    ready.recv_timeout(Duration::from_secs(3)).unwrap();
    let collection = activity.collect().unwrap();
    let view = collection.observe_workspace_tasks().unwrap();
    {
        let _state = task.state.lock().unwrap();
        let _inner = activity.lock().unwrap();
        task.controls.cancel();
    }
    assert!(collection.revalidate_workspace_tasks(&view).is_err());
    release.send(()).unwrap();
    assert!(joined(&collection).tasks().next().unwrap().stop_requested);
}
#[test]
fn wrong_resources_request_core_or_ledger_executor_cannot_be_attached() {
    for variant in 0..4 {
        let f = Fixture::new();
        let other = Fixture::new();
        let activity = NativeActivity::new();
        let foreign = NativeActivity::new();
        let mut job = job(&f);
        let (ticket, resources) = ticket(&f, &activity, &job.request);
        let sources = if variant == 0 {
            ticket_for_other(&other, &activity, &job.request)
        } else {
            resources
        };
        if variant == 1 {
            job.request.command_id.push_str("-changed");
        }
        if variant == 2 {
            job.originating_core = Uuid::new_v4();
        }
        let executor =
            WorkspaceExecutor::with_activity(if variant == 3 { &foreign } else { &activity });
        assert!(ticket
            .workspace_task(&sources, &job, &executor, &Controls::default())
            .is_err());
        assert!(activity.lock().unwrap().workspace_tasks.is_empty());
    }
}
fn ticket_for_other(
    f: &Fixture,
    activity: &Arc<NativeActivity>,
    request: &PrepareAssignmentWorkspaceRequest,
) -> Arc<Resources> {
    ticket(f, activity, request).1
}
#[test]
fn missing_finished_handle_and_poison_never_become_joined_or_empty() {
    for poison in [false, true] {
        let f = Fixture::new();
        let activity = NativeActivity::new();
        let admission = admission(&f, &activity);
        let task = Arc::clone(&admission.task);
        admission.spawn(|_| Ok(())).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while task.state.lock().unwrap().returned.is_none() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        if poison {
            let task = Arc::clone(&task);
            assert!(std::thread::spawn(move || {
                let _state = task.state.lock().unwrap();
                panic!("poison");
            })
            .join()
            .is_err());
        } else {
            drop(task.state.lock().unwrap().handle.take().unwrap());
        }
        let collection = activity.collect().unwrap();
        if poison {
            assert!(collection.observe_workspace_tasks().is_err());
        } else {
            assert_eq!(
                collection
                    .observe_workspace_tasks()
                    .unwrap()
                    .tasks()
                    .next()
                    .unwrap()
                    .status,
                TaskStatus::Unknown
            );
        }
    }
}
#[test]
fn metadata_only_original_and_foreign_collection_never_prove_complete_membership() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let original = admission(&f, &activity);
    drop(original);
    let collection = activity.collect().unwrap();
    let observed = collection.observe_workspace_tasks().unwrap();
    assert!(NativeActivity::new()
        .collect()
        .unwrap()
        .revalidate_workspace_tasks(&observed)
        .is_err());
    let activity = NativeActivity::new();
    ticket(&f, &activity, &job(&f).request)
        .0
        .scope_returned()
        .unwrap();
    assert!(activity
        .collect()
        .unwrap()
        .observe_workspace_tasks()
        .is_err());
}
#[test]
fn ledger_can_drop_while_actual_thread_keeps_original_resources_without_cycle() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let admission = admission(&f, &activity);
    let task = Arc::downgrade(&admission.task);
    let owner = Arc::downgrade(&activity);
    let service = Arc::downgrade(&f.service);
    let (entered, ready) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let (done, completed) = mpsc::sync_channel(1);
    admission
        .spawn(move |run| {
            entered.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(3)).unwrap();
            assert!(Arc::ptr_eq(
                run.resources.service(),
                &service.upgrade().unwrap()
            ));
            done.send(()).unwrap();
            Ok(())
        })
        .unwrap();
    ready.recv_timeout(Duration::from_secs(3)).unwrap();
    drop(activity);
    assert!(owner.upgrade().is_none());
    assert!(task.upgrade().is_none());
    release.send(()).unwrap();
    completed.recv_timeout(Duration::from_secs(3)).unwrap();
}
#[test]
fn queued_worker_backlink_is_weak_and_lost_queue_keeps_resource_obligation() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let request = serde_json::from_value(serde_json::json!({"commandId":"queued-original","jobId":Uuid::new_v4(),"expectedJobRevision":1})).unwrap();
    let mut ticket = activity.admit(Family::Worker, Uuid::new_v4()).unwrap();
    let resources = ticket
        .bind_original(
            &f.service,
            &f.session,
            &f.blobs,
            &f.lease,
            resources::Scope::worker(&request).unwrap(),
        )
        .unwrap();
    ticket.begin().unwrap();
    let queue = ticket.workspace_worker_queue(&resources).unwrap();
    let weak = Arc::downgrade(&activity);
    let source = Arc::downgrade(&resources);
    drop(resources);
    drop(activity);
    assert!(weak.upgrade().is_none());
    assert!(source.upgrade().is_some());
    drop(queue);
    assert!(source.upgrade().is_none());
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
fn thread_teardown_join_releases_task_and_ledger_mutexes() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let admission = admission(&f, &activity);
    let task = Arc::clone(&admission.task);
    let (teardown, entered) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let mut release = ReleaseOnDrop(Some(release));
    let (released, cleanup) = mpsc::sync_channel(1);
    admission
        .spawn(move |_| {
            TEARDOWN.with(|slot| {
                *slot.borrow_mut() = Some(Teardown(Some(Box::new(move || {
                    let _ = teardown.send(());
                    let result = wait.recv_timeout(Duration::from_secs(3)).is_ok();
                    let _ = released.send(result);
                }))))
            });
            Ok(())
        })
        .unwrap();
    entered.recv_timeout(Duration::from_secs(3)).unwrap();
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
    let collection = Arc::new(activity.collect().unwrap());
    let observer = Arc::clone(&collection);
    let joined = std::thread::spawn(move || loop {
        if let Ok(view) = observer.observe_workspace_tasks() {
            if view
                .tasks()
                .all(|v| v.status == TaskStatus::JoinedRecoveryRequired)
            {
                break Ok(view);
            }
        }
        if Instant::now() >= deadline {
            break Err(UNAVAILABLE.to_string());
        }
        std::thread::yield_now();
    });
    loop {
        if task.state.try_lock().is_ok_and(|state| state.joining) {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert!(activity.inner.try_lock().is_ok());
    assert!(task.state.try_lock().is_ok());
    release.release();
    let observed = joined.join().unwrap().unwrap();
    assert!(
        cleanup.try_recv().unwrap(),
        "original TLS cleanup was not released"
    );
    assert_eq!(
        observed.tasks().next().unwrap().status,
        TaskStatus::JoinedRecoveryRequired
    );
}

#[test]
fn actual_join_result_survives_task_lock_contention_without_a_second_join() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let admission = admission(&f, &activity);
    let task = Arc::clone(&admission.task);
    admission.spawn(|_| Ok(())).unwrap();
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
        let result = observed.observe_workspace_tasks();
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
    let recovered = collection.observe_workspace_tasks().unwrap();
    assert_eq!(
        recovered.tasks().next().unwrap().status,
        TaskStatus::JoinedRecoveryRequired
    );
    collection.revalidate_workspace_tasks(&recovered).unwrap();
    assert_eq!(activity.lock().unwrap().workspace_tasks.len(), 1);
    let state = task.state.lock().unwrap();
    assert!(state.handle.is_none());
    assert!(!state.joining);
    assert_eq!(state.joined, Some(true));
}
