use super::*;
use crate::{Actor, Command, Operation};
struct Fixture {
    _dir: tempfile::TempDir,
    service: Arc<CoordinatorService>,
    core: Arc<CoreSession>,
    project: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let service = Arc::new(CoordinatorService::new(
            codeswitch_storage::Store::open(dir.path().join("state.db"), &[80; 32]).unwrap(),
        ));
        let core = Arc::new(service.begin_execution_lifecycle().unwrap());
        crate::admission::initialization::initialize_fixture(&service, &core);
        let state = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Native reviewer source".into(),
                    root_path: dir.path().to_string_lossy().into(),
                },
            })
            .unwrap();
        let project = state.project.unwrap().id.parse().unwrap();
        Self {
            _dir: dir,
            service,
            core,
            project,
        }
    }
    fn enable(&self) {
        self.service
            .set_learning_review_settings(
                &self.core,
                &ReviewSettingsRequest {
                    scope: LearningScope {
                        expected_project_id: self.project,
                        expected_project_revision: self.service.snapshot().unwrap().revision,
                    },
                    command_id: Uuid::new_v4(),
                    expected_revision: 1,
                    enabled: true,
                },
            )
            .unwrap();
    }
    fn prepare(&self, stop: Arc<AtomicBool>) -> Result<LearningReviewerPreparation> {
        LearningReviewerPreparation::begin(
            Arc::clone(&self.service),
            Arc::clone(&self.core),
            self.project,
            Uuid::new_v4(),
            stop,
        )
    }
    fn commands(&self) -> u64 {
        let c = rusqlite::Connection::open(self._dir.path().join("state.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", "50".repeat(32)))
            .unwrap();
        c.query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
            .unwrap()
    }
}
#[test]
fn disabled_native_preparation_and_preexisting_stop_publish_nothing() {
    let f = Fixture::new();
    let before = f.commands();
    assert!(f.prepare(Arc::new(AtomicBool::new(false))).is_err());
    assert!(f.prepare(Arc::new(AtomicBool::new(true))).is_err());
    assert_eq!(f.commands(), before);
}
#[test]
fn original_preparation_stop_and_deadline_are_sticky_without_reservation_or_launch() {
    for timeout in [false, true] {
        let f = Fixture::new();
        f.enable();
        let stop = Arc::new(AtomicBool::new(false));
        let before = f.commands();
        let mut owner = f.prepare(Arc::clone(&stop)).unwrap();
        if timeout {
            owner.deadline = Instant::now();
        } else {
            stop.store(true, Ordering::Release);
        }
        assert!(owner.advance().is_err());
        assert!(!owner.ready());
        stop.store(false, Ordering::Release);
        assert!(owner.advance().is_err());
        assert_eq!(f.commands(), before);
    }
}
#[test]
fn original_terminal_record_keeps_only_native_facts_and_digest() {
    let terminal = codeswitch_runner::TerminalObservation {
        binding: None,
        reason: codeswitch_runner::StopReason::StopRequested,
        process_id: Some(42),
        exit_code: None,
        signal: Some(15),
        effect_outcome: codeswitch_runner::EffectOutcome::Unknown,
        cleanup: codeswitch_runner::CleanupObservation::Unknown,
        descendant_quiescence_verified: false,
        workspace_reconciled: false,
        output: codeswitch_runner::CapturedBytes {
            stdout_base64: "private-source-output".into(),
            stderr_base64: "private-error-output".into(),
            discarded_bytes: 0,
            capture_complete: false,
        },
        stream: None,
    };
    let body = serde_json::to_string(&ReviewerTerminal::observe(&terminal)).unwrap();
    assert!(!body.contains("private-source-output"));
    assert!(!body.contains("private-error-output"));
    assert!(!body.contains("descendantQuiescenceVerified"));
    assert!(!body.contains("workspaceReconciled"));
    assert!(body.contains("outputDigest"));
}
