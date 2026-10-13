//! Actual retained Send/preparation/worker boundaries, without a qualified
//! provider fixture. Store activation is the existing read-fixture mechanism.
use super::*;
use crate::direct_chat::{
    archive_codec::store_fixture::Fixture,
    preparation::{PrepareRequest, PreparedIntents, SubmitRequest},
};

fn prepare(chat: &ChatService, project: Uuid, registry: &mut PreparedIntents) -> SubmitRequest {
    let b = &chat.backend;
    let prepared = registry
        .prepare_archive(
            Backend {
                service: Arc::clone(&b.service),
                session: Arc::clone(&b.session),
                blobs: Arc::clone(&b.blobs),
                workspace_root: b.workspace_root.clone(),
                _application_lock: b._application_lock.try_clone().unwrap(),
            },
            Arc::clone(&chat.lifecycle),
            PrepareRequest {
                project_id: project.to_string(),
                conversation_id: None,
                prompt: "Retained original worker".into(),
                provider: ChatProvider::Codex,
                parallel_enabled: false,
                working_copy_id: Some("original".into()),
                selected_skill: None,
                recall: None,
                settings: None,
            },
        )
        .unwrap();
    SubmitRequest {
        intent_id: prepared.intent_id,
        input: prepared.input,
    }
}
pub(super) fn count(dir: &std::path::Path) -> (u64, u64) {
    let c = rusqlite::Connection::open(dir.join("projects.db")).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
        .unwrap();
    c.query_row(
        "SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM events)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .unwrap()
}
pub(super) fn retained(chat: &Arc<ChatService>, project: Uuid) -> (PendingKey, SubmitRequest) {
    let mut registry = PreparedIntents::default();
    let request = prepare(chat, project, &mut registry);
    let consumed = registry
        .consume_archive(&chat.backend, &request)
        .unwrap()
        .unwrap();
    (chat.retain_archive_send(consumed).unwrap(), request)
}
#[test]
fn actual_submit_refuses_unqualified_preparation_without_consuming_it_or_writing() {
    let fixture = Fixture::with_provider_current();
    let project = fixture.identity.project_id;
    let (chat, dir) = fixture.into_cached();
    let mut registry = PreparedIntents::default();
    let request = prepare(&chat, project, &mut registry);
    let registry = Mutex::new(registry);
    let before = count(dir.path());
    assert!(chat.submit_archive_message(&registry, &request).is_err());
    assert_eq!(registry.lock().unwrap().retained_count(), 1);
    assert!(chat.pending_publications.lock().unwrap().workers.is_empty());
    assert!(chat
        .pending_publications
        .lock()
        .unwrap()
        .originals
        .entries
        .is_empty());
    assert_eq!(count(dir.path()), before);
}
#[test]
fn actual_submit_lost_ack_returns_exact_retained_original_without_a_second_worker() {
    let fixture = Fixture::with_provider_current();
    let project = fixture.identity.project_id;
    let (chat, dir) = fixture.into_cached();
    let (key, mut request) = retained(&chat, project);
    let registry = Mutex::new(PreparedIntents::default());
    let before = count(dir.path());
    let first =
        serde_json::to_value(chat.submit_archive_message(&registry, &request).unwrap()).unwrap();
    let second =
        serde_json::to_value(chat.submit_archive_message(&registry, &request).unwrap()).unwrap();
    assert_eq!(first, second);
    assert_eq!(
        first["viewState"]["active"]["request"]["commandId"],
        request.input.command_id
    );
    request.input.prompt.push_str(" altered");
    assert!(chat.submit_archive_message(&registry, &request).is_err());
    let mut pending = chat.pending_publications.lock().unwrap();
    assert_eq!(pending.originals.entries.len(), 1);
    assert!(pending.workers.is_empty());
    assert_eq!(
        pending.send_owner(key).unwrap().disposition(),
        SendPhase::Prepared
    );
    assert_eq!(count(dir.path()), before);
}
#[test]
fn original_stop_before_spawn_keeps_native_join_and_never_advances_send() {
    let fixture = Fixture::with_provider_current();
    let project = fixture.identity.project_id;
    let (chat, dir) = fixture.into_cached();
    let (key, request) = retained(&chat, project);
    let control = chat
        .pending_publications
        .lock()
        .unwrap()
        .send_control(key)
        .unwrap();
    control.request_stop();
    let before = count(dir.path());
    // No fabricated qualification is needed for this negative-only path. The
    // same production worker refuses before taking a launch or Store stage.
    chat.start_archive_worker(key, None).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    completed(&chat, key, deadline);
    let registry = Mutex::new(PreparedIntents::default());
    chat.submit_archive_message(&registry, &request).unwrap();
    assert!(chat.start_archive_worker(key, None).is_err());
    let mut pending = chat.pending_publications.lock().unwrap();
    let worker = pending.workers.get(&key).unwrap();
    assert!(worker.joined);
    let original = worker.join.as_ref().unwrap();
    assert!(original.native_joined.load(Ordering::Acquire));
    assert!(original.native_succeeded.load(Ordering::Acquire));
    assert!(original.handle.lock().unwrap().is_none());
    assert!(worker.observer.is_none());
    assert_eq!(worker.phase, Phase::RecoveryRequired);
    assert!(worker.control.is_same_original(&control));
    assert_eq!(
        pending.send_owner(key).unwrap().disposition(),
        SendPhase::Prepared
    );
    assert_eq!(chat.lifecycle.active.load(Ordering::SeqCst), 0);
    assert_eq!(count(dir.path()), before);
}
#[test]
fn retained_spawn_attempt_and_output_cannot_be_replaced_or_settle_writer() {
    let fixture = Fixture::with_provider_current();
    let project = fixture.identity.project_id;
    let (chat, dir) = fixture.into_cached();
    let (key, _) = retained(&chat, project);
    let before = count(dir.path());
    let mut pending = chat.pending_publications.lock().unwrap();
    pending.retain_worker(key, None).unwrap();
    let bytes = pending.originals.retained_bytes;
    assert!(pending.retain_worker(key, None).is_err());
    assert_eq!(pending.originals.retained_bytes, bytes);
    let output = || OrdinaryStartupOutput {
        chunks: [codeswitch_providers::runner::OutputChunk {
            stream: codeswitch_providers::runner::ProcessStream::Stdout,
            bytes: b"unparsed original protocol bytes".to_vec(),
        }]
        .into(),
        exit_status: None,
        cleanup: codeswitch_orchestrator::ordinary_history::OrdinaryStartupCleanup::Pending,
    };
    pending.hold_worker_output(key, output()).unwrap();
    assert!(pending.hold_worker_output(key, output()).is_err());
    let worker = pending.workers.get(&key).unwrap();
    assert_eq!(
        worker
            .output
            .as_ref()
            .unwrap()
            .chunks
            .front()
            .unwrap()
            .bytes,
        b"unparsed original protocol bytes"
    );
    assert_eq!(worker.phase, Phase::OutputHeld);
    assert_eq!(
        pending.send_owner(key).unwrap().disposition(),
        SendPhase::Prepared
    );
    assert_eq!(count(dir.path()), before);
}

pub(super) struct Cleanup {
    entered: mpsc::Sender<()>,
    release: mpsc::Receiver<()>,
}
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = self.entered.send(());
        let _ = self.release.recv_timeout(Duration::from_secs(10));
    }
}
thread_local! {
    static NEXT_CLEANUP: std::cell::RefCell<Option<Cleanup>> = const { std::cell::RefCell::new(None) };
    static CLEANUP: std::cell::RefCell<Option<Cleanup>> = const { std::cell::RefCell::new(None) };
}
pub(super) fn take_cleanup() -> Option<Cleanup> {
    NEXT_CLEANUP.with(|slot| slot.borrow_mut().take())
}
pub(super) fn install_cleanup(value: Option<Cleanup>) {
    CLEANUP.with(|slot| *slot.borrow_mut() = value);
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
fn cleanup() -> (mpsc::Receiver<()>, ReleaseOnDrop) {
    let (entered, observed) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    NEXT_CLEANUP.with(|slot| {
        assert!(slot.borrow().is_none());
        *slot.borrow_mut() = Some(Cleanup {
            entered,
            release: wait,
        });
    });
    (observed, ReleaseOnDrop(Some(release)))
}
fn completed(chat: &ChatService, key: PendingKey, deadline: Instant) {
    loop {
        let mut pending = chat.pending_publications.lock().unwrap();
        pending.original_observation(key).unwrap();
        if pending.workers.get(&key).unwrap().joined {
            return;
        }
        drop(pending);
        assert!(
            Instant::now() < deadline,
            "original worker and observer did not join"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}
fn stop_request(control: &NativeOrdinarySendControl) -> StopRequest {
    let id = control.identity();
    StopRequest {
        project_id: id.project_id.to_string(),
        conversation_id: id.conversation_id.to_string(),
        turn_id: id.turn_id.to_string(),
    }
}
#[test]
fn actual_tls_teardown_keeps_original_status_and_stop_responsive_without_second_worker() {
    let fixture = Fixture::with_provider_current();
    let project = fixture.identity.project_id;
    let (chat, dir) = fixture.into_cached();
    let (key, request) = retained(&chat, project);
    let control = chat
        .pending_publications
        .lock()
        .unwrap()
        .send_control(key)
        .unwrap();
    control.request_stop();
    let before = count(dir.path());
    let (entered, mut release) = cleanup();
    chat.start_archive_worker(key, None).unwrap();
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    let original = Arc::clone(
        chat.pending_publications
            .lock()
            .unwrap()
            .workers
            .get(&key)
            .unwrap()
            .join
            .as_ref()
            .unwrap(),
    );
    assert!(!original.native_joined.load(Ordering::Acquire));
    let (returned, observed) = mpsc::channel();
    let task = Arc::clone(&chat);
    let stop = stop_request(&control);
    let status = std::thread::spawn(move || {
        let status = task.submit_archive_message(&Mutex::new(PreparedIntents::default()), &request);
        let stopped = task.lifecycle.archive_controls.request(&stop);
        returned
            .send((status.is_ok(), stopped.unwrap().unwrap().requested))
            .unwrap();
    });
    let reply = observed.recv_timeout(Duration::from_secs(2));
    // Release even on an assertion failure, without leaving a test TLS owner.
    if reply.is_err() {
        release.release();
    }
    assert_eq!(reply.unwrap(), (true, true));
    status.join().unwrap();
    assert!(chat.start_archive_worker(key, None).is_err());
    {
        let mut pending = chat.pending_publications.lock().unwrap();
        let worker = pending.workers.get(&key).unwrap();
        assert!(Arc::ptr_eq(worker.join.as_ref().unwrap(), &original));
        assert!(!worker.joined);
        assert_eq!(pending.workers.len(), 1);
        assert_eq!(
            pending.send_owner(key).unwrap().disposition(),
            SendPhase::Prepared
        );
    }
    assert_eq!(count(dir.path()), before);
    release.release();
    completed(&chat, key, Instant::now() + Duration::from_secs(5));
    assert_eq!(count(dir.path()), before);
}
#[test]
fn actual_original_join_does_not_wait_for_pending_publication_ledger() {
    let fixture = Fixture::with_provider_current();
    let project = fixture.identity.project_id;
    let (chat, dir) = fixture.into_cached();
    let (key, _) = retained(&chat, project);
    let control = chat
        .pending_publications
        .lock()
        .unwrap()
        .send_control(key)
        .unwrap();
    control.request_stop();
    let before = count(dir.path());
    let (entered, mut release) = cleanup();
    chat.start_archive_worker(key, None).unwrap();
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    let mut pending = chat.pending_publications.lock().unwrap();
    let original = Arc::clone(pending.workers.get(&key).unwrap().join.as_ref().unwrap());
    release.release();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !original.native_joined.load(Ordering::Acquire) {
        assert!(
            Instant::now() < deadline,
            "native join waited for pending ledger"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(
        chat.lifecycle
            .archive_controls
            .request(&stop_request(&control))
            .unwrap()
            .unwrap()
            .requested
    );
    assert!(!pending.workers.get(&key).unwrap().joined);
    assert_eq!(pending.workers.len(), 1);
    assert_eq!(
        pending.send_owner(key).unwrap().disposition(),
        SendPhase::Prepared
    );
    drop(pending);
    completed(&chat, key, Instant::now() + Duration::from_secs(5));
    let pending = chat.pending_publications.lock().unwrap();
    assert!(Arc::ptr_eq(
        pending.workers.get(&key).unwrap().join.as_ref().unwrap(),
        &original
    ));
    assert_eq!(count(dir.path()), before);
}

#[test]
fn reviewer_priority_retains_stopped_worker_and_rejects_missing_original_send() {
    let fixture = Fixture::with_provider_current();
    let project = fixture.identity.project_id;
    let (chat, dir) = fixture.into_cached();
    let (key, _) = retained(&chat, project);
    let before = count(dir.path());
    let mut pending = chat.pending_publications.lock().unwrap();
    pending.retain_worker(key, None).unwrap();
    pending.send_control(key).unwrap().request_stop();
    assert!(pending.reviewer_foreground().unwrap());
    let original = pending.originals.entries.remove(&key.scope()).unwrap();
    assert!(pending.reviewer_foreground().is_err());
    pending.originals.entries.insert(key.scope(), original);
    assert!(pending.reviewer_foreground().unwrap());
    assert_eq!(count(dir.path()), before);
}
