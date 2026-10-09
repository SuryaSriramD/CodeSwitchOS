use super::*;
use crate::native_activity::{resources::tests::Fixture, NativeActivity, State as ActivityState};
use codeswitch_orchestrator::{Actor, Command, Operation};

struct TerminalFixture {
    native: Fixture,
    ledger: Arc<NativeActivity>,
    terminal: Arc<Terminal>,
    _writer: DirectChatWriter,
    _slave: Box<dyn portable_pty::SlavePty + Send>,
    _root: tempfile::TempDir,
}
impl TerminalFixture {
    fn new() -> Self {
        Self::with_git(false)
    }
    fn with_git(git: bool) -> Self {
        let native = Fixture::new();
        let root = tempfile::tempdir().unwrap();
        if git {
            git2::Repository::init(root.path()).unwrap();
        }
        let created = native
            .service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Subordinate terminal IO".into(),
                    root_path: root.path().to_string_lossy().into(),
                },
            })
            .unwrap();
        let project = created.project.unwrap().id.parse().unwrap();
        let binding = native
            .service
            .resolve_working_copy(&native.session, project, "original")
            .unwrap()
            .binding;
        let scope = Scope {
            expected_project_id: project,
            expected_project_revision: created.revision,
            working_copy: Some(binding.clone()),
        };
        let ledger = NativeActivity::new();
        let broker = IdeWorkspaceBroker::with_activity(Arc::clone(&ledger));
        let start = TerminalStart {
            request_id: Uuid::new_v4(),
            scope: scope.clone(),
            rows: 24,
            cols: 80,
        };
        let (registered, _) = broker.register_start(&start, None).unwrap();
        let activity = Arc::clone(registered.activity.as_ref().unwrap());
        activity.bind_runtime(&native.runtime()).unwrap();
        let writer = native
            .service
            .reserve_human_working_copy_writer(&native.session, &binding, Uuid::new_v4())
            .unwrap();
        // Real disposable PTY handles, but deliberately no child/process/output
        // tasks. The tests exercise only the bounded synchronous control lane.
        let pair = native_pty_system().openpty(size(24, 80).unwrap()).unwrap();
        let input = pair.master.take_writer().unwrap();
        let terminal = Arc::new(Terminal {
            activity: Some(activity),
            metadata_enqueued: AtomicUsize::new(0),
            metadata_retained: AtomicUsize::new(0),
            metadata_failed: AtomicBool::new(false),
            pending_evidence: Mutex::new(None),
            settlement_confirmed: AtomicBool::new(false),
            original_scope: scope,
            original_rows: 24,
            original_cols: 80,
            core_instance: native.session.instance(),
            core_generation: native.session.generation(),
            project_id: project,
            request_id: start.request_id,
            binding,
            id: Uuid::new_v4(),
            root: root.path().canonicalize().unwrap(),
            output: Mutex::new(TerminalOutput {
                chunks: VecDeque::new(),
                bytes: 0,
                sequence: 0,
                phase: "running".into(),
                message: None,
                observation: TerminalObservation::started().unwrap(),
                evidence: None,
            }),
            input: Mutex::new(input),
            pty: Mutex::new(pair.master),
            stop: Arc::new(AtomicBool::new(false)),
            done: AtomicBool::new(false),
        });
        Self {
            native,
            ledger,
            terminal,
            _writer: writer,
            _slave: pair.slave,
            _root: root,
        }
    }
    fn session(&self) -> TerminalRequest {
        TerminalRequest {
            project_id: self.terminal.project_id,
            session_id: self.terminal.id,
            after_sequence: 0,
        }
    }
    fn write_request(&self) -> TerminalWrite {
        TerminalWrite {
            session: self.session(),
            data: "abc\n".into(),
        }
    }
    fn resize_request(&self) -> TerminalResize {
        TerminalResize {
            session: self.session(),
            rows: 40,
            cols: 100,
        }
    }
    fn original(&self, input: &impl Serialize) -> workbench::Original {
        self.original_in(&self.ledger, input)
    }
    fn original_in(
        &self,
        ledger: &Arc<NativeActivity>,
        input: &impl Serialize,
    ) -> workbench::Original {
        let workbench::Admission::New(pending) = workbench::admit(
            ledger,
            Family::TerminalInput,
            Uuid::new_v4(),
            self.terminal.project_id,
            input,
        )
        .unwrap() else {
            panic!("fresh terminal input")
        };
        let resources = self
            .terminal
            .activity
            .as_ref()
            .unwrap()
            .resources()
            .unwrap();
        pending.bind_retained(&resources).unwrap()
    }
    fn assert_only_parent(&self) {
        let capture = self.ledger.collect().unwrap();
        let view = capture.observe().unwrap();
        assert_eq!(view.entries().len(), 1);
        assert_eq!(view.entries()[0].family, Family::Terminal);
        assert_eq!(view.entries()[0].state, ActivityState::Held);
        assert!(view.entries()[0].attempted);
        assert!(!view.missing_coverage().is_empty());
        capture.reopen().unwrap();
    }
    fn assert_unknown_input(&self, expected: ActivityState) {
        let view = self.ledger.collect().unwrap().observe().unwrap();
        assert_eq!(view.entries().len(), 2);
        assert!(view
            .entries()
            .iter()
            .any(|e| e.family == Family::Terminal && e.state == ActivityState::Held));
        assert!(view
            .entries()
            .iter()
            .any(|e| e.family == Family::TerminalInput && e.state == expected));
    }
}

#[test]
fn real_pty_write_and_resize_retire_only_subordinate_calls() {
    let f = TerminalFixture::new();
    for _ in 0..8 {
        let request = f.write_request();
        write(
            f.original(&("write", &request)),
            Arc::clone(&f.terminal),
            request,
        )
        .unwrap();
        f.assert_only_parent();
        let request = f.resize_request();
        resize(
            f.original(&("resize", &request)),
            Arc::clone(&f.terminal),
            request,
        )
        .unwrap();
        let actual = f.terminal.pty.lock().unwrap().get_size().unwrap();
        assert_eq!((actual.rows, actual.cols), (40, 100));
        f.assert_only_parent();
    }
    // IO retirement did not release the actual human working-copy writer.
    assert!(f
        .native
        .service
        .with_settled_working_copy(&f.native.session, &f.terminal.binding, |_| Ok(()))
        .is_err());
}

#[test]
fn consumed_control_cannot_be_reissued_from_lost_result_or_terminal_view() {
    let f = TerminalFixture::new();
    let request = f.resize_request();
    let mut original = f.original(&("resize", &request));
    let proof = observe_resize(&mut original, Arc::clone(&f.terminal), request).unwrap();
    assert!(proof.is_some());
    let saved = serde_json::to_value(f.terminal.view(0).unwrap()).unwrap();
    assert_eq!(saved["phase"], "running");
    drop(proof);
    assert!(observe_resize(&mut original, Arc::clone(&f.terminal), f.resize_request()).is_err());
    drop(original);
    f.assert_unknown_input(ActivityState::LostRecoveryRequired);
}

#[test]
fn failed_or_partially_delivered_input_retains_original_and_parent() {
    for fail_flush in [false, true] {
        let f = TerminalFixture::new();
        let bytes = Arc::new(Mutex::new(Vec::new()));
        *f.terminal.input.lock().unwrap() = Box::new(FaultWriter {
            bytes: Arc::clone(&bytes),
            fail_flush,
        });
        let request = f.write_request();
        assert!(write(
            f.original(&("write", &request)),
            Arc::clone(&f.terminal),
            request
        )
        .is_err());
        assert_eq!(bytes.lock().unwrap().len(), if fail_flush { 4 } else { 1 });
        f.assert_unknown_input(ActivityState::ReturnedRecoveryRequired);
    }
}
struct FaultWriter {
    bytes: Arc<Mutex<Vec<u8>>>,
    fail_flush: bool,
}
impl Write for FaultWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let mut saved = self.bytes.lock().unwrap();
        if !saved.is_empty() {
            return Err(std::io::Error::other("fixture partial delivery"));
        }
        let n = if self.fail_flush { bytes.len() } else { 1 };
        saved.extend_from_slice(&bytes[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Err(std::io::Error::other("fixture unavailable flush"))
    }
}

#[test]
fn stale_core_stop_or_invalid_size_cannot_issue_control_completion() {
    for invalid in ["core", "stop", "size"] {
        let f = TerminalFixture::new();
        let mut request = f.resize_request();
        if invalid == "size" {
            request.cols = 0;
        }
        let original = f.original(&("resize", &request));
        if invalid == "core" {
            f.native.service.begin_execution_lifecycle().unwrap();
        }
        if invalid == "stop" {
            f.terminal.stop.store(true, Ordering::SeqCst);
        }
        assert!(resize(original, Arc::clone(&f.terminal), request).is_err());
        let actual = f.terminal.pty.lock().unwrap().get_size().unwrap();
        assert_eq!((actual.rows, actual.cols), (24, 80));
        f.assert_unknown_input(ActivityState::ReturnedRecoveryRequired);
    }
}

#[test]
fn foreign_ledger_cannot_dispatch_or_retire_without_original_parent() {
    let f = TerminalFixture::new();
    let other = NativeActivity::new();
    let request = f.resize_request();
    let original = f.original_in(&other, &("resize", &request));
    assert!(resize(original, Arc::clone(&f.terminal), request).is_err());
    let actual = f.terminal.pty.lock().unwrap().get_size().unwrap();
    assert_eq!((actual.rows, actual.cols), (24, 80));
    let view = other.collect().unwrap().observe().unwrap();
    assert_eq!(
        view.entries()[0].state,
        ActivityState::ReturnedRecoveryRequired
    );
    f.assert_only_parent();
}

#[test]
fn capture_closes_fresh_control_but_original_completion_still_invalidates_observation() {
    let f = TerminalFixture::new();
    let request = f.resize_request();
    let original = f.original(&("resize", &request));
    let capture = f.ledger.collect().unwrap();
    let before = capture.observe().unwrap();
    assert!(workbench::admit(
        &f.ledger,
        Family::TerminalInput,
        Uuid::new_v4(),
        f.terminal.project_id,
        &("resize", &request)
    )
    .is_err());
    resize(original, Arc::clone(&f.terminal), request).unwrap();
    assert!(capture.revalidate(&before).is_err());
    assert_eq!(capture.observe().unwrap().entries().len(), 1);
    assert_eq!(
        capture.observe().unwrap().entries()[0].family,
        Family::Terminal
    );
}

#[test]
fn deletion_fence_prevents_terminal_bytes_and_preserves_both_originals() {
    let f = TerminalFixture::new();
    let bytes = Arc::new(Mutex::new(Vec::new()));
    *f.terminal.input.lock().unwrap() = Box::new(FaultWriter {
        bytes: Arc::clone(&bytes),
        fail_flush: true,
    });
    let request = f.write_request();
    let original = f.original(&("write", &request));
    let runtime = f.native.runtime();
    let path = runtime
        .lock()
        .unwrap()
        .application_directory
        .join("state.db");
    let store = codeswitch_storage::Store::open(path, &[71; 32]).unwrap();
    store.commit_with_inventory(
        &codeswitch_orchestrator::project_lifecycle::project_lifecycle_key(f.terminal.project_id),
        0, &Uuid::new_v4().to_string(),
        &serde_json::json!({"schema_version":1,"project_id":f.terminal.project_id,"generation":1,"state":"deleting"}),
        &[], &[], &[], &codeswitch_storage::CommitInventory::project(&f.terminal.project_id.to_string(),0)
    ).unwrap();
    assert!(write(original, Arc::clone(&f.terminal), request).is_err());
    assert!(bytes.lock().unwrap().is_empty());
    f.assert_unknown_input(ActivityState::ReturnedRecoveryRequired);
}

#[test]
fn git_backed_terminal_control_success_keeps_the_unsettled_probe_scope() {
    let f = TerminalFixture::with_git(true);
    let request = f.resize_request();
    let mut original = f.original(&("resize", &request));
    let proof = observe_resize(&mut original, Arc::clone(&f.terminal), request).unwrap();
    assert!(proof.is_none());
    let actual = f.terminal.pty.lock().unwrap().get_size().unwrap();
    assert_eq!((actual.rows, actual.cols), (40, 100));
    original.returned().unwrap();
    f.assert_unknown_input(ActivityState::ReturnedRecoveryRequired);
}

#[test]
fn genuine_control_completion_cannot_be_transferred_to_another_input() {
    let f = TerminalFixture::new();
    let request = f.resize_request();
    let mut first = f.original(&("resize", &request));
    let proof = observe_resize(&mut first, Arc::clone(&f.terminal), request)
        .unwrap()
        .unwrap();
    let request = f.resize_request();
    let mut second = f.original(&("resize", &request));
    let other = observe_resize(&mut second, Arc::clone(&f.terminal), request)
        .unwrap()
        .unwrap();
    drop(other);
    assert!(second.settle_terminal_control(proof).is_err());
    drop(first);
    let view = f.ledger.collect().unwrap().observe().unwrap();
    assert_eq!(view.entries().len(), 3);
    assert_eq!(
        view.entries()
            .iter()
            .filter(|e| e.family == Family::TerminalInput
                && e.state == ActivityState::LostRecoveryRequired)
            .count(),
        2
    );
    assert!(view
        .entries()
        .iter()
        .any(|e| e.family == Family::Terminal && e.state == ActivityState::Held));
}
