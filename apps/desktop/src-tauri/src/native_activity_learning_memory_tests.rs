use super::*;
use crate::native_activity::resources::tests::Fixture as Sources;
use codeswitch_orchestrator::{
    learning::{
        memory::{LearningMemoryOperation, LearningMemoryRequest},
        LearningCandidateRef, LearningContent, LearningDraft, LearningEvidenceRequest,
        LearningRisk, LearningScope, StageLearningRequest,
    },
    project_history::{
        HistoryImportRequest, HistoryInputFormat, HistoryPreviewRequest, HistoryReadRequest,
    },
    Actor, Command, Operation,
};
use std::time::{Duration, Instant};
struct Fixture {
    sources: Sources,
    _root: tempfile::TempDir,
    activity: Arc<NativeActivity>,
    runtime: Arc<Mutex<DesktopRuntime>>,
    scope: LearningScope,
    candidate: LearningCandidateRef,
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
                    name: "Memory custody".into(),
                    root_path: root.path().to_string_lossy().into_owned(),
                },
            })
            .unwrap();
        let scope = LearningScope {
            expected_project_id: created.project.unwrap().id.parse().unwrap(),
            expected_project_revision: created.revision,
        };
        let history = sources
            .service
            .preview_project_history(
                &sources.session,
                &HistoryPreviewRequest {
                    expected_project_id: scope.expected_project_id,
                    expected_project_revision: scope.expected_project_revision,
                    format: HistoryInputFormat::Text,
                    file_name: "memory.txt".into(),
                    content:
                        "Explicit user evidence retained for a native memory restriction fixture."
                            .into(),
                },
            )
            .unwrap();
        let preview = history.view();
        sources
            .service
            .import_project_history(
                &sources.session,
                &HistoryImportRequest {
                    command_id: Uuid::new_v4(),
                    expected_project_id: scope.expected_project_id,
                    expected_project_revision: scope.expected_project_revision,
                    expected_history_revision: 0,
                    preview_id: preview.preview_id,
                    preview_digest: preview.preview_digest,
                    document_ids: vec![preview.documents[0].document_id],
                },
                Some(&history),
                &sources.blobs,
            )
            .unwrap();
        let read = sources
            .service
            .read_project_history(
                &sources.session,
                &HistoryReadRequest {
                    expected_project_id: scope.expected_project_id,
                    expected_project_revision: scope.expected_project_revision,
                    conversation_id: preview.documents[0].document_id,
                    raw_hash: preview.documents[0].raw_hash.clone(),
                    after: 0,
                    limit: 1,
                },
                &sources.blobs,
            )
            .unwrap();
        let draft = LearningDraft {
            scope: scope.clone(),
            proposal_id: Uuid::new_v4(),
            expected_version: 0,
            previous: None,
            title: "Native memory fixture".into(),
            rationale: "Preserve exact original custody during a restriction.".into(),
            confidence_basis_points: 5000,
            risk: LearningRisk::Low,
            content: LearningContent::MemoryAdd {
                text: "Keep the evidence source explicit.".into(),
            },
            evidence: vec![LearningEvidenceRequest::ImportedHistorySection {
                pin: read.sections[0].pin.clone(),
            }],
        };
        let prepared = sources
            .service
            .learning()
            .prepare_user(&sources.session, &draft, None, &sources.blobs)
            .unwrap();
        let preview = prepared.view();
        sources
            .service
            .learning()
            .stage_user(
                &sources.session,
                &StageLearningRequest {
                    command_id: Uuid::new_v4(),
                    scope: scope.clone(),
                    preview_id: preview.preview_id,
                    reference: preview.reference.clone(),
                    expected_version: 0,
                },
                Some(&prepared),
                &sources.blobs,
            )
            .unwrap();
        let runtime = sources.runtime();
        Self {
            sources,
            _root: root,
            activity: NativeActivity::new(),
            runtime,
            scope,
            candidate: preview.reference,
        }
    }
    fn request(&self) -> Request {
        Request {
            request_id: Uuid::new_v4(),
            operation: LearningMemoryMetadataOperation::Change {
                request: LearningMemoryRequest {
                    original: Uuid::new_v4(),
                    scope: self.scope.clone(),
                    candidate: self.candidate.clone(),
                    expected_revision: 0,
                    expected_selection_revision: 1,
                    operation: LearningMemoryOperation::Disable,
                },
            },
        }
    }
}
pub(super) struct TlsCleanup {
    pub entered: Arc<AtomicBool>,
    pub release: std::sync::mpsc::Receiver<()>,
}
impl Drop for TlsCleanup {
    fn drop(&mut self) {
        self.entered.store(true, Ordering::Release);
        let _ = self.release.recv();
    }
}
thread_local! { static CLEANUP: std::cell::RefCell<Option<TlsCleanup>> = const { std::cell::RefCell::new(None) }; }
pub(super) fn install_cleanup(value: TlsCleanup) {
    CLEANUP.with(|slot| *slot.borrow_mut() = Some(value));
}
fn completed(task: &Task) -> View {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        // Status is a nonblocking observation. The original worker and join
        // observer may briefly own its slot; contention never supplies join.
        if let Ok(view) = task.view() {
            if view.joined {
                return view;
            }
        }
        assert!(
            Instant::now() < end,
            "actual original join did not complete"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}
#[test]
fn original_thread_join_and_consumed_publication_bound_recovery_without_reapplying_control() {
    let f = Fixture::new();
    let request = f.request();
    let task = admit(&f.activity, &f.runtime, request.clone()).unwrap();
    let (release, wait) = std::sync::mpsc::channel();
    let entered = Arc::new(AtomicBool::new(false));
    *task.cleanup.lock().unwrap() = Some(TlsCleanup {
        entered: Arc::clone(&entered),
        release: wait,
    });
    task.spawn().unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while !entered.load(Ordering::Acquire) {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(1));
    }
    let slot = task.slot.lock().unwrap();
    assert!(slot.returned && !slot.joined && slot.observer.is_some());
    let token = slot.publication;
    drop(slot);
    assert!(acknowledge(&f.activity, request.request_id, token).is_err());
    assert!(Arc::ptr_eq(
        &admit(&f.activity, &f.runtime, request.clone()).unwrap(),
        &task
    ));
    let pending = status(&f.activity, request.request_id).unwrap();
    assert!(!pending.joined && pending.result.is_none());
    assert!(f.activity.inner.try_lock().is_ok());
    assert!(f.runtime.try_lock().is_ok());
    release.send(()).unwrap();
    let view = completed(&task);
    assert!(view.error.is_none(), "{:?}", view.error);
    assert!(
        matches!(view.result, Some(LearningMemoryMetadataResult::View(ref value)) if value.record.as_ref().is_some_and(|r| r.revision == 1))
    );
    acknowledge(&f.activity, request.request_id, view.publication.unwrap()).unwrap();
    let again = admit(&f.activity, &f.runtime, request).unwrap();
    again.spawn().unwrap();
    let replay = completed(&again);
    assert!(
        matches!(replay.result, Some(LearningMemoryMetadataResult::View(ref value)) if value.record.as_ref().is_some_and(|r| r.revision == 1))
    );
}
#[test]
fn negative_stop_does_not_wait_for_runtime_activity_or_reply_and_retains_original() {
    let f = Fixture::new();
    let request = f.request();
    let task = admit(&f.activity, &f.runtime, request.clone()).unwrap();
    let runtime = f.runtime.lock().unwrap();
    let inner = f.activity.inner.lock().unwrap();
    let slot = task.slot.lock().unwrap();
    stop(&f.activity, request.request_id).unwrap();
    assert!(task.stopped.load(Ordering::Acquire));
    drop(slot);
    drop(inner);
    drop(runtime);
    task.spawn().unwrap();
    let view = completed(&task);
    assert!(view.stopped && view.result.is_none() && view.error.is_some());
    let LearningMemoryMetadataOperation::Change { request } = request.operation else {
        panic!()
    };
    assert!(f
        .sources
        .service
        .recover_learning_memory_change(&f.sources.session, &request)
        .unwrap()
        .is_none());
}
#[test]
fn replaced_native_resources_and_altered_original_cannot_publish_or_retire() {
    let f = Fixture::new();
    let request = f.request();
    let task = admit(&f.activity, &f.runtime, request.clone()).unwrap();
    let mut changed = request.clone();
    if let LearningMemoryMetadataOperation::Change { request } = &mut changed.operation {
        request.operation = LearningMemoryOperation::Reject;
    }
    assert!(admit(&f.activity, &f.runtime, changed).is_err());
    let replacement = Sources::new();
    f.runtime.lock().unwrap().blobs = Arc::clone(&replacement.blobs);
    task.spawn().unwrap();
    let view = completed(&task);
    assert!(view.error.is_some() && view.result.is_none());
    let resources = Resources::learning_memory(
        &replacement.runtime().lock().unwrap(),
        request.request_id,
        f.scope.expected_project_id,
    )
    .unwrap();
    f.activity
        .inner
        .lock()
        .unwrap()
        .resources
        .insert((Family::LearningMemory, request.request_id), resources);
    assert!(acknowledge(&f.activity, request.request_id, view.publication.unwrap()).is_err());
    assert!(f
        .activity
        .inner
        .lock()
        .unwrap()
        .learning_memory_tasks
        .contains_key(&request.request_id));
}
