//! Actual native saved review/read producer fixture, no provider/application.
use super::*;
use crate::{
    application_lock::ApplicationOwnership,
    native_activity::{candidate_read, NativeActivity},
};
use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll, Waker},
};
fn read_to_end<T>(future: impl Future<Output = T>) -> T {
    struct Notified(std::sync::Mutex<bool>, std::sync::Condvar);
    impl std::task::Wake for Notified {
        fn wake(self: Arc<Self>) {
            *self.0.lock().unwrap() = true;
            self.1.notify_one();
        }
    }
    let notified = Arc::new(Notified(
        std::sync::Mutex::new(false),
        std::sync::Condvar::new(),
    ));
    let waker = Waker::from(Arc::clone(&notified));
    let mut cx = Context::from_waker(&waker);
    let mut future = Box::pin(future);
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        *notified.0.lock().unwrap() = false;
        if let Poll::Ready(value) = future.as_mut().poll(&mut cx) {
            return value;
        }
        // Real Wake drives the fixture; busy slot polling can itself cause the
        // production Store-held try_lock to refuse. The same deadline remains.
        let pending = notified.0.lock().unwrap();
        let (_ready, timeout) = notified
            .1
            .wait_timeout_while(
                pending,
                end.saturating_duration_since(Instant::now()),
                |ready| !*ready,
            )
            .unwrap();
        assert!(!timeout.timed_out() && Instant::now() < end);
    }
}

fn runtime(f: &Fixture) -> (Arc<Mutex<crate::DesktopRuntime>>, ApplicationOwnership) {
    let owner = ApplicationOwnership {
        base: codeswitch_storage::RetainedApplicationLock::acquire(
            f._temp.path().canonicalize().unwrap(),
        )
        .unwrap(),
        selected: None,
    };
    let runtime = f.runtime();
    runtime.lock().unwrap()._application_lock = owner.lease().unwrap();
    (runtime, owner)
}
fn shed(activity: &Arc<NativeActivity>, request: &ReviewReadRequest) -> candidate_read::TaskView {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(Some(view)) = candidate_read::refresh(activity, request) {
            if view.heavy_resources_shed {
                return view;
            }
        }
        assert!(Instant::now() < end, "original read did not shed");
        std::thread::yield_now();
    }
}
#[test]
fn actual_open_classify_and_journal_reads_join_before_shedding_and_cannot_remint_after_cache_loss()
{
    let f = Fixture::new();
    let request = candidate(&f);
    let (p, _shutdown) = parent();
    let saved = saved(&p, &f, &request);
    let (runtime, _lease) = runtime(&f);
    let activity = NativeActivity::new();
    let manifest = saved.receipt.unwrap().manifest_digest.unwrap();
    for (kind, manifest) in [
        (ReadKind::Inspect, None),
        (ReadKind::Open, None),
        (ReadKind::Classify, Some(manifest)),
        (ReadKind::RunHistory, None),
    ] {
        let original = ReviewReadRequest {
            request: request.clone(),
            read_id: Uuid::new_v4(),
        };
        let result = read_to_end(tracked_reads::read(
            &activity,
            &p,
            original.clone(),
            kind,
            manifest.clone(),
            None,
            || Ok(Arc::clone(&runtime)),
        ))
        .unwrap();
        assert_eq!(result.phase, ReadPhase::Complete);
        assert!(!result.in_flight && !result.application_available);
        let view = shed(&activity, &original);
        assert_eq!(view.joined, Some(true));
        assert!(view.original_timers_joined);
        let duplicate = read_to_end(tracked_reads::read(
            &activity,
            &p,
            original.clone(),
            kind,
            manifest.clone(),
            None,
            || panic!("duplicate resources"),
        ))
        .unwrap();
        assert_eq!(duplicate.revision, result.revision);
        p.reviews
            .reads
            .lock()
            .unwrap()
            .remove(&original.read_id)
            .unwrap();
        assert!(read_to_end(tracked_reads::read(
            &activity,
            &p,
            original,
            kind,
            manifest,
            None,
            || panic!("eviction is not fresh")
        ))
        .is_err());
    }
}
#[test]
fn lost_reply_and_stop_reach_same_original_with_broker_and_runtime_locked() {
    let f = Fixture::new();
    let request = candidate(&f);
    let (p, _shutdown) = parent();
    saved(&p, &f, &request);
    let (runtime, _lease) = runtime(&f);
    let activity = NativeActivity::new();
    let original = ReviewReadRequest {
        request,
        read_id: Uuid::new_v4(),
    };
    let (arrived, observed) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let wait = Mutex::new(wait);
    *p.reviews.hook.lock().unwrap() = Some(Arc::new(move |point| {
        if point == "readEntered" {
            arrived.send(()).unwrap();
            wait.lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
        }
    }));
    let mut pending = Box::pin(tracked_reads::read(
        &activity,
        &p,
        original.clone(),
        ReadKind::Inspect,
        None,
        None,
        || Ok(Arc::clone(&runtime)),
    ));
    let waker = Waker::noop();
    let mut cx = Context::from_waker(waker);
    assert!(matches!(
        Pin::as_mut(&mut pending).poll(&mut cx),
        Poll::Pending
    ));
    observed.recv_timeout(Duration::from_secs(5)).unwrap();
    drop(pending);
    {
        let _runtime = runtime.lock().unwrap();
        let _reads = p.reviews.reads.lock().unwrap();
        assert!(candidate_read::cancel(&activity, &original).unwrap());
        assert!(p.reviews.stop_read(&original).is_err()); // Status unavailable, signal already delivered.
    }
    release.send(()).unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        if p.reviews
            .read_view(&original)
            .unwrap()
            .is_some_and(|v| !v.in_flight)
        {
            break;
        }
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
    let recovered = read_to_end(tracked_reads::read(
        &activity,
        &p,
        original.clone(),
        ReadKind::Inspect,
        None,
        None,
        || panic!("no replacement"),
    ))
    .unwrap();
    assert_eq!(recovered.phase, ReadPhase::Stopped);
    let view = candidate_read::refresh(&activity, &original)
        .unwrap()
        .unwrap();
    assert!(!view.heavy_resources_shed);
}
#[test]
fn collection_refuses_before_runtime_and_original_callback() {
    let f = Fixture::new();
    let request = candidate(&f);
    let (p, _shutdown) = parent();
    saved(&p, &f, &request);
    let (runtime, _lease) = runtime(&f);
    let activity = NativeActivity::new();
    let original = ReviewReadRequest {
        request,
        read_id: Uuid::new_v4(),
    };
    let _collection = activity.collect().unwrap();
    assert!(read_to_end(tracked_reads::read(
        &activity,
        &p,
        original.clone(),
        ReadKind::Inspect,
        None,
        None,
        || panic!("collection closed before runtime")
    ))
    .is_err());
    assert!(p.reviews.read_view(&original).unwrap().is_none());
    drop(runtime);
}

fn complete_inspection(
    activity: &Arc<NativeActivity>,
    p: &Arc<CandidateBroker>,
    runtime: &Arc<Mutex<crate::DesktopRuntime>>,
    request: &ApplicationReviewRequest,
) -> ReviewReadRequest {
    let original = ReviewReadRequest {
        request: request.clone(),
        read_id: Uuid::new_v4(),
    };
    let result = read_to_end(tracked_reads::read(
        activity,
        p,
        original.clone(),
        ReadKind::Inspect,
        None,
        None,
        || Ok(Arc::clone(runtime)),
    ))
    .unwrap();
    assert_eq!(result.phase, ReadPhase::Complete);
    assert!(result.result.is_some());
    assert!(shed(activity, &original).heavy_resources_shed);
    original
}
fn lifecycle(store: &Store, project: Uuid, state: &str) {
    store.commit_with_inventory(
        &codeswitch_orchestrator::project_lifecycle::project_lifecycle_key(project),
        0, &format!("read-delivery-{state}"),
        &serde_json::json!({"schema_version":1,"project_id":project,"generation":1,"state":state}),
        &[], &[], &[], &codeswitch_storage::CommitInventory::project(&project.to_string(), 0),
    ).unwrap();
}
fn denied_delivery_keeps_original_stop(
    activity: &Arc<NativeActivity>,
    p: &Arc<CandidateBroker>,
    original: &ReviewReadRequest,
) {
    let task = candidate_read::original(activity, original)
        .unwrap()
        .unwrap();
    assert!(read_to_end(tracked_reads::status(activity, p, original)).is_err());
    assert!(read_to_end(tracked_reads::read(
        activity,
        p,
        original.clone(),
        ReadKind::Inspect,
        None,
        None,
        || panic!("occupied original must never extract replacement resources"),
    ))
    .is_err());
    assert!(read_to_end(tracked_reads::stop(activity, p, original)).is_err());
    assert!(task.stop.is_cancelled());
    assert!(task.requested.load(Ordering::Acquire));
    // The cache was retained for exact recovery, not exposed as permission.
    assert!(p
        .reviews
        .read_view(original)
        .unwrap()
        .unwrap()
        .result
        .is_some());
    assert!(Arc::ptr_eq(
        &task,
        &candidate_read::original(activity, original)
            .unwrap()
            .unwrap()
    ));
}
#[test]
fn shed_private_read_cache_needs_current_lifecycle_and_stop_stays_negative() {
    for state in ["deleting", "deleted"] {
        let f = Fixture::new();
        let request = candidate(&f);
        let (p, _shutdown) = parent();
        saved(&p, &f, &request);
        let (runtime, _lease) = runtime(&f);
        let activity = NativeActivity::new();
        let original = complete_inspection(&activity, &p, &runtime, &request);
        lifecycle(&f.store, request.project_id, state);
        denied_delivery_keeps_original_stop(&activity, &p, &original);
    }
}
#[test]
fn shed_private_read_cache_rejects_replaced_original_resources_and_current_core() {
    for replacement in 0..4 {
        let f = Fixture::new();
        let request = candidate(&f);
        let (p, _shutdown) = parent();
        saved(&p, &f, &request);
        let (runtime, _lease) = runtime(&f);
        let activity = NativeActivity::new();
        let original = complete_inspection(&activity, &p, &runtime, &request);
        let foreign = tempfile::tempdir().unwrap();
        fs::set_permissions(foreign.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let foreign_base = codeswitch_storage::RetainedApplicationLock::acquire(
            foreign.path().canonicalize().unwrap(),
        )
        .unwrap();
        {
            let mut current = runtime.lock().unwrap();
            match replacement {
                0 => {
                    current.service = Arc::new(CoordinatorService::new(
                        Store::open(f._temp.path().join("store.db"), &KEY).unwrap(),
                    ))
                }
                1 => {
                    current.blobs =
                        Arc::new(BlobStore::open(f._temp.path().join("blobs"), &KEY).unwrap())
                }
                2 => {
                    current._application_lock = ApplicationOwnership {
                        base: foreign_base,
                        selected: None,
                    }
                    .lease()
                    .unwrap()
                }
                _ => {
                    current.execution_session =
                        Arc::new(f.service.begin_execution_lifecycle().unwrap())
                }
            }
        }
        denied_delivery_keeps_original_stop(&activity, &p, &original);
    }
}
#[test]
fn deletion_after_actual_read_before_initial_reply_never_delivers_cached_content() {
    let f = Fixture::new();
    let request = candidate(&f);
    let (p, _shutdown) = parent();
    saved(&p, &f, &request);
    let (runtime, _lease) = runtime(&f);
    let activity = NativeActivity::new();
    let original = ReviewReadRequest {
        request: request.clone(),
        read_id: Uuid::new_v4(),
    };
    let store = Arc::new(Store::open(f._temp.path().join("store.db"), &KEY).unwrap());
    let changed = Arc::new(AtomicBool::new(false));
    let changed_at_return = Arc::clone(&changed);
    *p.reviews.hook.lock().unwrap() = Some(Arc::new(move |point| {
        if point == "readReservationsReleased" && !changed_at_return.swap(true, Ordering::SeqCst) {
            lifecycle(&store, request.project_id, "deleting");
        }
    }));
    assert!(read_to_end(tracked_reads::read(
        &activity,
        &p,
        original.clone(),
        ReadKind::Inspect,
        None,
        None,
        || Ok(Arc::clone(&runtime)),
    ))
    .is_err());
    assert!(changed.load(Ordering::SeqCst));
    assert!(p
        .reviews
        .read_view(&original)
        .unwrap()
        .unwrap()
        .result
        .is_some());
    denied_delivery_keeps_original_stop(&activity, &p, &original);
}
#[test]
fn source_replacement_after_cache_clone_discards_output_without_restarting_read() {
    let f = Fixture::new();
    let request = candidate(&f);
    let (p, _shutdown) = parent();
    saved(&p, &f, &request);
    let (runtime, _lease) = runtime(&f);
    let activity = NativeActivity::new();
    let original = complete_inspection(&activity, &p, &runtime, &request);
    let task = candidate_read::original(&activity, &original)
        .unwrap()
        .unwrap();
    let result = task.deliver(|_| {
        let view = p.reviews.read_view(&original)?;
        assert!(view.as_ref().unwrap().result.is_some());
        // Simulates a concurrent native runtime replacement, with no Store
        // recursion. The current delivery must discard its already cloned DTO.
        runtime.lock().unwrap().blobs =
            Arc::new(BlobStore::open(f._temp.path().join("blobs"), &KEY).unwrap());
        Ok(view)
    });
    assert!(result.is_err());
    denied_delivery_keeps_original_stop(&activity, &p, &original);
}

#[test]
fn same_gate_final_lifecycle_authentication_discards_already_cloned_cache() {
    let f = Fixture::new();
    let request = candidate(&f);
    let (p, _shutdown) = parent();
    saved(&p, &f, &request);
    let (runtime, _lease) = runtime(&f);
    let activity = NativeActivity::new();
    let original = complete_inspection(&activity, &p, &runtime, &request);
    lifecycle(&f.store, request.project_id, "active");
    let sql = rusqlite::Connection::open(f._temp.path().join("store.db")).unwrap();
    sql.pragma_update(None, "key", format!("x'{}'", "13".repeat(32)))
        .unwrap();
    let task = candidate_read::original(&activity, &original)
        .unwrap()
        .unwrap();
    let mut cloned = false;
    let result = task.deliver(|_| {
        let view = p.reviews.read_view(&original)?;
        assert!(view.as_ref().unwrap().result.is_some());
        cloned = true;
        // A noncooperating disposable corruption connection deliberately
        // bypasses the native dispatch. No authentic replacement is invented.
        assert_eq!(
            sql.execute(
                "UPDATE projections SET value_json='{}' WHERE projection_key=?1",
                [
                    codeswitch_orchestrator::project_lifecycle::project_lifecycle_key(
                        request.project_id
                    )
                ],
            )
            .unwrap(),
            1
        );
        Ok(view)
    });
    assert!(cloned && result.is_err());
    denied_delivery_keeps_original_stop(&activity, &p, &original);
}

#[path = "integration_candidate_delivery_tests.rs"]
mod delivery_tests;
