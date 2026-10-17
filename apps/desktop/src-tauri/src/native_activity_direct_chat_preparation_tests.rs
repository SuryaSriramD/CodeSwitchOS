use super::*;
use crate::native_activity::resources::tests::Fixture as NativeSources;
use codeswitch_orchestrator::{Actor, Command, Operation};
struct Fixture {
    _sources: NativeSources,
    activity: Arc<NativeActivity>,
    runtime: Arc<Mutex<DesktopRuntime>>,
    broker: Arc<DirectChatBroker>,
    request: Request,
    _project: tempfile::TempDir,
}
impl Fixture {
    fn new() -> Self {
        let sources = NativeSources::new();
        let project = tempfile::tempdir().unwrap();
        let created = sources
            .service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Retained original preparation".into(),
                    root_path: project.path().to_string_lossy().into(),
                },
            })
            .unwrap();
        let runtime = sources.runtime();
        let activity = NativeActivity::new();
        let broker = Arc::new(DirectChatBroker::with_activity(Arc::clone(&activity)));
        let request = Request {session_id: session(&activity).session_id, request_id: Uuid::new_v4(), request: serde_json::from_value(serde_json::json!({
            "projectId": created.project.unwrap().id, "conversationId": null, "prompt": "Inspect one original message", "provider": "codex"
        })).unwrap()};
        Self {
            _sources: sources,
            activity,
            runtime,
            broker,
            request,
            _project: project,
        }
    }
    fn task(&self) -> Arc<Task> {
        admit(
            &self.activity,
            &self.runtime,
            &self.broker,
            self.request.clone(),
        )
        .unwrap()
    }
    fn identity(&self) -> Identity {
        Identity {
            session_id: self.request.session_id,
            request_id: self.request.request_id,
        }
    }
    fn ack(&self, publication: Uuid) -> Result<()> {
        acknowledge(
            &self.activity,
            Acknowledge {
                session_id: self.request.session_id,
                request_id: self.request.request_id,
                publication,
            },
        )
    }
    fn lifecycle(&self) {
        let db = self
            .runtime
            .lock()
            .unwrap()
            .application_directory
            .join("state.db");
        let store = codeswitch_storage::Store::open(db, &[71; 32]).unwrap();
        let project = &self.request.request.project_id;
        store.commit_with_inventory(&format!("project.lifecycle.v1.{project}"), 0, &Uuid::new_v4().to_string(),
            &serde_json::json!({"schema_version":1,"project_id":project,"generation":1,"state":"deleting"}), &[], &[], &[],
            &codeswitch_storage::CommitInventory::project(project, 0)).unwrap();
    }
}
fn completed(task: &Task) -> View {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(view) = task.view() {
            if view.joined {
                assert!(view.returned);
                return view;
            }
        }
        assert!(
            Instant::now() < end,
            "Original preparation did not actually join"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}
pub(super) struct Pause {
    entered: mpsc::SyncSender<()>,
    release: mpsc::Receiver<()>,
    panic: bool,
}
impl Pause {
    pub(super) fn wait(self) -> Result<()> {
        self.entered.send(()).map_err(|_| UNAVAILABLE)?;
        self.release
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| UNAVAILABLE)?;
        assert!(!self.panic, "intentional original preparation panic");
        Ok(())
    }
}
fn pause(task: &Task, panic: bool) -> (mpsc::Receiver<()>, mpsc::SyncSender<()>) {
    let (entered, wait) = mpsc::sync_channel(1);
    let (release, finish) = mpsc::sync_channel(1);
    *task.before_read.lock().unwrap() = Some(Pause {
        entered,
        release: finish,
        panic,
    });
    (wait, release)
}
pub(super) struct Cleanup(mpsc::SyncSender<()>, mpsc::Receiver<()>);
impl Drop for Cleanup {
    fn drop(&mut self) {
        self.0.send(()).unwrap();
        self.1.recv_timeout(Duration::from_secs(5)).unwrap();
    }
}
thread_local! {static CLEANUP: std::cell::RefCell<Option<Cleanup>> = const { std::cell::RefCell::new(None) };}
pub(super) fn install_cleanup(value: Cleanup) {
    CLEANUP.with(|slot| *slot.borrow_mut() = Some(value));
}
#[test]
fn exact_original_reuses_both_native_identities_and_rejects_every_changed_payload() {
    let f = Fixture::new();
    let task = f.task();
    let same = f.task();
    assert!(Arc::ptr_eq(&task, &same));
    assert_eq!(task.message.intent_id, same.message.intent_id);
    assert_eq!(task.message.input.command_id, same.message.input.command_id);
    for field in 0..9 {
        let mut changed = f.request.clone();
        match field {
            0 => changed.request.project_id = Uuid::new_v4().to_string(),
            1 => changed.request.conversation_id = Some(Uuid::new_v4().to_string()),
            2 => changed.request.prompt.push('!'),
            3 => changed.request.provider = serde_json::from_str("\"claude\"").unwrap(),
            4 => changed.request.parallel_enabled = true,
            5 => changed.request.working_copy_id = Some("changed".into()),
            6 => changed.request.settings = Some(serde_json::from_value(serde_json::json!({"model":"other"})).unwrap()),
            7 => changed.request.selected_skill = Some(serde_json::from_value(serde_json::json!({"namespace":"project","name":"Instructions","version":"1","bundleHash":"a".repeat(64)})).unwrap()),
            _ => changed.request.recall = Some(serde_json::from_value(serde_json::json!({"maxBytes":1024,"items":[]})).unwrap()),
        }
        assert!(admit(&f.activity, &f.runtime, &f.broker, changed).is_err());
    }
    assert_eq!(
        f.activity
            .inner
            .lock()
            .unwrap()
            .direct_chat_preparations
            .len(),
        1
    );
    assert!(!task.reply.lock().unwrap().join.attempted);
}
#[test]
fn stale_session_cannot_create_read_stop_or_ack_a_new_preparation() {
    let f = Fixture::new();
    let new = NativeActivity::new();
    assert!(admit(&new, &f.runtime, &f.broker, f.request.clone()).is_err());
    assert!(status(&new, f.identity()).is_err());
    assert!(stop(&new, f.identity()).is_err());
    assert!(acknowledge(
        &new,
        Acknowledge {
            session_id: f.request.session_id,
            request_id: f.request.request_id,
            publication: Uuid::new_v4()
        }
    )
    .is_err());
    assert!(new
        .inner
        .lock()
        .unwrap()
        .direct_chat_preparations
        .is_empty());
}
#[test]
fn actual_cold_inspection_precedes_project_read_and_exact_result_is_consumed_once() {
    let f = Fixture::new();
    let task = f.task();
    let (wait, release) = pause(&task, false);
    task.spawn().unwrap();
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(task.lifecycle.lock().unwrap().is_some());
    let waiting = task.view().unwrap();
    assert!(!waiting.joined);
    assert!(waiting.result.is_none());
    assert!(task
        .consume(&SubmitRequest {
            intent_id: task.message.intent_id.clone(),
            input: task.message.input.clone()
        })
        .is_err());
    release.send(()).unwrap();
    let ready = completed(&task);
    assert!(!ready.recovery_required);
    assert!(ready.error.is_none(), "{:?}", ready.error);
    let result = ready.result.unwrap();
    assert_eq!(result.intent_id, task.message.intent_id);
    let publication = ready.publication.unwrap();
    assert!(f.ack(publication).is_err());
    let request = SubmitRequest {
        intent_id: result.intent_id,
        input: result.input,
    };
    task.consume(&request).unwrap();
    assert!(task.consume(&request).is_err());
    let consumed = task.view().unwrap();
    assert!(consumed.consumed);
    assert!(consumed.result.is_some());
    f.ack(publication).unwrap();
    f.ack(publication).unwrap();
    assert!(list(&f.activity).unwrap().is_empty());
    assert!(admit(&f.activity, &f.runtime, &f.broker, f.request.clone()).is_err());
}
#[test]
fn stop_during_preparation_keeps_one_original_and_retires_only_joined_metadata() {
    let f = Fixture::new();
    let task = f.task();
    let (wait, release) = pause(&task, false);
    task.spawn().unwrap();
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    let held = f.activity.inner.lock().unwrap();
    assert!(stop(&f.activity, f.identity()).is_err()); // Status contends; negative control still applies.
    assert!(task.stopped.load(Ordering::Acquire));
    drop(held);
    assert!(f.ack(Uuid::new_v4()).is_err());
    release.send(()).unwrap();
    let stopped = completed(&task);
    assert!(stopped.stopped && stopped.result.is_none());
    assert!(stopped.error.is_some());
    assert!(!stopped.recovery_required);
    f.ack(stopped.publication.unwrap()).unwrap();
    assert!(admit(&f.activity, &f.runtime, &f.broker, f.request.clone()).is_err());
}
#[test]
fn selected_lifecycle_write_and_runtime_replacement_reject_consumption() {
    for changed_lifecycle in [true, false] {
        let f = Fixture::new();
        let task = f.task();
        task.spawn().unwrap();
        let ready = completed(&task);
        let result = ready.result.expect("actual preparation");
        if changed_lifecycle {
            f.lifecycle();
        } else {
            let replacement = NativeSources::new();
            f.runtime.lock().unwrap().service = Arc::clone(&replacement.service);
        }
        assert!(task
            .consume(&SubmitRequest {
                intent_id: result.intent_id,
                input: result.input
            })
            .is_err());
        assert!(!task.consumed.load(Ordering::Acquire));
        assert!(f.ack(ready.publication.unwrap()).is_err());
        stop(&f.activity, f.identity()).unwrap();
        f.ack(ready.publication.unwrap()).unwrap();
    }
}
#[test]
fn actual_thread_teardown_must_join_before_result_or_ack_publication() {
    let f = Fixture::new();
    let task = f.task();
    let (entered, wait) = mpsc::sync_channel(1);
    let (release, finish) = mpsc::sync_channel(1);
    *task.cleanup.lock().unwrap() = Some(Cleanup(entered, finish));
    task.spawn().unwrap();
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(task.returned.load(Ordering::Acquire));
    let before = task.view().unwrap();
    assert!(!before.joined);
    assert!(before.result.is_none() && before.publication.is_none());
    assert!(list(&f.activity).unwrap()[0].result.is_none());
    assert!(task
        .consume(&SubmitRequest {
            intent_id: task.message.intent_id.clone(),
            input: task.message.input.clone()
        })
        .is_err());
    assert!(f.ack(Uuid::new_v4()).is_err());
    stop(&f.activity, f.identity()).unwrap();
    release.send(()).unwrap();
    let joined = completed(&task);
    assert!(joined.stopped && joined.result.is_some());
    f.ack(joined.publication.unwrap()).unwrap();
}
#[test]
fn panicked_original_is_retained_without_result_ack_or_retry_authority() {
    let f = Fixture::new();
    let task = f.task();
    let (wait, release) = pause(&task, true);
    task.spawn().unwrap();
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    release.send(()).unwrap();
    let unknown = completed(&task);
    assert!(unknown.recovery_required);
    assert!(unknown.result.is_none() && unknown.publication.is_none());
    assert!(f.ack(Uuid::new_v4()).is_err());
    assert!(Arc::ptr_eq(&task, &f.task()));
    task.spawn().unwrap();
    assert!(completed(&task).recovery_required);
}
#[test]
fn malformed_request_and_oversized_metadata_create_no_original() {
    let f = Fixture::new();
    let mut request = f.request.clone();
    request.request.prompt.clear();
    assert!(admit(&f.activity, &f.runtime, &f.broker, request).is_err());
    let mut request = f.request.clone();
    request.request.working_copy_id = Some("x".repeat(8192));
    assert!(admit(&f.activity, &f.runtime, &f.broker, request).is_err());
    assert!(f
        .activity
        .inner
        .lock()
        .unwrap()
        .direct_chat_preparations
        .is_empty());
}
#[test]
fn canonical_request_codec_has_a_fixed_renderer_fixture() {
    let request: Request = serde_json::from_value(serde_json::json!({
        "sessionId":"11111111-1111-4111-8111-111111111111", "requestId":"22222222-2222-4222-8222-222222222222",
        "request":{"projectId":"33333333-3333-4333-8333-333333333333","prompt":"hello\n世界","settings":{"model":"x"},"recall":{"items":[],"maxBytes":1024}}
    })).unwrap();
    assert_eq!(
        request.digest().unwrap(),
        "3caf4fd00d5f1aa01e8c05af931fb28410b650a98163cc73197a876a9cc801df"
    );
}

#[test]
fn broker_from_another_activity_cannot_create_an_original() {
    let f = Fixture::new();
    let other = Arc::new(DirectChatBroker::with_activity(NativeActivity::new()));
    assert!(admit(&f.activity, &f.runtime, &other, f.request.clone()).is_err());
    assert!(f
        .activity
        .inner
        .lock()
        .unwrap()
        .direct_chat_preparations
        .is_empty());
}

#[test]
fn changed_lifecycle_before_service_open_refuses_before_any_project_or_history_read() {
    let f = Fixture::new();
    let task = f.task();
    let (wait, release) = pause(&task, false);
    task.spawn().unwrap();
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    f.lifecycle();
    release.send(()).unwrap();
    let outcome = completed(&task);
    assert!(outcome.error.is_some() && outcome.result.is_none());
    assert!(!outcome.recovery_required);
    assert_eq!(task.read_boundaries.load(Ordering::Acquire), 0);
    f.ack(outcome.publication.unwrap()).unwrap();
}
