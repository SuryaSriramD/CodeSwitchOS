use super::*;

struct ChildFixture(Option<Fixture>);
impl std::ops::Deref for ChildFixture {
    type Target = Fixture;
    fn deref(&self) -> &Fixture {
        self.0.as_ref().unwrap()
    }
}
impl Drop for ChildFixture {
    fn drop(&mut self) {
        let _ = fs::write(self.root.join("fixture-child-release"), b"release");
        self.service.lifecycle.shutdown();
        let deadline = Instant::now() + Duration::from_secs(4);
        while child_pid(self).is_some_and(alive) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        if child_pid(self).is_some_and(alive) {
            let fixture = self.0.as_mut().unwrap();
            fixture._temp.disable_cleanup(true);
            eprintln!(
                "Finite Stop fixture exit unconfirmed; retained {}",
                fixture._temp.path().display()
            );
        }
    }
}

fn child_pid(f: &Fixture) -> Option<i32> {
    fs::read_to_string(f.root.join("fixture-child-started"))
        .ok()?
        .parse::<i32>()
        .ok()
        .filter(|pid| *pid > 1)
}
fn alive(pid: i32) -> bool {
    // Observation only; cleanup is through the fixture's retained child handle
    // or its release barrier, never a signal to an unowned numeric PID.
    unsafe { libc::kill(pid, 0) == 0 }
}
fn stop(f: &Fixture, chat: &Conversation) {
    f.until(|| child_pid(f).filter(|pid| alive(*pid)));
    f.service
        .stop(StopRequest {
            project_id: f.project.clone(),
            conversation_id: chat.id.clone(),
            turn_id: chat.turns[0].id.clone(),
        })
        .unwrap();
}

#[test]
fn codex_stop_terminates_owned_command_before_releasing_writer() {
    let f = ChildFixture(Some(Fixture::held_with_provider_current("stop-command")));
    let chat = f.start("Run the fixture command");
    stop(&f, &chat);
    let done = f.wait(&chat.id);
    assert_eq!(done.turns[0].phase, Phase::Stopped);
    assert!(!alive(child_pid(&f).unwrap()));
    let methods = fs::read_to_string(f.root.join("methods")).unwrap();
    assert!(methods.contains("thread/backgroundTerminals/terminate\n"));
    assert!(methods.matches("thread/backgroundTerminals/list\n").count() >= 2);
    assert!(done.turns[0]
        .events
        .iter()
        .any(|event| event.text.contains("Fixture child reaped")
            && event.text.contains("Observed command exit: 143")));
    // A new writer is admitted only after the real fixture child was reaped.
    let next = f.service.send(f.request("Next", Some(chat.id))).unwrap();
    assert!(next.error.is_none());
    f.service.lifecycle.shutdown();
    f.wait(&next.conversation.unwrap().id);
}

#[test]
fn codex_stop_retains_unknown_commands_and_cannot_reactivate_after_broker_reopen() {
    let f = ChildFixture(Some(Fixture::held_with_provider_current(
        "stop-command-missing",
    )));
    let request = f.request("Run the fixture command", None);
    let chat = f
        .service
        .send(request.clone())
        .unwrap()
        .conversation
        .unwrap();
    stop(&f, &chat);
    let done = f.wait(&chat.id);
    assert_eq!(done.turns[0].phase, Phase::Interrupted);
    assert!(alive(child_pid(&f).unwrap()));
    assert_eq!(
        f.service
            .send(request.clone())
            .unwrap()
            .conversation
            .unwrap()
            .turns
            .len(),
        1
    );
    f.service
        .stop(StopRequest {
            project_id: f.project.clone(),
            conversation_id: chat.id.clone(),
            turn_id: chat.turns[0].id.clone(),
        })
        .unwrap();
    let reopened = Arc::new(
        ChatService::open(
            Backend {
                service: Arc::clone(&f.service.backend.service),
                session: Arc::clone(&f.service.backend.session),
                _application_lock: f.service.backend._application_lock.try_clone().unwrap(),
                workspace_root: f.service.backend.workspace_root.clone(),
                blobs: Arc::clone(&f.service.backend.blobs),
            },
            f.service.tools.clone(),
            Arc::default(),
        )
        .unwrap(),
    );
    assert_eq!(
        reopened
            .snapshot(&StatusRequest {
                project_id: f.project.clone(),
                conversation_id: Some(chat.id.clone()),
                command_id: None,
                provider: ChatProvider::Codex
            })
            .unwrap()
            .conversation
            .unwrap()
            .turns[0]
            .phase,
        Phase::Interrupted
    );
    for conversation in [None, Some(chat.id.clone())] {
        assert!(reopened
            .send(f.request("Do not replay", conversation))
            .unwrap()
            .error
            .is_some());
    }
    assert_eq!(fs::read_to_string(f.root.join("calls")).unwrap(), "x");
    assert!(!fs::read_to_string(f.root.join("methods"))
        .unwrap()
        .contains("thread/resume"));
}

#[test]
fn codex_stop_rejection_missing_terminal_and_synthetic_exit_remain_uncertain() {
    for mode in [
        "stop-command-rejected",
        "stop-command-no-terminal",
        "stop-command-synthetic",
    ] {
        eprintln!("Stop case {mode}: starting");
        let f = ChildFixture(Some(Fixture::held_with_provider_current(mode)));
        let chat = f.start("Run the fixture command");
        eprintln!("Stop case {mode}: admitted; waiting for child start");
        stop(&f, &chat);
        eprintln!("Stop case {mode}: Stop requested; waiting for outcome");
        assert_eq!(
            f.wait(&chat.id).turns[0].phase,
            Phase::Interrupted,
            "{mode}"
        );
        eprintln!("Stop case {mode}: uncertain ownership confirmed");
        assert!(
            f.service
                .send(f.request("No new writer", None))
                .unwrap()
                .error
                .is_some(),
            "{mode}"
        );
    }
}

#[test]
fn codex_stop_reconciles_completed_turn_racing_interrupt_rejection() {
    for mode in ["hold-complete-first", "hold-reject-first"] {
        let f = Fixture::held_with_provider_current(mode);
        let chat = f.start("Wait");
        f.until(|| f.root.join("calls").exists().then_some(()));
        f.service
            .stop(StopRequest {
                project_id: f.project.clone(),
                conversation_id: chat.id.clone(),
                turn_id: chat.turns[0].id.clone(),
            })
            .unwrap();
        assert_eq!(f.wait(&chat.id).turns[0].phase, Phase::Stopped, "{mode}");
        assert!(fs::read_to_string(f.root.join("methods"))
            .unwrap()
            .contains("thread/backgroundTerminals/list\n"));
    }
}

#[test]
fn codex_stop_waits_for_late_interrupt_ack_without_relisting() {
    let f = Fixture::held_with_provider_current("hold-ack-late");
    let chat = f.start("Wait");
    f.until(|| f.root.join("calls").exists().then_some(()));
    f.service
        .stop(StopRequest {
            project_id: f.project.clone(),
            conversation_id: chat.id.clone(),
            turn_id: chat.turns[0].id.clone(),
        })
        .unwrap();
    assert_eq!(f.wait(&chat.id).turns[0].phase, Phase::Stopped);
    assert_eq!(
        fs::read_to_string(f.root.join("methods"))
            .unwrap()
            .matches("thread/backgroundTerminals/list\n")
            .count(),
        1
    );
}

#[test]
fn codex_stop_before_original_turn_ack_keeps_uncertain_writer_and_never_replays() {
    let f = Fixture::held_with_provider_current("hold-before-turn-ack");
    let request = f.request("Wait for an original acknowledgment", None);
    let chat = f
        .service
        .send(request.clone())
        .unwrap()
        .conversation
        .unwrap();
    // The real fixture consumed the complete original turn/start frame, but
    // deliberately publishes no turn identity or terminal evidence.
    f.until(|| f.root.join("unacknowledged-turn").exists().then_some(()));
    f.service
        .stop(StopRequest {
            project_id: f.project.clone(),
            conversation_id: chat.id.clone(),
            turn_id: chat.turns[0].id.clone(),
        })
        .unwrap();
    let done = f.wait(&chat.id);
    assert_eq!(
        done.turns[0].phase,
        Phase::Interrupted,
        "{:?}",
        done.turns[0].error
    );
    assert!(done.turns[0].error.is_some());
    let recovered = f.service.send(request).unwrap().conversation.unwrap();
    assert_eq!(recovered.turns[0].id, chat.turns[0].id);
    assert_eq!(recovered.turns.len(), 1);
    for conversation in [None, Some(chat.id)] {
        assert!(f
            .service
            .send(f.request("No replacement after unacknowledged input", conversation))
            .unwrap()
            .error
            .is_some());
    }
    assert_eq!(fs::read_to_string(f.root.join("calls")).unwrap(), "x");
    let methods = fs::read_to_string(f.root.join("methods")).unwrap();
    assert!(!methods.contains("turn/interrupt"));
    assert!(!methods.contains("thread/resume"));
}
