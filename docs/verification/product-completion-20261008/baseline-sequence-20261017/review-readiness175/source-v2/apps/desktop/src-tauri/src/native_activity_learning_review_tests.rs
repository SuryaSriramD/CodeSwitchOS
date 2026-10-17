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
        if task.slot.try_lock().is_ok_and(|slot| slot.returned) {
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
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(view) = task.view() {
            if view.joined {
                return view;
            }
        }
        assert!(
            Instant::now() < end,
            "original learning metadata worker did not join"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}
pub(super) struct TlsCleanup {
    entered: mpsc::Sender<()>,
    release: mpsc::Receiver<()>,
}
impl Drop for TlsCleanup {
    fn drop(&mut self) {
        let _ = self.entered.send(());
        // The parent retains a release-on-drop guard; this upper bound also
        // prevents a failed test from trapping a native TLS destructor forever.
        let _ = self.release.recv_timeout(Duration::from_secs(10));
    }
}
thread_local! {
    static CLEANUP: std::cell::RefCell<Option<TlsCleanup>> = const { std::cell::RefCell::new(None) };
}
pub(super) fn install_cleanup(value: TlsCleanup) {
    CLEANUP.with(|slot| *slot.borrow_mut() = Some(value));
}
pub(super) struct PanicPayload {
    entered: mpsc::Sender<()>,
    release: mpsc::Receiver<()>,
}
impl Drop for PanicPayload {
    fn drop(&mut self) {
        let _ = self.entered.send(());
        let _ = self.release.recv_timeout(Duration::from_secs(10));
        panic!("fixture panic payload destructor");
    }
}
struct ReleaseOnDrop(Option<mpsc::Sender<()>>);
impl ReleaseOnDrop {
    fn release(&mut self) {
        if let Some(sender) = self.0.take() {
            let _ = sender.send(());
        }
    }
}
impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        self.release();
    }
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
    assert!(before.observer.is_some());
    assert!(before.handle.is_some() || before.joining || before.native_joined);
    let publication = before.publication;
    drop(before);
    assert!(
        acknowledge(&f.activity, request.request_id, publication).is_err(),
        "unoffered publication retired the owner"
    );
    let original = admit(&f.activity, &f.runtime, request.clone()).unwrap();
    assert!(Arc::ptr_eq(&original, &task));
    original.spawn().unwrap();
    let view = completed(&task);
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
    // Keep the original off its runtime until the retained join observer has
    // taken its handle and released the reply slot.
    let runtime = f.runtime.lock().unwrap();
    task.spawn().unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    while !task
        .slot
        .try_lock()
        .is_ok_and(|slot| slot.joining && slot.handle.is_none())
    {
        assert!(
            Instant::now() < end,
            "original join observer did not take its handle"
        );
        std::thread::yield_now();
    }
    assert!(
        Instant::now() < end,
        "original join observer did not take its handle"
    );
    drop(runtime);
    // The observer now waits on the original native join and cannot take the
    // slot again before the original returns. Both waits share one deadline.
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
    assert!(
        Instant::now() < end,
        "original never reached its Store wait"
    );
    assert!(f.runtime.try_lock().is_err());
    stop(&f.activity, request.request_id).unwrap();
    // Status stays nonblocking. A pending view must retain the stopped
    // original without publishing a result before its actual join.
    if let Ok(pending) = status(&f.activity, request.request_id) {
        assert_eq!(pending.request_id, request.request_id);
        assert_eq!(pending.project, request.operation.project());
        assert!(pending.stopped && !pending.joined);
        assert!(pending.result.is_none() && pending.publication.is_none());
    }
    drop(gate);
    let stopped = completed(&task);
    assert!(stopped.stopped && stopped.error.is_some() && stopped.result.is_none());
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

#[test]
fn original_tls_cleanup_keeps_status_list_stop_responsive_and_blocks_retirement() {
    let f = Fixture::new();
    let request = f.request();
    let task = admit(&f.activity, &f.runtime, request.clone()).unwrap();
    let (entered, arrived) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let mut release = ReleaseOnDrop(Some(release));
    *task.cleanup.lock().unwrap() = Some(TlsCleanup {
        entered,
        release: wait,
    });
    task.spawn().unwrap();
    arrived.recv_timeout(Duration::from_secs(5)).unwrap();
    let token = task.slot.lock().unwrap().publication;
    let activity = Arc::clone(&f.activity);
    let original = request.request_id;
    let (reply, receive) = mpsc::channel();
    let observer = std::thread::spawn(move || {
        let end = Instant::now() + Duration::from_secs(2);
        stop(&activity, original).unwrap();
        loop {
            if let (Ok(view), Ok(rows)) = (status(&activity, original), list(&activity)) {
                let rejected = acknowledge(&activity, original, token).is_err();
                reply.send((view, rows, rejected)).unwrap();
                break;
            }
            assert!(Instant::now() < end, "original TLS observer did not reply");
            std::thread::yield_now();
        }
    });
    let (view, rows, rejected) = receive.recv_timeout(Duration::from_secs(2)).unwrap();
    observer.join().unwrap();
    assert!(view.returned && !view.joined && view.result.is_none() && view.publication.is_none());
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].joined && rejected);
    assert!(task.stopped.load(Ordering::Acquire));
    assert!(task.slot.try_lock().is_ok());
    assert!(f.runtime.try_lock().is_ok());
    let inner = f.activity.inner.try_lock().unwrap();
    assert!(inner
        .resources
        .contains_key(&(Family::LearningReview, original)));
    assert!(Arc::ptr_eq(
        inner.learning_review_tasks.get(&original).unwrap(),
        &task
    ));
    drop(inner);
    release.release();
    let final_view = completed(&task);
    assert!(
        matches!(final_view.result, Some(ReviewMetadataResult::Settings(ref settings)) if settings.revision == 2)
    );
    acknowledge(&f.activity, original, final_view.publication.unwrap()).unwrap();
    assert!(list(&f.activity).unwrap().is_empty());
}

#[test]
fn panic_payload_cleanup_holds_original_without_holding_reply_or_stop_locks() {
    let f = Fixture::new();
    let request = f.request();
    let task = admit(&f.activity, &f.runtime, request.clone()).unwrap();
    let (entered, arrived) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let mut release = ReleaseOnDrop(Some(release));
    *task.panic_payload.lock().unwrap() = Some(PanicPayload {
        entered,
        release: wait,
    });
    task.spawn().unwrap();
    arrived.recv_timeout(Duration::from_secs(5)).unwrap();
    let activity = Arc::clone(&f.activity);
    let original = request.request_id;
    let (reply, receive) = mpsc::channel();
    let observer = std::thread::spawn(move || {
        let end = Instant::now() + Duration::from_secs(2);
        stop(&activity, original).unwrap();
        loop {
            if let Ok(view) = status(&activity, original) {
                reply.send(view).unwrap();
                break;
            }
            assert!(
                Instant::now() < end,
                "original panic observer did not reply"
            );
            std::thread::yield_now();
        }
    });
    let pending = receive.recv_timeout(Duration::from_secs(2)).unwrap();
    observer.join().unwrap();
    assert!(pending.returned && !pending.joined && pending.recovery_required);
    assert!(pending.result.is_none() && pending.publication.is_none());
    assert!(!f.enabled());
    release.release();
    let view = completed(&task);
    assert!(view.recovery_required && view.error.is_some() && view.result.is_none());
    assert!(acknowledge(&f.activity, original, view.publication.unwrap()).is_err());
    let inner = f.activity.inner.lock().unwrap();
    assert!(inner
        .resources
        .contains_key(&(Family::LearningReview, original)));
    assert!(Arc::ptr_eq(
        inner.learning_review_tasks.get(&original).unwrap(),
        &task
    ));
}

#[test]
fn joined_result_survives_activity_contention_and_exact_resources_are_required_for_ack() {
    let f = Fixture::new();
    let request = f.request();
    let task = admit(&f.activity, &f.runtime, request.clone()).unwrap();
    task.spawn().unwrap();
    let view = completed(&task);
    let publication = view.publication.unwrap();
    let inner = f.activity.inner.lock().unwrap();
    assert!(acknowledge(&f.activity, request.request_id, publication).is_err());
    drop(inner);
    let observed = status(&f.activity, request.request_id).unwrap();
    assert_eq!(observed.publication, Some(publication));
    assert!(
        matches!(observed.result, Some(ReviewMetadataResult::Settings(ref settings)) if settings.revision == 2)
    );
    let held = f
        .activity
        .inner
        .lock()
        .unwrap()
        .resources
        .get(&(Family::LearningReview, request.request_id))
        .unwrap()
        .clone();
    let other_request = f.request();
    let other = admit(&f.activity, &f.runtime, other_request).unwrap();
    let replacement = other.resources.lock().unwrap().as_ref().unwrap().clone();
    f.activity
        .inner
        .lock()
        .unwrap()
        .resources
        .insert((Family::LearningReview, request.request_id), replacement);
    assert!(acknowledge(&f.activity, request.request_id, publication).is_err());
    assert!(!task.slot.lock().unwrap().consumed);
    f.activity
        .inner
        .lock()
        .unwrap()
        .resources
        .insert((Family::LearningReview, request.request_id), held);
    acknowledge(&f.activity, request.request_id, publication).unwrap();
    assert!(status(&f.activity, request.request_id).is_err());
    assert!(f.enabled());
}
