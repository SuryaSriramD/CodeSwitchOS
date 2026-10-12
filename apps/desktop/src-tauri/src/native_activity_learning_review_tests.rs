use super::*;
use crate::native_activity::resources::tests::Fixture as Sources;
use codeswitch_orchestrator::{
    learning::LearningScope,
    learning_review::{ReviewQueueRequest, ReviewSettingsRequest},
    Actor, Command, Operation,
};
use std::time::{Duration, Instant};
struct Fixture {
    sources: Sources,
    root: tempfile::TempDir,
    activity: Arc<NativeActivity>,
    runtime: Arc<Mutex<DesktopRuntime>>,
    scope: LearningScope,
}
impl Fixture {
    fn new() -> Self {
        let sources = Sources::new();
        let root = tempfile::tempdir().unwrap();
        let created = sources
            .service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Learning review custody".into(),
                    root_path: root.path().to_string_lossy().into_owned(),
                },
            })
            .unwrap();
        let runtime = sources.runtime();
        Self {
            sources,
            root,
            activity: NativeActivity::new(),
            runtime,
            scope: LearningScope {
                expected_project_id: created.project.unwrap().id.parse().unwrap(),
                expected_project_revision: created.revision,
            },
        }
    }
    fn request(&self) -> Request {
        Request {
            request_id: Uuid::new_v4(),
            operation: ReviewMetadataOperation::Settings(ReviewSettingsRequest {
                scope: self.scope.clone(),
                command_id: Uuid::new_v4(),
                expected_revision: 1,
                enabled: true,
            }),
        }
    }
    fn store(&self) -> codeswitch_storage::Store {
        codeswitch_storage::Store::open(
            self.runtime
                .lock()
                .unwrap()
                .application_directory
                .join("state.db"),
            &[71; 32],
        )
        .unwrap()
    }
    fn enabled(&self) -> bool {
        self.sources
            .service
            .learning_review_queue(
                &self.sources.session,
                &ReviewQueueRequest {
                    project: self.scope.expected_project_id,
                    after: 0,
                    upper_bound: None,
                    limit: 1,
                },
            )
            .unwrap()
            .settings
            .unwrap()
            .enabled
    }
}
fn returned(task: &Task) {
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
            return;
        }
        assert!(
            Instant::now() < end,
            "original learning metadata worker did not return"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}
fn completed(task: &Task) -> View {
    returned(task);
    task.join().unwrap();
    task.view().unwrap()
}
#[test]
fn exact_original_thread_is_retained_and_receipt_requires_join_and_publication_consumption() {
    let f = Fixture::new();
    let request = f.request();
    let task = admit(&f.activity, &f.runtime, request.clone()).unwrap();
    task.spawn().unwrap();
    returned(&task);
    assert!(f.enabled());
    let before = task.slot.lock().unwrap();
    assert!(before.returned && !before.joined);
    assert!(before.handle.is_some());
    let publication = before.publication;
    drop(before);
    assert!(
        acknowledge(&f.activity, request.request_id, publication).is_err(),
        "unoffered publication retired the owner"
    );
    let original = admit(&f.activity, &f.runtime, request.clone()).unwrap();
    assert!(Arc::ptr_eq(&original, &task));
    original.spawn().unwrap();
    let view = status(&f.activity, request.request_id).unwrap();
    assert!(view.joined && !view.recovery_required);
    assert!(
        matches!(view.result, Some(ReviewMetadataResult::Settings(ref s)) if s.enabled && s.revision == 2)
    );
    assert!(acknowledge(&f.activity, request.request_id, Uuid::new_v4()).is_err());
    acknowledge(&f.activity, request.request_id, view.publication.unwrap()).unwrap();
    assert!(list(&f.activity).unwrap().is_empty());
    acknowledge(&f.activity, request.request_id, view.publication.unwrap()).unwrap();
    assert!(!f
        .activity
        .inner
        .lock()
        .unwrap()
        .resources
        .contains_key(&(Family::LearningReview, request.request_id)));
    // A cold/recreated metadata observer can only read the same protected
    // settings command receipt; it cannot apply the toggle a second time.
    let again = admit(&f.activity, &f.runtime, request).unwrap();
    again.spawn().unwrap();
    let replay = completed(&again);
    assert!(
        matches!(replay.result, Some(ReviewMetadataResult::Settings(ref s)) if s.revision == 2)
    );
}
#[test]
fn independent_stop_remains_available_with_runtime_store_and_activity_locks_held() {
    let f = Fixture::new();
    let request = f.request();
    let task = admit(&f.activity, &f.runtime, request.clone()).unwrap();
    let store = f.store();
    let _gate = store.dispatch_guard().unwrap();
    let runtime = f.runtime.lock().unwrap();
    let activity = f.activity.inner.lock().unwrap();
    stop(&f.activity, request.request_id).unwrap();
    assert!(task.stopped.load(Ordering::Acquire));
    assert!(status(&f.activity, request.request_id).is_err());
    drop(activity);
    drop(runtime);
    drop(_gate);
    task.spawn().unwrap();
    let view = completed(&task);
    assert!(view.stopped && view.error.is_some() && view.result.is_none());
    assert!(!f.enabled());
}
#[test]
fn stop_of_actual_store_blocked_original_prevents_metadata_write_without_replacement() {
    let f = Fixture::new();
    let request = f.request();
    let task = admit(&f.activity, &f.runtime, request.clone()).unwrap();
    let store = f.store();
    let gate = store.dispatch_guard().unwrap();
    task.spawn().unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    // Runtime is acquired before the reply slot. Wait for the slot that the
    // original retains across its actual Store wait; runtime alone leaves a
    // scheduling interval where status can still return a pending view.
    while task.slot.try_lock().is_ok() {
        assert!(
            Instant::now() < end,
            "original never reached its Store wait"
        );
        std::thread::yield_now();
    }
    assert!(f.runtime.try_lock().is_err());
    stop(&f.activity, request.request_id).unwrap();
    assert!(status(&f.activity, request.request_id).is_err());
    drop(gate);
    assert!(completed(&task).error.is_some());
    assert!(!f.enabled());
    assert_eq!(
        f.activity.inner.lock().unwrap().learning_review_tasks.len(),
        1
    );
}
#[test]
fn queued_runtime_service_core_blob_and_lease_replacements_never_adopt_new_sources() {
    for changed in 0..4 {
        let f = Fixture::new();
        let replacement = Sources::new();
        let task = admit(&f.activity, &f.runtime, f.request()).unwrap();
        {
            let mut runtime = f.runtime.lock().unwrap();
            match changed {
                0 => runtime.service = Arc::clone(&replacement.service),
                1 => runtime.execution_session = Arc::clone(&replacement.session),
                2 => runtime.blobs = Arc::clone(&replacement.blobs),
                _ => runtime._application_lock = replacement.lease.try_clone().unwrap(),
            }
        }
        task.spawn().unwrap();
        let view = completed(&task);
        assert!(
            view.error.is_some() && view.result.is_none(),
            "replaced source {changed} accepted"
        );
        assert!(!f.enabled());
    }
}
#[test]
fn lifecycle_and_capture_fences_reject_original_queued_metadata_writes() {
    for deleting in [false, true] {
        let f = Fixture::new();
        let task = admit(&f.activity, &f.runtime, f.request()).unwrap();
        let capture = if deleting {
            let project = f.scope.expected_project_id;
            f.store().commit_with_inventory(&format!("project.lifecycle.v1.{project}"), 0, "review-delete-fence", &serde_json::json!({"schema_version":1,"project_id":project,"generation":1,"state":"deleting"}), &[], &[], &[], &codeswitch_storage::CommitInventory::project(&project.to_string(),0)).unwrap();
            None
        } else {
            Some(f.activity.collect().unwrap())
        };
        task.spawn().unwrap();
        let view = completed(&task);
        assert!(view.result.is_none() && view.error.is_some());
        assert_eq!(
            f.activity.inner.lock().unwrap().learning_review_tasks.len(),
            1
        );
        drop(capture);
        // Deleting projects intentionally cannot be read through the normal queue.
        if !deleting {
            assert!(!f.enabled());
        }
    }
}
#[test]
fn altered_original_request_and_poisoned_reply_never_release_retained_resources() {
    let f = Fixture::new();
    let request = f.request();
    let task = admit(&f.activity, &f.runtime, request.clone()).unwrap();
    let mut changed = request.clone();
    if let ReviewMetadataOperation::Settings(r) = &mut changed.operation {
        r.enabled = false;
    }
    assert!(admit(&f.activity, &f.runtime, changed).is_err());
    let poison = Arc::clone(&task);
    assert!(std::thread::spawn(move || {
        let _held = poison.slot.lock().unwrap();
        panic!("poison original publication");
    })
    .join()
    .is_err());
    assert!(task.spawn().is_err());
    assert!(acknowledge(&f.activity, request.request_id, Uuid::new_v4()).is_err());
    stop(&f.activity, request.request_id).unwrap();
    assert!(f
        .activity
        .inner
        .lock()
        .unwrap()
        .resources
        .contains_key(&(Family::LearningReview, request.request_id)));
    assert!(f.root.path().exists());
}

#[test]
fn reply_observer_contention_cannot_abort_original_metadata_execution() {
    let f = Fixture::new();
    let task = admit(&f.activity, &f.runtime, f.request()).unwrap();
    let runtime = f.runtime.lock().unwrap();
    task.spawn().unwrap();
    let reply = task.slot.lock().unwrap();
    drop(runtime);
    let end = Instant::now() + Duration::from_secs(5);
    while f.runtime.try_lock().is_ok() {
        assert!(
            Instant::now() < end,
            "original did not reach reply observer contention"
        );
        std::thread::yield_now();
    }
    assert!(!reply.returned);
    drop(reply);
    let view = completed(&task);
    assert!(view.error.is_none() && view.result.is_some());
    assert!(f.enabled());
}
#[test]
fn missing_task_with_any_surviving_custody_cannot_acknowledge_as_absent() {
    let f = Fixture::new();
    let request = f.request();
    let original = request.request_id;
    let _task = admit(&f.activity, &f.runtime, request).unwrap();
    f.activity
        .inner
        .lock()
        .unwrap()
        .learning_review_tasks
        .remove(&original);
    assert!(acknowledge(&f.activity, original, Uuid::new_v4()).is_err());
    stop(&f.activity, original).unwrap();
    assert!(f
        .activity
        .inner
        .lock()
        .unwrap()
        .resources
        .contains_key(&(Family::LearningReview, original)));
}
