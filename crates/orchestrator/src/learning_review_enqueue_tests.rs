use super::*;
use crate::native_process_evidence::{
    AppendNativeProcessObservation, NativeProcessData, NativeProcessKind, PrepareNativeProcess,
};
use crate::{Actor, Command, Operation};
use std::os::unix::fs::PermissionsExt;
struct Fixture {
    dir: tempfile::TempDir,
    _lock: codeswitch_storage::RetainedApplicationLock,
    service: Arc<CoordinatorService>,
    core: Arc<CoreSession>,
    project: Uuid,
}
impl Fixture {
    fn new(enabled: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let (mut service, core, lock) =
            crate::connections::current::tests::fixture_service(dir.path(), &[91; 32]);
        service.runtime_policy_trust = crate::runtime_policy::PRODUCTION_TRUST;
        crate::admission::initialization::initialize_fixture(&service, &core);
        let state = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Retained review enqueue".into(),
                    root_path: dir.path().to_string_lossy().into(),
                },
            })
            .unwrap();
        let project = state.project.unwrap().id.parse().unwrap();
        if enabled {
            service
                .set_learning_review_settings(
                    &core,
                    &ReviewSettingsRequest {
                        scope: LearningScope {
                            expected_project_id: project,
                            expected_project_revision: state.revision,
                        },
                        command_id: Uuid::new_v4(),
                        expected_revision: 1,
                        enabled: true,
                    },
                )
                .unwrap();
        }
        Self {
            dir,
            _lock: lock,
            service: Arc::new(service),
            core: Arc::new(core),
            project,
        }
    }
    fn source(&self) -> NativeProcessEvidenceRef {
        let copy = self
            .service
            .resolve_working_copy(&self.core, self.project, "original")
            .unwrap();
        let batch = self
            .service
            .prepare_native_process(
                &self.core,
                &PrepareNativeProcess {
                    request_id: Uuid::new_v4(),
                    project_id: self.project,
                    original_project_revision: self.service.snapshot().unwrap().revision,
                    binding: copy.binding,
                    kind: NativeProcessKind::PtyShell,
                    canonical_cwd: copy.root.to_str().unwrap().into(),
                    program: "/bin/sh".into(),
                    args: vec![],
                    definition: None,
                    native_service_session_id: None,
                },
            )
            .unwrap();
        let receipt = self
            .service
            .append_native_launcher_observation(
                &self.core,
                &AppendNativeProcessObservation {
                    event_id: Uuid::new_v4(),
                    project_id: self.project,
                    process_run_id: batch.receipt.process_run_id,
                    expected_revision: batch.receipt.revision,
                    observed_at_ms: 1,
                    data: NativeProcessData::LaunchNotStarted {
                        detail: "Fixture never launched a process".into(),
                    },
                },
            )
            .unwrap();
        NativeProcessEvidenceRef {
            project_id: receipt.project_id,
            process_run_id: receipt.process_run_id,
            command_id: receipt.command_id,
            project_sequence: receipt.project_sequence,
            revision: receipt.revision,
            event_id: receipt.event_id,
            request_digest: receipt.request_digest,
        }
    }
    fn begin(
        &self,
        reference: NativeProcessEvidenceRef,
        stop: Arc<AtomicBool>,
    ) -> Result<LearningReviewEnqueuePreparation> {
        LearningReviewEnqueuePreparation::begin(
            Arc::clone(&self.service),
            Arc::clone(&self.core),
            reference,
            stop,
            Arc::new(AtomicBool::new(false)),
            Instant::now() + Duration::from_secs(REVIEW_DEADLINE_SECONDS),
        )
    }
    fn counts(&self) -> (u64, u64) {
        let c = rusqlite::Connection::open(self.dir.path().join("projects.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", "5b".repeat(32)))
            .unwrap();
        c.query_row("SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM projections WHERE projection_key LIKE 'learning.review.job.v1.%')",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap()
    }
}
fn ready(owner: &mut LearningReviewEnqueuePreparation) {
    for _ in 0..1000 {
        if owner.ready() {
            return;
        }
        owner.advance().unwrap();
    }
    assert!(
        owner.ready(),
        "actual retained source collection did not complete"
    );
}
#[test]
fn cold_original_publishes_one_metadata_job_and_recovery_does_not_dispatch() {
    let f = Fixture::new(true);
    let reference = f.source();
    let before = f.counts();
    let mut owner = f
        .begin(reference.clone(), Arc::new(AtomicBool::new(false)))
        .unwrap();
    assert!(owner.finish().is_err());
    assert_eq!(before, f.counts());
    ready(&mut owner);
    assert_eq!(before, f.counts(), "source preparation must be read-only");
    let receipt = owner.finish().unwrap();
    assert!(receipt.original.is_some());
    assert!(!receipt.duplicate);
    assert!(!receipt.execution_available);
    let after = f.counts();
    assert_eq!(after.1, before.1 + 1);
    assert!(owner.finish().is_err());
    let mut retry = f
        .begin(reference, Arc::new(AtomicBool::new(false)))
        .unwrap();
    ready(&mut retry);
    let recovered = retry.finish().unwrap();
    assert!(recovered.duplicate);
    assert_eq!(receipt.original, recovered.original);
    assert_eq!(after, f.counts());
}
#[test]
fn stop_during_collection_is_sticky_and_never_creates_a_job() {
    let f = Fixture::new(true);
    let reference = f.source();
    let stop = Arc::new(AtomicBool::new(false));
    let mut owner = f.begin(reference.clone(), Arc::clone(&stop)).unwrap();
    let before = f.counts();
    owner.advance().unwrap();
    stop.store(true, Ordering::Release);
    assert!(owner.advance().is_err());
    stop.store(false, Ordering::Release);
    assert!(owner.advance().is_err());
    assert!(owner.finish().is_err());
    assert!(f.begin(reference, Arc::new(AtomicBool::new(true))).is_err());
    assert_eq!(before, f.counts());
}
#[test]
fn settings_change_after_collection_cannot_rebind_the_original() {
    let f = Fixture::new(true);
    let reference = f.source();
    let mut owner = f
        .begin(reference, Arc::new(AtomicBool::new(false)))
        .unwrap();
    ready(&mut owner);
    f.service
        .set_learning_review_settings(
            &f.core,
            &ReviewSettingsRequest {
                scope: LearningScope {
                    expected_project_id: f.project,
                    expected_project_revision: f.service.snapshot().unwrap().revision,
                },
                command_id: Uuid::new_v4(),
                expected_revision: 2,
                enabled: false,
            },
        )
        .unwrap();
    let before = f.counts();
    assert!(owner.finish().is_err());
    assert_eq!(before, f.counts());
}
#[test]
fn disabled_preparation_omits_without_resolving_a_supplied_process_pin() {
    let f = Fixture::new(false);
    let event = Uuid::new_v4();
    let reference = NativeProcessEvidenceRef {
        project_id: f.project,
        process_run_id: Uuid::new_v4(),
        command_id: event,
        project_sequence: 1,
        revision: 2,
        event_id: Some(event),
        request_digest: "a".repeat(64),
    };
    let before = f.counts();
    let mut owner = f
        .begin(reference, Arc::new(AtomicBool::new(false)))
        .unwrap();
    ready(&mut owner);
    let receipt = owner.finish().unwrap();
    assert!(receipt.original.is_none());
    assert!(receipt.omitted.is_some());
    assert!(!receipt.execution_available);
    assert_eq!(before, f.counts());
}
