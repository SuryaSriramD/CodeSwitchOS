//! Actual fixed preparation consumer. Poison or occupied custody must refuse
//! before a new original P/native Work can exist.
use super::*;
use crate::native_activity::{
    resources::{self, Scope},
    Family, NativeActivity,
};
use codeswitch_orchestrator::{Actor, Command, Operation};
struct Fixture {
    native: resources::tests::Fixture,
    _directory: tempfile::TempDir,
    _activity: Arc<NativeActivity>,
    original: Arc<Original>,
}
impl Fixture {
    fn new() -> Self {
        let native = resources::tests::Fixture::new();
        let directory = tempfile::tempdir().unwrap();
        let project = native
            .service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Original slot fixture".into(),
                    root_path: directory
                        .path()
                        .canonicalize()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                },
            })
            .unwrap()
            .project
            .unwrap()
            .id
            .parse()
            .unwrap();
        let request = ArchiveExportPreviewRequest {
            request_id: Uuid::new_v4(),
            expected_revision: 0,
            project_id: project,
            expected_lifecycle_generation: 0,
        };
        let activity = NativeActivity::new();
        let mut ticket = activity
            .admit(Family::ChatExport, request.request_id)
            .unwrap();
        let resources = ticket
            .bind_original(
                &native.service,
                &native.session,
                &native.blobs,
                &native.lease,
                Scope::ChatExport {
                    project,
                    original: request.request_id,
                },
            )
            .unwrap();
        let original = Original::new(
            &resources,
            ChatExportBroker::default(),
            Request::Preview(request),
        )
        .unwrap();
        Self {
            native,
            _directory: directory,
            _activity: activity,
            original,
        }
    }
    fn absent(&self) {
        assert!(self
            .native
            .service
            .inspect_chat_export(
                &self.native.session,
                &ArchiveExportInspectRequest {
                    project_id: self.original.request.project(),
                    operation_id: self.original.request.id()
                }
            )
            .unwrap()
            .is_none());
    }
}
#[test]
fn poisoned_original_slot_refuses_before_actual_native_prepare() {
    let f = Fixture::new();
    let original = Arc::clone(&f.original);
    let _ = std::panic::catch_unwind(move || {
        let _slot = original.state.lock().unwrap();
        panic!("lost original slot");
    });
    assert!(f.original.prepare_original().is_err());
    f.absent();
    assert!(f.original.broker.active.lock().unwrap().is_empty());
}
#[test]
fn occupied_work_slot_cannot_commit_another_original_or_drop_existing_work() {
    let f = Fixture::new();
    let prior = ArchiveExportPreviewRequest {
        request_id: Uuid::new_v4(),
        expected_revision: 0,
        project_id: f.original.request.project(),
        expected_lifecycle_generation: 0,
    };
    let prepared = f
        .native
        .service
        .prepare_chat_export_preview(&f.native.session, &prior)
        .unwrap();
    f.original.state.lock().unwrap().work = prepared.work;
    assert!(f.original.prepare_original().is_err());
    f.absent();
    assert_eq!(
        f.original
            .state
            .lock()
            .unwrap()
            .work
            .as_ref()
            .unwrap()
            .operation_id(),
        prior.request_id
    );
    assert!(f.original.broker.active.lock().unwrap().is_empty());
}
#[test]
fn original_native_work_is_retained_before_reply_and_second_prepare_is_spent() {
    let f = Fixture::new();
    let (state, operation) = f.original.prepare_original().unwrap();
    assert!(state.attempted && state.owner.is_some());
    assert_eq!(
        state.work.as_ref().unwrap().operation_id(),
        operation.operation_id
    );
    drop(state);
    assert!(f.original.prepare_original().is_err());
    assert!(f.original.view().unwrap().work_retained);
    assert!(f
        .original
        .broker
        .active
        .lock()
        .unwrap()
        .contains(&operation.operation_id));
    assert_eq!(
        f.original.inspect().unwrap().unwrap().control_revision,
        operation.control_revision
    );
}

#[test]
fn active_capacity_refusal_keeps_actual_fresh_work_before_failure_bookkeeping() {
    let f = Fixture::new();
    let mut prior = Vec::new();
    for _ in 0..4 {
        let request = Request::Preview(ArchiveExportPreviewRequest {
            request_id: Uuid::new_v4(),
            expected_revision: 0,
            project_id: f.original.request.project(),
            expected_lifecycle_generation: 0,
        });
        prior.push(
            f.original
                .broker
                .prepare(&f.original.c, || request.prepare(&f.original.c))
                .unwrap(),
        );
    }
    let (state, operation) = f.original.prepare_original().unwrap();
    assert_eq!(
        state.work.as_ref().unwrap().operation_id(),
        operation.operation_id
    );
    assert!(state.owner.is_none());
    assert!(state.attempted);
    assert!(matches!(
        operation.state,
        ArchiveExportPhase::Failed { partial: false, .. }
    ));
    drop(state);
    assert!(f.original.prepare_original().is_err());
    assert_eq!(f.original.broker.active.lock().unwrap().len(), 4);
    assert!(prior.iter().all(|p| p.worker.is_some()));
}
