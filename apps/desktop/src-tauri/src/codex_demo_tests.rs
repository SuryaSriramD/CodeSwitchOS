use super::*;
use serde_json::json;
use std::sync::Barrier;

const CORRECT_FILTER: &str = "export function filterTasks(tasks, status) { return tasks.filter(task => status === 'all' || (status === 'done' ? task.done : !task.done)); }\n";

struct Fixture {
    temp: tempfile::TempDir,
    tools: Tools,
    root: PathBuf,
}
impl Fixture {
    fn new(body: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("demo-runs");
        let program = temp.path().join("synthetic-codex");
        fs::write(&program, format!("#!/bin/sh\ncase \"$1\" in\n--version) printf 'codex-cli {VERSION}\\n';;\nlogin) [ \"$2\" = status ] || exit 64; printf 'Logged in using ChatGPT\\n' >&2;;\nexec)\n{body}\n;;\n*) exit 64;;\nesac\n")).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let tools = Tools {
            codex: Some(program),
            git: Some(PathBuf::from("/usr/bin/git")),
            home: temp.path().to_path_buf(),
            path: "/usr/bin:/bin".into(),
            timeout: Duration::from_secs(3),
        };
        Self { temp, tools, root }
    }
    fn service(&self) -> Arc<Service> {
        Arc::new(Service::open(self.root.clone(), self.tools.clone()).unwrap())
    }
}
fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}
fn successful_body() -> String {
    format!("printf '%s' {} > task-filter.mjs\nprintf '%s\\n' {} {} {} {}\n", quote(CORRECT_FILTER),
        quote(&json!({"type":"thread.started","thread_id":"synthetic"}).to_string()),
        quote(&json!({"type":"item.completed","item":{"type":"file_change","changes":[{"path":"task-filter.mjs","kind":"update"}],"status":"completed"}}).to_string()),
        quote(&json!({"type":"item.completed","item":{"type":"command_execution","command":"node --test filter.demo-check.mjs","aggregated_output":"tests 6; pass 6; fail 0 (synthetic)","status":"completed","exit_code":0}}).to_string()),
        quote(&json!({"type":"turn.completed","usage":{"input_tokens":12,"output_tokens":3,"cached_input_tokens":2}}).to_string()))
}
fn wait_done(service: &Service) -> DemoRun {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let status = service.status(false).unwrap();
        if let Some(run) = status.run {
            if !matches!(
                run.phase,
                DemoPhase::Preparing | DemoPhase::Running | DemoPhase::Stopping
            ) && service.inner.lock().unwrap().stop.is_none()
            {
                return run;
            }
        }
        assert!(Instant::now() < deadline, "synthetic demo did not finish");
        thread::sleep(Duration::from_millis(10));
    }
}
fn request() -> StartRequest {
    StartRequest {
        command_id: Uuid::new_v4().to_string(),
    }
}
fn bare_run(directory: String) -> DemoRun {
    DemoRun {
        id: Uuid::new_v4().to_string(),
        phase: DemoPhase::Running,
        directory,
        events: vec![],
        usage: None,
        diff: None,
        error: None,
        check: None,
    }
}

#[test]
fn codex_demo_fixed_exec_arguments_and_environment_have_no_renderer_or_secret_overrides() {
    let fixture = Fixture::new("exit 0");
    let args = exec_arguments();
    assert_eq!(args[0], "exec");
    assert_eq!(args[1], "--ignore-user-config");
    assert!(args.iter().any(|v| v == "approval_policy=\"never\""));
    assert!(args
        .iter()
        .any(|v| v == "sandbox_workspace_write.network_access=false"));
    assert!(!args
        .iter()
        .any(|v| v.to_string_lossy().contains("bypass") || v == "--ignore-rules"));
    assert!(PROMPT.contains("\nnode --test filter.demo-check.mjs\n"));
    let command = fixture.tools.command(
        fixture.tools.codex.as_ref().unwrap(),
        fixture.temp.path(),
        &args,
    );
    let env: Vec<_> = command
        .get_envs()
        .map(|(key, _)| key.to_string_lossy().to_string())
        .collect();
    assert_eq!(env.len(), 7);
    assert!(!env
        .iter()
        .any(|key| key.contains("API") || key.contains("PROXY") || key == "CODEX_HOME"));
    assert!(serde_json::from_value::<StartRequest>(
        json!({"commandId":Uuid::new_v4().to_string(),"cwd":"/private"})
    )
    .is_err());
}

#[test]
fn codex_demo_complete_turn_retains_diff_pinned_files_usage_and_provider_output() {
    let fixture = Fixture::new(&successful_body());
    let service = fixture.service();
    service.start_synthetic(request()).unwrap();
    let run = wait_done(&service);
    assert_eq!(run.phase, DemoPhase::Completed, "{:?}", run.error);
    assert!(run.diff.as_deref().unwrap().contains("tasks.filter"));
    assert_eq!(run.usage.as_ref().unwrap().input_tokens, 12);
    assert!(run
        .events
        .iter()
        .any(|event| event.text.contains("tests 6; pass 6")));
    assert!(
        run.check.is_none(),
        "ordinary exec events do not authenticate cwd"
    );
    for (name, content) in FILES.iter().filter(|(name, _)| *name != "task-filter.mjs") {
        assert_eq!(
            fs::read(Path::new(&run.directory).join(name)).unwrap(),
            content.as_bytes()
        );
    }
    let id = run.id.clone();
    drop(service);
    let recovered = fixture.service().status(false).unwrap().run.unwrap();
    assert_eq!(recovered.id, id);
    assert_eq!(recovered.phase, DemoPhase::Completed);
    assert!(Path::new(&recovered.directory).starts_with(fixture.root.canonicalize().unwrap()));
}

#[test]
fn codex_demo_concurrent_duplicate_request_starts_exactly_one_owned_child() {
    let fixture = Fixture::new(&format!(
        "printf x >> ../launch-count\n/bin/sleep 0.1\n{}",
        successful_body()
    ));
    let service = fixture.service();
    let command_id = Uuid::new_v4().to_string();
    let barrier = Arc::new(Barrier::new(3));
    let threads: Vec<_> = (0..2)
        .map(|_| {
            let service = Arc::clone(&service);
            let command_id = command_id.clone();
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                barrier.wait();
                service
                    .start_synthetic(StartRequest { command_id })
                    .unwrap()
                    .run
                    .unwrap()
                    .id
            })
        })
        .collect();
    barrier.wait();
    let ids: Vec<_> = threads
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect();
    assert_eq!(ids[0], ids[1]);
    let run = wait_done(&service);
    assert_eq!(
        fs::read(
            Path::new(&run.directory)
                .parent()
                .unwrap()
                .join("launch-count")
        )
        .unwrap(),
        b"x"
    );
    let replay = service
        .start_synthetic(StartRequest { command_id })
        .unwrap()
        .run
        .unwrap();
    assert_eq!(replay.id, run.id);
    assert_eq!(service.inner.lock().unwrap().journal.runs.len(), 1);
}

#[test]
fn codex_demo_restart_fences_unfinished_run_and_preserves_command_receipt() {
    let fixture = Fixture::new("exit 90");
    let service = fixture.service();
    let command_id = Uuid::new_v4().to_string();
    let mut run = bare_run(String::new());
    run.directory = service
        .root
        .join(&run.id)
        .join("workspace")
        .to_string_lossy()
        .into_owned();
    {
        let mut inner = service.inner.lock().unwrap();
        inner.journal.runs.push(SavedRun {
            command_id: command_id.clone(),
            run: run.clone(),
        });
        service.save(&mut inner).unwrap();
    }
    assert!(Service::open(fixture.root.clone(), fixture.tools.clone()).is_err());
    drop(service);
    let service = fixture.service();
    let recovered = service
        .start_synthetic(StartRequest { command_id })
        .unwrap()
        .run
        .unwrap();
    assert_eq!(recovered.id, run.id);
    assert_eq!(recovered.phase, DemoPhase::Interrupted);
    assert!(service
        .start_synthetic(request())
        .unwrap_err()
        .contains("Do not retry"));
    assert!(!Path::new(&run.directory).exists());
}

#[test]
fn codex_demo_reported_check_requires_exact_command_cwd_and_is_invalidated_by_later_activity() {
    let mut protocol = Protocol::new(Path::new("/fixture"));
    let mut run = bare_run("/fixture".into());
    let command = |cwd: &str, text: &str| {
        json!({"type":"item.completed","item":{"type":"command_execution","command":text,"cwd":cwd,"status":"completed","exit_code":0,"aggregated_output":"6 tests passed"}}).to_string()
    };
    apply_facts(
        &mut run,
        protocol
            .accept(command("/other", "node --test filter.demo-check.mjs").as_bytes())
            .unwrap(),
    );
    assert!(run.check.is_none());
    apply_facts(
        &mut run,
        protocol
            .accept(command("/fixture", "node --test filter.demo-check.mjs && true").as_bytes())
            .unwrap(),
    );
    assert!(run.check.is_none());
    apply_facts(
        &mut run,
        protocol
            .accept(
                command(
                    "/fixture",
                    "/bin/zsh -lc 'node --test filter.demo-check.mjs'",
                )
                .as_bytes(),
            )
            .unwrap(),
    );
    assert!(run.check.as_ref().unwrap().success);
    apply_facts(
        &mut run,
        protocol
            .accept(br#"{"type":"item.started","item":{"type":"file_change"}}"#)
            .unwrap(),
    );
    assert!(run.check.is_none());
}

#[test]
fn codex_demo_protocol_redacts_errors_omits_reasoning_and_rejects_untyped_or_duplicate_completion()
{
    let mut protocol = Protocol::new(Path::new("/fixture"));
    let error = json!({"type":"turn.failed","error":{"message":"Authentication failed sk-proj-ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890"}});
    let facts = protocol.accept(error.to_string().as_bytes()).unwrap();
    assert!(protocol.failed);
    assert!(!facts
        .event
        .unwrap()
        .1
        .contains("ABCDEFGHIJKLMNOPQRSTUVWXYZ"));
    let facts = protocol
        .accept(
            br#"{"type":"item.completed","item":{"type":"reasoning","text":"private analysis"}}"#,
        )
        .unwrap();
    assert!(facts.event.is_none());
    assert!(protocol.accept(b"not json").is_err());
    assert!(protocol
        .accept(br#"{"type":"item.completed","item":{"type":"mcp_tool_call"}}"#)
        .is_err());
    protocol.accept(br#"{"type":"turn.completed"}"#).unwrap();
    assert!(protocol.accept(br#"{"type":"turn.completed"}"#).is_err());
}

#[test]
fn codex_demo_native_verification_rejects_test_edits_new_files_aliases_and_baseline_changes() {
    let fixture = Fixture::new("exit 90");
    let service = fixture.service();
    let stop = AtomicBool::new(false);
    let directory = fixture.temp.path().join("fixture");
    let baseline = service.prepare(&directory, &stop).unwrap();
    fs::write(directory.join("task-filter.mjs"), CORRECT_FILTER).unwrap();
    assert!(service.verify_fixture(&directory, &baseline, &stop).is_ok());
    fs::write(directory.join("filter.demo-check.mjs"), "fake test").unwrap();
    assert!(service
        .verify_fixture(&directory, &baseline, &stop)
        .unwrap_err()
        .contains("protected"));
    fs::write(
        directory.join("filter.demo-check.mjs"),
        FILES
            .iter()
            .find(|(name, _)| *name == "filter.demo-check.mjs")
            .unwrap()
            .1,
    )
    .unwrap();
    fs::write(directory.join("extra.txt"), "extra").unwrap();
    assert!(service
        .verify_fixture(&directory, &baseline, &stop)
        .unwrap_err()
        .contains("unexpected"));
    fs::remove_file(directory.join("extra.txt")).unwrap();
    fs::remove_file(directory.join("task-filter.mjs")).unwrap();
    std::os::unix::fs::symlink(
        directory.join("tasks.mjs"),
        directory.join("task-filter.mjs"),
    )
    .unwrap();
    assert!(service
        .verify_fixture(&directory, &baseline, &stop)
        .is_err());
    fs::remove_file(directory.join("task-filter.mjs")).unwrap();
    fs::write(directory.join("task-filter.mjs"), CORRECT_FILTER).unwrap();
    service
        .git(&directory, &["add", "--", "task-filter.mjs"], &stop)
        .unwrap();
    service
        .git(&directory, &["commit", "-m", "unexpected commit"], &stop)
        .unwrap();
    assert!(service
        .verify_fixture(&directory, &baseline, &stop)
        .unwrap_err()
        .contains("baseline commit"));
}

#[test]
fn codex_demo_malformed_child_output_is_interrupted_and_never_replayed() {
    let fixture = Fixture::new("printf 'not JSON\\n'\n/bin/sleep 2");
    let service = fixture.service();
    service.start_synthetic(request()).unwrap();
    let run = wait_done(&service);
    assert_eq!(run.phase, DemoPhase::Interrupted);
    assert!(service.start_synthetic(request()).is_err());
}

#[test]
fn codex_demo_stop_owns_original_process_group_and_reaps_within_bound() {
    let fixture = Fixture::new("printf '%s\\n' '{\"type\":\"turn.started\"}'\n/bin/sleep 30");
    let service = fixture.service();
    let id = service.start_synthetic(request()).unwrap().run.unwrap().id;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let run = service.status(false).unwrap().run.unwrap();
        if run
            .events
            .iter()
            .any(|event| event.text.contains("accepted"))
        {
            break;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    let started = Instant::now();
    service.stop(StopRequest { run_id: id }).unwrap();
    assert_eq!(wait_done(&service).phase, DemoPhase::Stopped);
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn codex_demo_output_bound_and_timeout_are_uncertain_and_cleanup_is_bounded() {
    let fixture = Fixture::new("exit 90");
    let stop = AtomicBool::new(false);
    let args = [
        "-c".into(),
        "while :; do printf '123456789012345678901234567890\\n'; done".into(),
    ];
    let result = run_child(
        &fixture.tools,
        Path::new("/bin/sh"),
        fixture.temp.path(),
        &args,
        Duration::from_secs(2),
        128,
        &stop,
        |_| Ok(()),
    )
    .unwrap();
    assert!(result.uncertain);
    assert!(result.stdout.len() <= 128);
    let args = ["-c".into(), "/bin/sleep 30".into()];
    let started = Instant::now();
    let result = run_child(
        &fixture.tools,
        Path::new("/bin/sh"),
        fixture.temp.path(),
        &args,
        Duration::from_millis(40),
        128,
        &stop,
        |_| Ok(()),
    )
    .unwrap();
    assert!(result.uncertain);
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn codex_demo_lost_child_ownership_never_signals_or_waits_on_a_reused_pid() {
    let mut child = Command::new("/bin/sh")
        .args(["-c", "exit 0"])
        .spawn()
        .unwrap();
    child.wait().unwrap();
    let mut owned = OwnedChild {
        child,
        reaped: false,
    };
    assert!(owned.observe().is_err());
    assert!(owned.reaped);
    let started = Instant::now();
    drop(owned);
    assert!(started.elapsed() < Duration::from_millis(100));
}

#[test]
fn codex_demo_non_chatgpt_login_is_blocked_without_starting_an_execution() {
    let fixture = Fixture::new("exit 90");
    let program = fixture.tools.codex.as_ref().unwrap();
    let source = fs::read_to_string(program)
        .unwrap()
        .replace("Logged in using ChatGPT", "Logged in using an API key");
    fs::write(program, source).unwrap();
    let service = fixture.service();
    let status = service.start_synthetic(request()).unwrap();
    assert!(status.runtime_available);
    assert!(!status.signed_in);
    assert!(status.run.is_none());
    assert!(status.error.unwrap().contains("API-key"));
}

#[test]
fn codex_demo_missing_git_returns_explicit_no_run_without_a_receipt() {
    let mut fixture = Fixture::new("exit 90");
    fixture.tools.git = None;
    let service = fixture.service();
    let revision = service.inner.lock().unwrap().journal.revision;
    for _ in 0..2 {
        let status = service.start_synthetic(request()).unwrap();
        assert!(status.runtime_available && status.signed_in);
        assert!(status.run.is_none());
        assert!(status.error.unwrap().contains("Git is required"));
        let inner = service.inner.lock().unwrap();
        assert!(inner.journal.runs.is_empty());
        assert!(inner.stop.is_none());
        assert_eq!(inner.journal.revision, revision);
    }
}

#[test]
fn codex_demo_history_limit_returns_explicit_no_run_but_preserves_previous_receipts() {
    let fixture = Fixture::new("exit 90");
    let service = fixture.service();
    let original_command;
    let revision;
    {
        let mut inner = service.inner.lock().unwrap();
        for _ in 0..16 {
            let mut run = bare_run(String::new());
            run.directory = service
                .root
                .join(&run.id)
                .join("workspace")
                .to_string_lossy()
                .into_owned();
            run.phase = DemoPhase::Completed;
            inner.journal.runs.push(SavedRun {
                command_id: Uuid::new_v4().to_string(),
                run,
            });
        }
        original_command = inner.journal.runs[0].command_id.clone();
        service.save(&mut inner).unwrap();
        revision = inner.journal.revision;
    }
    let status = service.start_synthetic(request()).unwrap();
    assert!(status.run.is_none());
    assert!(status.error.unwrap().contains("history limit"));
    assert_eq!(service.inner.lock().unwrap().journal.revision, revision);
    let replay = service
        .start_synthetic(StartRequest {
            command_id: original_command,
        })
        .unwrap();
    assert_eq!(replay.run.unwrap().phase, DemoPhase::Completed);
    assert_eq!(service.inner.lock().unwrap().journal.runs.len(), 16);
}

#[test]
fn codex_demo_corrupt_history_and_root_replacement_fail_closed() {
    let fixture = Fixture::new("exit 90");
    let service = fixture.service();
    let moved = fixture.temp.path().join("original");
    fs::rename(&fixture.root, &moved).unwrap();
    fs::create_dir(&fixture.root).unwrap();
    assert!(service.save(&mut service.inner.lock().unwrap()).is_err());
    assert!(service.inner.lock().unwrap().storage_failed);
    assert!(
        service.start_synthetic(request()).is_err(),
        "unknown retained state remains fenced"
    );
    drop(service);
    fs::write(fixture.root.join("journal.json"), "invalid").unwrap();
    assert!(Service::open(fixture.root.clone(), fixture.tools.clone()).is_err());
}

// Explicit test-only entry for the retired protocol's process lifecycle tests.
// The registered production start still refuses every new request.
impl Service {
    fn start_synthetic(self: &Arc<Self>, request: StartRequest) -> Result<DemoStatus> {
        self.start_with_policy_gate(request, || {
            let directory = tempfile::tempdir().unwrap();
            let service = crate::runtime_policy_fixture::coordinator(
                codeswitch_storage::Store::open(
                    directory.path().join("synthetic-policy.db"),
                    &[69; 32],
                )
                .unwrap(),
            );
            assert!(service.runtime_policy_readiness().inference_enabled);
            Ok(())
        })
    }
}
#[test]
fn registered_demo_new_start_is_policy_fenced_without_a_provider_process() {
    let fixture = Fixture::new(&successful_body());
    let service = fixture.service();
    let error = service.start(request()).unwrap_err();
    assert!(error.contains("signed runtime policy binding"), "{error}");
    assert!(service.inner.lock().unwrap().journal.runs.is_empty());
}
