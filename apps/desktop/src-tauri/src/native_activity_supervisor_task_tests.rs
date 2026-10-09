//! Actual Tauri blocking tasks and disposable native Store/paired-lock owners.
//! Callbacks do not create a qualified provider or manufacture a process proof.
use super::super::resources::tests::Fixture;
use super::*;
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

fn request() -> PrepareSupervisorRequest {
    serde_json::from_value(serde_json::json!({
        "commandId":"supervisor-task-original",
        "selection":{"expectedProjectId":"00000000-0000-0000-0000-000000000001","expectedSelectionRevision":1,"expectedTeamId":"00000000-0000-0000-0000-000000000002"},
        "expectedTeamRevision":1,"purpose":{"type":"planning","expectedObjectiveRevision":1,"expectedDraftRevision":0}
    })).unwrap()
}
fn ticket(f: &Fixture, activity: &Arc<NativeActivity>) -> (Ticket, Arc<Resources>) {
    let mut ticket = activity.admit(Family::Supervisor, Uuid::new_v4()).unwrap();
    let resources = ticket
        .bind_original(
            &f.service,
            &f.session,
            &f.blobs,
            &f.lease,
            resources::Scope::supervisor(&request()).unwrap(),
        )
        .unwrap();
    ticket.begin().unwrap();
    (ticket, resources)
}
fn admission(f: &Fixture, activity: &Arc<NativeActivity>) -> Admission {
    let (ticket, resources) = ticket(f, activity);
    ticket
        .supervisor_task(
            &resources,
            &request(),
            &Arc::new(SupervisorTurnRegistry::default()),
            &Arc::new(AtomicBool::new(false)),
            &Arc::new(AtomicBool::new(false)),
        )
        .unwrap()
}
fn joined(collection: &Collection) -> SupervisorObservation {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match collection.observe_supervisor_tasks() {
            Ok(view)
                if view
                    .tasks()
                    .all(|v| v.status == TaskStatus::JoinedRecoveryRequired) =>
            {
                return view
            }
            _ => {}
        }
        assert!(
            Instant::now() < deadline,
            "original supervisor task did not return and join"
        );
        std::thread::yield_now();
    }
}
#[test]
fn actual_handle_and_original_resources_precede_callback_and_join_never_settles() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let admission = admission(&f, &activity);
    let task = Arc::clone(&admission.task);
    let original = task.original;
    let expected = Arc::downgrade(&task);
    let (entered, ready) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    admission
        .spawn(move |run| {
            let task = expected.upgrade().unwrap();
            assert!(task.state.lock().unwrap().handle.is_some());
            assert!(Arc::ptr_eq(&task.resources, &run.resources));
            assert!(Arc::ptr_eq(&task.stop, &run.stop));
            assert!(Arc::ptr_eq(&task.shutdown, &run.shutdown));
            assert!(Arc::ptr_eq(&task.turns, &run.turns));
            entered.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(3)).unwrap();
            Ok(())
        })
        .unwrap();
    ready.recv_timeout(Duration::from_secs(3)).unwrap();
    let collection = activity.collect().unwrap();
    let running = collection.observe_supervisor_tasks().unwrap();
    assert_eq!(running.tasks().next().unwrap().status, TaskStatus::Running);
    assert_eq!(running.tasks().next().unwrap().original, original);
    release.send(()).unwrap();
    let view = joined(&collection);
    collection.revalidate_supervisor_tasks(&view).unwrap();
    assert!(collection.revalidate_supervisor_tasks(&running).is_err());
    assert_eq!(
        view.activity.entries()[0].state,
        State::ReturnedRecoveryRequired
    );
    assert!(!view.activity.missing_coverage().is_empty());
    assert!(Arc::ptr_eq(task.resources.service(), &f.service));
    assert!(Arc::ptr_eq(task.resources.session(), &f.session));
    assert!(Arc::ptr_eq(task.resources.blobs(), &f.blobs));
    assert!(task.state.lock().unwrap().handle.is_none());
}
#[test]
fn lost_outer_handoff_keeps_exact_task_sources_and_cannot_remint_original() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let admission = admission(&f, &activity);
    let id = admission.task.original;
    let weak = Arc::downgrade(&admission.task);
    drop(admission);
    let collection = activity.collect().unwrap();
    let observed = collection.observe_supervisor_tasks().unwrap();
    assert_eq!(observed.tasks().next().unwrap().status, TaskStatus::Unknown);
    assert_eq!(
        observed.activity.entries()[0].state,
        State::LostRecoveryRequired
    );
    assert!(weak.upgrade().is_some());
    assert!(activity.admit(Family::Supervisor, id).is_err());
    assert!(Arc::ptr_eq(
        weak.upgrade().unwrap().resources.service(),
        &f.service
    ));
}
#[test]
fn collection_closure_before_scheduling_never_enters_callback() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let admission = admission(&f, &activity);
    let collection = activity.collect().unwrap();
    assert!(admission
        .spawn(|_| panic!("closed collection entered producer"))
        .is_err());
    let observed = collection.observe_supervisor_tasks().unwrap();
    assert_eq!(observed.tasks().next().unwrap().status, TaskStatus::Unknown);
    assert_eq!(
        observed.activity.entries()[0].state,
        State::LostRecoveryRequired
    );
}
#[test]
fn admitted_ticket_cannot_install_task_after_collection_closed() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let (ticket, resources) = ticket(&f, &activity);
    let collection = activity.collect().unwrap();
    assert!(ticket
        .supervisor_task(
            &resources,
            &request(),
            &Arc::new(SupervisorTurnRegistry::default()),
            &Arc::new(AtomicBool::new(false)),
            &Arc::new(AtomicBool::new(false))
        )
        .is_err());
    assert!(collection.observe_supervisor_tasks().is_err());
    assert_eq!(
        collection.observe().unwrap().entries()[0].state,
        State::LostRecoveryRequired
    );
}
#[test]
fn error_or_panic_is_joined_recovery_with_original_sources_still_held() {
    for panic in [false, true] {
        let f = Fixture::new();
        let activity = NativeActivity::new();
        let admission = admission(&f, &activity);
        let task = Arc::clone(&admission.task);
        admission
            .spawn(move |_| {
                assert!(!panic, "original synthetic supervisor callback panic");
                Err("original preparation failed".into())
            })
            .unwrap();
        let collection = activity.collect().unwrap();
        let observed = joined(&collection);
        assert_eq!(
            observed.activity.entries()[0].state,
            State::ReturnedRecoveryRequired
        );
        assert_eq!(task.state.lock().unwrap().returned, Some(false));
        assert!(Arc::ptr_eq(task.resources.service(), &f.service));
    }
}
#[test]
fn negative_original_controls_do_not_wait_on_task_or_ledger_locks() {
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
            assert!(run.stop.load(Ordering::Acquire));
            assert!(run.shutdown.load(Ordering::Acquire));
            Ok(())
        })
        .unwrap();
    ready.recv_timeout(Duration::from_secs(3)).unwrap();
    let collection = activity.collect().unwrap();
    let before = collection.observe_supervisor_tasks().unwrap();
    {
        let _task = task.state.lock().unwrap();
        let _ledger = activity.lock().unwrap();
        task.stop.store(true, Ordering::Release);
        task.shutdown.store(true, Ordering::Release);
    }
    assert!(collection.revalidate_supervisor_tasks(&before).is_err());
    release.send(()).unwrap();
    let view = joined(&collection);
    assert!(view.tasks().next().unwrap().stop_requested);
    assert!(view.tasks().next().unwrap().shutdown_requested);
}
#[test]
fn unrelated_resource_owner_or_changed_original_request_refuses_transfer() {
    let first = Fixture::new();
    let other = Fixture::new();
    for wrong_request in [false, true] {
        let activity = NativeActivity::new();
        let (original, resources) = ticket(&first, &activity);
        let mut request = request();
        let sources = if wrong_request {
            request.expected_team_revision += 1;
            resources
        } else {
            ticket(&other, &activity).1
        };
        assert!(original
            .supervisor_task(
                &sources,
                &request,
                &Arc::new(SupervisorTurnRegistry::default()),
                &Arc::new(AtomicBool::new(false)),
                &Arc::new(AtomicBool::new(false))
            )
            .is_err());
        assert!(activity.lock().unwrap().supervisor_tasks.is_empty());
    }
}
#[test]
fn lost_actual_handle_cannot_be_repaired_by_returned_status() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let admission = admission(&f, &activity);
    let task = Arc::clone(&admission.task);
    let (done, completed) = mpsc::sync_channel(1);
    admission
        .spawn(move |_| {
            done.send(()).unwrap();
            Ok(())
        })
        .unwrap();
    completed.recv_timeout(Duration::from_secs(3)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if task.state.lock().unwrap().returned.is_some() {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    let handle = task.state.lock().unwrap().handle.take().unwrap();
    // Explicit corruption control: drop the actual finished handle, not the
    // retained source rows. Phase/return data must not recreate join authority.
    drop(handle);
    let collection = activity.collect().unwrap();
    assert_eq!(
        collection
            .observe_supervisor_tasks()
            .unwrap()
            .tasks()
            .next()
            .unwrap()
            .status,
        TaskStatus::Unknown
    );
}
#[test]
fn raw_metadata_ticket_without_actual_task_cannot_prove_family_absence() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let (ticket, _) = ticket(&f, &activity);
    ticket.scope_returned().unwrap();
    let collection = activity.collect().unwrap();
    assert!(collection.observe_supervisor_tasks().is_err());
    assert_eq!(collection.observe().unwrap().entries().len(), 1);
}
#[test]
fn dropped_activity_owner_does_not_cycle_through_original_live_task() {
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
            // Loss of the ledger never discards resources already on this actual
            // task stack. It does make all positive collection authority unavailable.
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
fn foreign_collection_and_poison_never_become_empty_or_joined() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let admission = admission(&f, &activity);
    let task = Arc::clone(&admission.task);
    drop(admission);
    let collection = activity.collect().unwrap();
    let observed = collection.observe_supervisor_tasks().unwrap();
    let foreign = NativeActivity::new().collect().unwrap();
    assert!(foreign.revalidate_supervisor_tasks(&observed).is_err());
    assert!(std::thread::spawn(move || {
        let _guard = task.state.lock().unwrap();
        panic!("poison original task slot");
    })
    .join()
    .is_err());
    assert!(collection.observe_supervisor_tasks().is_err());
}
