use super::*;
use crate::ide_workspace::tests::Fixture;
fn receipt(project: Uuid) -> NativeProcessReceipt {
    let event = Uuid::new_v4();
    NativeProcessReceipt {
        project_id: project,
        process_run_id: Uuid::new_v4(),
        command_id: event,
        event_id: Some(event),
        revision: 2,
        project_sequence: 1,
        request_digest: "a".repeat(64),
        duplicate: false,
        execution_available: false,
    }
}
fn until(mut condition: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(12);
    while !condition() {
        assert!(
            Instant::now() < end,
            "original metadata thread did not finish"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn joined(registry: &Registry, project: Uuid, event: Uuid) -> ReviewEnqueueView {
    until(|| {
        registry
            .list(project)
            .unwrap()
            .iter()
            .any(|v| v.reference.command_id == event && (v.joined || v.recovery_required))
    });
    registry
        .list(project)
        .unwrap()
        .into_iter()
        .find(|v| v.reference.command_id == event)
        .unwrap()
}
#[test]
fn blocked_store_never_blocks_foreground_delivery_and_stop_only_cancels_metadata() {
    let f = Fixture::new();
    let registry = Arc::new(Registry::default());
    let store =
        codeswitch_storage::Store::open(f.root.parent().unwrap().join("state.db"), &[71; 32])
            .unwrap();
    let gate = store.dispatch_guard().unwrap();
    let parent_stop = Arc::new(AtomicBool::new(false));
    let request = receipt(f.scope.expected_project_id);
    let started = Instant::now();
    let first = registry
        .submit(&f.backend, None, Arc::clone(&parent_stop), &request)
        .unwrap()
        .unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "optional preparation delayed receipt handoff"
    );
    assert!(!first.returned);
    let entry = registry
        .entry(request.project_id, request.command_id)
        .unwrap();
    assert!(
        entry.handles.lock().unwrap().observer.is_some(),
        "actual join observer must precede process ACK"
    );
    let deadline = entry.deadline;
    let duplicate = registry
        .submit(&f.backend, None, Arc::clone(&parent_stop), &request)
        .unwrap()
        .unwrap();
    assert_eq!(first.reference, duplicate.reference);
    assert_eq!(
        deadline,
        registry
            .entry(request.project_id, request.command_id)
            .unwrap()
            .deadline
    );
    registry
        .stop(request.project_id, request.command_id)
        .unwrap();
    assert!(
        !parent_stop.load(Ordering::Acquire),
        "metadata Stop must not stop or release its process"
    );
    assert!(registry
        .acknowledge(request.project_id, request.command_id, Uuid::new_v4())
        .is_err());
    drop(gate);
    let view = joined(&registry, request.project_id, request.command_id);
    assert!(view.receipt.unwrap().omitted.is_some());
    assert!(!view.recovery_required);
    let publication = view.publication.unwrap();
    let ack = registry
        .acknowledge(request.project_id, request.command_id, publication)
        .unwrap();
    assert!(ack.acknowledged && ack.history_only);
    assert!(
        registry
            .acknowledge(request.project_id, request.command_id, publication)
            .unwrap()
            .acknowledged
    );
    assert!(registry
        .entry(request.project_id, request.command_id)
        .is_err());
    let historical = registry
        .submit(&f.backend, None, Arc::new(AtomicBool::new(false)), &request)
        .unwrap()
        .unwrap();
    assert!(historical.history_only && historical.acknowledged);
    assert!(registry
        .entry(request.project_id, request.command_id)
        .is_err());
}
#[test]
fn four_pending_originals_omit_new_optional_work_then_known_joins_restore_capacity() {
    let f = Fixture::new();
    let registry = Arc::new(Registry::default());
    let store =
        codeswitch_storage::Store::open(f.root.parent().unwrap().join("state.db"), &[71; 32])
            .unwrap();
    let gate = store.dispatch_guard().unwrap();
    let parent_stop = Arc::new(AtomicBool::new(false));
    let mut originals = vec![];
    for _ in 0..CAPACITY {
        let r = receipt(f.scope.expected_project_id);
        registry
            .submit(&f.backend, None, Arc::clone(&parent_stop), &r)
            .unwrap()
            .unwrap();
        originals.push(r);
    }
    let omitted = receipt(f.scope.expected_project_id);
    assert!(registry
        .submit(&f.backend, None, Arc::clone(&parent_stop), &omitted)
        .unwrap()
        .is_none());
    assert_eq!(registry.state.lock().unwrap().active.len(), CAPACITY);
    registry.stop_all();
    assert!(!parent_stop.load(Ordering::Acquire));
    drop(gate);
    for r in &originals {
        assert!(!joined(&registry, r.project_id, r.command_id).recovery_required);
    }
    assert!(registry.state.lock().unwrap().active.values().all(|e| e
        .handles
        .lock()
        .unwrap()
        .observer_complete));
    for _ in 0..CAPACITY + 2 {
        let next = receipt(f.scope.expected_project_id);
        let view = registry
            .submit(&f.backend, None, Arc::new(AtomicBool::new(true)), &next)
            .unwrap()
            .unwrap();
        assert_eq!(view.reference.command_id, next.command_id);
        joined(&registry, next.project_id, next.command_id);
    }
    assert!(
        registry.state.lock().unwrap().active.len() <= 1,
        "four is an active worker bound, not a lifetime cap"
    );
}
#[test]
fn genuine_worker_panic_preserves_unknown_original_and_cannot_be_acknowledged() {
    let f = Fixture::new();
    let registry = Arc::new(Registry::default());
    registry.panic_worker.store(true, Ordering::Release);
    let request = receipt(f.scope.expected_project_id);
    let parent_stop = Arc::new(AtomicBool::new(false));
    registry
        .submit(&f.backend, None, Arc::clone(&parent_stop), &request)
        .unwrap()
        .unwrap();
    let original = registry
        .entry(request.project_id, request.command_id)
        .unwrap();
    let view = joined(&registry, request.project_id, request.command_id);
    assert!(view.recovery_required);
    assert!(
        view.joined,
        "actual OS join remains a fact even for a panicked worker"
    );
    assert!(view.publication.is_none());
    assert!(registry
        .acknowledge(request.project_id, request.command_id, Uuid::new_v4())
        .is_err());
    registry.panic_worker.store(false, Ordering::Release);
    let duplicate = registry
        .submit(&f.backend, None, Arc::clone(&parent_stop), &request)
        .unwrap()
        .unwrap();
    assert!(duplicate.recovery_required);
    assert!(Arc::ptr_eq(
        &original,
        &registry
            .entry(request.project_id, request.command_id)
            .unwrap()
    ));
}
#[test]
fn changed_original_source_or_control_never_rebinds_metadata() {
    let f = Fixture::new();
    let replacement = Fixture::new();
    let registry = Arc::new(Registry::default());
    let store =
        codeswitch_storage::Store::open(f.root.parent().unwrap().join("state.db"), &[71; 32])
            .unwrap();
    let gate = store.dispatch_guard().unwrap();
    let request = receipt(f.scope.expected_project_id);
    let parent_stop = Arc::new(AtomicBool::new(false));
    registry
        .submit(&f.backend, None, Arc::clone(&parent_stop), &request)
        .unwrap()
        .unwrap();
    let mut changed = request.clone();
    changed.request_digest = "b".repeat(64);
    assert!(registry
        .submit(&f.backend, None, Arc::clone(&parent_stop), &changed)
        .is_err());
    assert!(registry
        .submit(
            &replacement.backend,
            None,
            Arc::clone(&parent_stop),
            &request
        )
        .is_err());
    assert!(registry
        .submit(&f.backend, None, Arc::new(AtomicBool::new(false)), &request)
        .is_err());
    assert!(registry.stop(Uuid::new_v4(), request.command_id).is_err());
    assert!(registry.list(Uuid::new_v4()).unwrap().is_empty());
    assert_eq!(registry.state.lock().unwrap().active.len(), 1);
    registry.stop_all();
    drop(gate);
    joined(&registry, request.project_id, request.command_id);
}
struct Cleanup(mpsc::SyncSender<()>, mpsc::Receiver<()>);
impl Drop for Cleanup {
    fn drop(&mut self) {
        self.0.send(()).unwrap();
        self.1.recv_timeout(Duration::from_secs(5)).unwrap();
    }
}
thread_local! { static CLEANUP: std::cell::RefCell<Option<Cleanup>> = const { std::cell::RefCell::new(None) }; }
#[test]
fn original_tls_teardown_does_not_block_list_stop_acknowledge_or_foreground_submit() {
    let f = Fixture::new();
    let registry = Arc::new(Registry::default());
    let (entered, waiting) = mpsc::sync_channel(1);
    let (release, cleanup) = mpsc::sync_channel(1);
    *registry.before_work.lock().unwrap() = Some(Box::new(move || {
        CLEANUP.with(|slot| *slot.borrow_mut() = Some(Cleanup(entered, cleanup)));
    }));
    let request = receipt(f.scope.expected_project_id);
    registry
        .submit(&f.backend, None, Arc::new(AtomicBool::new(true)), &request)
        .unwrap()
        .unwrap();
    waiting.recv_timeout(Duration::from_secs(5)).unwrap();
    let entry = registry
        .entry(request.project_id, request.command_id)
        .unwrap();
    assert!(entry.state.lock().unwrap().returned);
    assert!(!entry
        .handles
        .lock()
        .unwrap()
        .join
        .as_ref()
        .unwrap()
        .joined
        .load(Ordering::Acquire));
    let other = Arc::clone(&registry);
    let backend = f.backend();
    let request2 = receipt(f.scope.expected_project_id);
    let project = request.project_id;
    let event = request.command_id;
    let (sent, received) = mpsc::sync_channel(1);
    let caller = std::thread::spawn(move || {
        sent.send((
            other.list(project),
            other.stop(project, event),
            other.acknowledge(project, event, Uuid::new_v4()),
            other.submit(&backend, None, Arc::new(AtomicBool::new(true)), &request2),
        ))
        .unwrap();
    });
    let response = received.recv_timeout(Duration::from_secs(2));
    let still_unjoined = !entry
        .handles
        .lock()
        .unwrap()
        .join
        .as_ref()
        .unwrap()
        .joined
        .load(Ordering::Acquire);
    release.send(()).unwrap();
    caller.join().unwrap();
    let (listed, stopped, ack, submitted) =
        response.expect("metadata controls and foreground submit must precede TLS release");
    assert!(listed.is_ok() && stopped.is_ok() && ack.is_err() && submitted.unwrap().is_some());
    assert!(still_unjoined);
    let finished = joined(&registry, project, event);
    assert!(finished.joined && !finished.recovery_required);
}
