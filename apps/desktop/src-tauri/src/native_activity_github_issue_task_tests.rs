use super::*;
use crate::native_activity::resources::tests::Fixture;
use std::time::{Duration, Instant};
fn selection() -> Selection {
    Selection {
        session: Uuid::new_v4(),
        task: IssueTaskSelection {
            project: Uuid::new_v4(),
            project_revision: 1,
            issue_action: Uuid::new_v4(),
            provider: codeswitch_orchestrator::Provider::Codex,
            title: "Local issue".into(),
            instructions: "Original issue context".into(),
        },
    }
}
fn negative_original(
    activity: &Arc<NativeActivity>,
    runtime: &Arc<Mutex<DesktopRuntime>>,
) -> Arc<Task> {
    let request = selection();
    let allocation = NativeIssueAllocation::new(request.task.clone()).unwrap();
    let original = allocation.original();
    let project = allocation.project();
    let stop = allocation.stop();
    let current = runtime.lock().unwrap();
    let resources = Resources::github_issue_task(&current, original, project).unwrap();
    let mut inner = activity.inner.lock().unwrap();
    let generation = next(&mut inner).unwrap();
    let task = Arc::new(Task {
        activity: Arc::downgrade(activity),
        runtime: Arc::downgrade(runtime),
        resources: Arc::clone(&resources),
        original,
        project,
        session: request.session,
        issue_action: request.task.issue_action,
        generation,
        stop: stop.clone(),
        parent: current.workspace_root.join("issue-copies"),
        owner: Mutex::new(Owner {
            allocation: Some(allocation),
            context: None,
            task: None,
        }),
        slot: Mutex::new(Slot::default()),
        before_work: Mutex::new(None),
    });
    activity
        .github_issue_controls
        .lock()
        .unwrap()
        .insert(original, stop);
    inner.entries.insert(
        (Family::GithubIssueTask, original),
        Entry {
            family: Family::GithubIssueTask,
            original,
            generation,
            state: State::Held,
            attempted: true,
        },
    );
    inner
        .resources
        .insert((Family::GithubIssueTask, original), resources);
    inner.github_issue_tasks.insert(original, Arc::clone(&task));
    task
}
fn finished(task: &Task) {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        // Status deliberately uses try_lock while the same original worker or
        // its retained observer publishes. Temporary contention is not a
        // completed join and must not start another operation or reset time.
        if task.view().is_ok_and(|view| view.joined) {
            return;
        }
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
}
#[test]
fn unqualified_session_and_repeated_original_never_make_copy_or_remote_authority() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    assert!(prepare(&activity, &runtime, selection()).is_err());
    assert!(activity.inner.lock().unwrap().github_issue_tasks.is_empty());
    let task = negative_original(&activity, &runtime);
    task.start().unwrap();
    finished(&task);
    assert!(task.start().is_err());
    assert!(task.view().unwrap().result.is_none());
    assert!(task.owner.lock().unwrap().task.is_none());
    assert!(!task.parent.exists());
    assert!(activity
        .inner
        .lock()
        .unwrap()
        .resources
        .contains_key(&(Family::GithubIssueTask, task.original)));
}
#[test]
fn original_join_and_status_remain_independent_of_tls_cleanup_and_stop() {
    struct Exit(Option<Box<dyn FnOnce()>>);
    impl Drop for Exit {
        fn drop(&mut self) {
            if let Some(action) = self.0.take() {
                action();
            }
        }
    }
    thread_local! { static EXIT:std::cell::RefCell<Option<Exit>>=const{std::cell::RefCell::new(None)}; }
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let task = negative_original(&activity, &runtime);
    let (entered, waiting) = std::sync::mpsc::sync_channel(1);
    let (release, continued) = std::sync::mpsc::sync_channel(1);
    *task.before_work.lock().unwrap() = Some(Box::new(move || {
        EXIT.with_borrow_mut(|value| {
            *value = Some(Exit(Some(Box::new(move || {
                entered.send(()).unwrap();
                continued.recv_timeout(Duration::from_secs(5)).unwrap();
            }))))
        });
    }));
    task.start().unwrap();
    waiting.recv_timeout(Duration::from_secs(5)).unwrap();
    let original = task.original;
    let control = Arc::clone(&activity);
    let (respond, received) = std::sync::mpsc::sync_channel(1);
    let observing = std::thread::spawn(move || {
        let view = status(&control, original);
        let stopped = stop(&control, original);
        respond.send((view, stopped)).unwrap();
    });
    let responsive = received.recv_timeout(Duration::from_secs(2));
    release.send(()).unwrap();
    observing.join().unwrap();
    let (view, stopped) = responsive.expect("status waited for original TLS teardown");
    assert!(!view.unwrap().joined);
    stopped.unwrap();
    finished(&task);
    assert!(task.view().unwrap().stopped);
    assert!(task.view().unwrap().result.is_none());
}
