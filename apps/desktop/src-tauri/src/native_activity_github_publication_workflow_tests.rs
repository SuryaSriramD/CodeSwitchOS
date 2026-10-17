use super::*;
use crate::native_activity::resources::tests::Fixture;
use codeswitch_orchestrator::external_connections::{
    publication_grant::{GrantSelection, PublicationRight},
    publication_profile::GithubPublicationConfiguration,
};
use std::time::{Duration, Instant};
fn retained(
    activity: &Arc<NativeActivity>,
    runtime: &Arc<Mutex<DesktopRuntime>>,
) -> (Arc<Task>, Selection) {
    let setup = github_publication_credential::prepare(
        activity,
        GithubPublicationConfiguration::for_repository("org", "repo").unwrap(),
        || Ok(Arc::clone(runtime)),
    )
    .unwrap();
    let project = Uuid::new_v4();
    let grant = github_publication_grant::retain_for_workflow_test(
        activity,
        GrantSelection {
            setup_original: setup.original,
            project,
            project_revision: 1,
            working_copy_id: "original".into(),
            rights: vec![
                PublicationRight::DraftPullRequest,
                PublicationRight::NewBranch,
            ],
        },
    )
    .unwrap();
    let selection = Selection {
        grant: grant.original,
        preview: Uuid::new_v4(),
        check: NativeCheckEvidenceRef {
            format: 1,
            project_id: project,
            batch_id: Uuid::new_v4(),
            command_id: "inert-negative-selection".into(),
            event_id: Uuid::new_v4(),
            event_sequence: 1,
            revision: 1,
            source_digest: "a".repeat(64),
        },
    };
    // Grant custody is retained without starting an unrelated preview worker.
    // Keep the existing exact-absence checks before retrying this same negative
    // source selection, under its original finite bound.
    let deadline = Instant::now() + Duration::from_secs(5);
    let task = loop {
        match retain(activity, selection.clone()) {
            Ok(task) => break task,
            Err(_) => {
                let inner = activity.inner.lock().unwrap();
                assert!(inner.github_publication_workflow_tasks.is_empty());
                assert!(!inner
                    .entries
                    .keys()
                    .any(|(family, _)| *family == Family::GithubPublicationWorkflow));
                assert!(!inner
                    .resources
                    .keys()
                    .any(|(family, _)| *family == Family::GithubPublicationWorkflow));
                drop(inner);
                assert!(
                    Instant::now() < deadline,
                    "original workflow admission stayed unavailable"
                );
                std::thread::yield_now();
            }
        }
    };
    (task, selection)
}
fn finish(task: &Arc<Task>) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        task.advance();
        if task.workers.lock().unwrap().prepare.joined {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "original preparation thread did not join"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}
#[test]
fn original_preparation_retry_and_stop_cannot_manufacture_qualification() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let (task, selection) = retained(&activity, &runtime);
    task.start(Stage::Prepare, None).unwrap();
    finish(&task);
    let recovered = prepare(&activity, selection).unwrap();
    assert_eq!(recovered.original, task.original);
    assert!(recovered.approval.is_none());
    assert!(recovered.outcome.is_none());
    let owner = task.owner.lock().unwrap();
    assert!(owner.workflow.is_none());
    assert!(owner.qualification.is_none());
    assert!(owner.transport.is_none());
    drop(owner);
    assert!(approve(&activity, task.original, "a".repeat(64)).is_err());
    assert!(activate(&activity, task.original).is_err());
    assert!(prepare_action(&activity, task.original, None, false).is_err());
    assert!(submit_action(&activity, task.original, Uuid::new_v4()).is_err());
    stop(&activity, task.original).unwrap();
    assert!(status(&activity, task.original).unwrap().stopped);
    assert!(task.workers.lock().unwrap().prepare.joined);
    assert!(activity
        .inner
        .lock()
        .unwrap()
        .entries
        .contains_key(&(Family::GithubPublicationWorkflow, task.original)));
}
#[test]
fn actual_original_worker_precedes_release_and_stop_is_independent_of_native_waits() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let (task, _) = retained(&activity, &runtime);
    let (entered, waiting) = std::sync::mpsc::channel();
    let (release, continued) = std::sync::mpsc::channel();
    *task.before_work.lock().unwrap() = Some(Box::new(move || {
        entered.send(()).unwrap();
        continued.recv().unwrap();
    }));
    // Retained grant preview work can briefly own the activity ledger. Retry
    // only an unattempted original, sharing the worker's five-second entry bound.
    let entry_deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(
            Instant::now() < entry_deadline,
            "original start stayed unavailable"
        );
        match task.start(Stage::Prepare, None) {
            Ok(()) => break,
            Err(_) => {
                let workers = task.workers.lock().unwrap();
                assert!(!workers.prepare.attempted);
                assert!(workers.prepare.handle.is_none());
                assert!(workers.prepare.observer.is_none());
                assert!(!task.control.stopped());
                drop(workers);
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }
    waiting
        .recv_timeout(entry_deadline.saturating_duration_since(Instant::now()))
        .unwrap();
    assert!(
        Instant::now() < entry_deadline,
        "original worker entry exceeded its five-second bound"
    );
    {
        let workers = task.workers.lock().unwrap();
        assert!(workers.prepare.handle.is_some() || workers.prepare.joining);
        assert!(workers.prepare.observer.is_some());
    }
    let held_runtime = runtime.lock().unwrap();
    let held_owner = task.owner.lock().unwrap();
    let held_activity = activity.inner.lock().unwrap();
    let original = task.original;
    let controller = Arc::clone(&activity);
    let (sent, received) = std::sync::mpsc::channel();
    let negative = std::thread::spawn(move || {
        let result = stop(&controller, original);
        sent.send(result).unwrap();
    });
    let responsive = received.recv_timeout(Duration::from_secs(5));
    drop(held_activity);
    drop(held_owner);
    drop(held_runtime);
    release.send(()).unwrap();
    negative.join().unwrap();
    responsive.unwrap().unwrap();
    finish(&task);
    assert!(task.control.stopped());
    assert!(task.owner.lock().unwrap().workflow.is_none());
    assert!(task.view().unwrap().approval.is_none());
}
#[test]
fn replaced_original_resource_entry_never_publishes_or_retires_another_owner() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let (task, _) = retained(&activity, &runtime);
    let replacement = task
        .resources
        .github_publication_workflow(task.original, task.project)
        .unwrap();
    assert!(!Arc::ptr_eq(&replacement, &task.resources));
    activity.inner.lock().unwrap().resources.insert(
        (Family::GithubPublicationWorkflow, task.original),
        Arc::clone(&replacement),
    );
    task.start(Stage::Prepare, None).unwrap_err();
    assert!(!task.workers.lock().unwrap().prepare.attempted);
    assert!(Arc::ptr_eq(
        activity
            .inner
            .lock()
            .unwrap()
            .resources
            .get(&(Family::GithubPublicationWorkflow, task.original))
            .unwrap(),
        &replacement
    ));
    assert!(task.owner.lock().unwrap().workflow.is_none());
    stop(&activity, task.original).unwrap();
    assert!(task.control.stopped());
}

struct Teardown(Option<Box<dyn FnOnce()>>);
impl Drop for Teardown {
    fn drop(&mut self) {
        if let Some(run) = self.0.take() {
            run();
        }
    }
}
thread_local! { static TEARDOWN: std::cell::RefCell<Option<Teardown>> = const { std::cell::RefCell::new(None) }; }
#[test]
fn actual_tls_join_never_blocks_status_stop_or_original_slot() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let (task, _) = retained(&activity, &runtime);
    let (teardown, entered) = std::sync::mpsc::sync_channel(1);
    let (release, wait) = std::sync::mpsc::sync_channel(1);
    *task.before_work.lock().unwrap() = Some(Box::new(move || {
        TEARDOWN.with(|slot| {
            *slot.borrow_mut() = Some(Teardown(Some(Box::new(move || {
                teardown.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(5)).unwrap();
            }))))
        });
    }));
    // The real grant preview started by retained() can briefly own the activity
    // ledger. A refused start before attempted is set has not launched this
    // original; keep its admission and TLS entry within the same five seconds.
    let entry_deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match task.start(Stage::Prepare, None) {
            Ok(()) => break,
            Err(_) => {
                let workers = task.workers.lock().unwrap();
                assert!(!workers.prepare.attempted);
                assert!(workers.prepare.handle.is_none());
                assert!(workers.prepare.observer.is_none());
                assert!(!task.control.stopped());
                drop(workers);
                assert!(
                    Instant::now() < entry_deadline,
                    "original start stayed unavailable"
                );
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }
    entered
        .recv_timeout(entry_deadline.saturating_duration_since(Instant::now()))
        .unwrap();
    let controller = Arc::clone(&activity);
    let original = task.original;
    let (sent, received) = std::sync::mpsc::sync_channel(1);
    let observer = std::thread::spawn(move || {
        let observed = status(&controller, original);
        let stopped = stop(&controller, original);
        sent.send((observed, stopped)).unwrap();
    });
    let responsive = received.recv_timeout(Duration::from_secs(2));
    {
        let workers = task.workers.try_lock().unwrap();
        assert!(workers.prepare.observer.is_some());
        assert!(!workers.prepare.joined);
        assert!(workers.prepare.pending.is_none());
    }
    assert!(activity.inner.try_lock().is_ok());
    release.send(()).unwrap();
    observer.join().unwrap();
    let (observed, stopped) = responsive.expect("status or Stop blocked on TLS teardown");
    observed.unwrap();
    stopped.unwrap();
    finish(&task);
    assert!(task.control.stopped());
    assert!(task.workers.lock().unwrap().prepare.observer.is_none());
}
