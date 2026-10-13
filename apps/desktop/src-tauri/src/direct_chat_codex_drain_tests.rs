use super::*;

fn observe_fixture(mode: &str) -> (Fixture, provider::Outcome, Vec<provider::Effect>, usize) {
    let fixture = Fixture::held_with_provider_current(mode);
    let mut effects = Vec::new();
    let mut tool_calls = 0;
    let outcome = provider::run_codex_with_settings(
        &fixture.service.tools,
        &fixture.root,
        "Fixture final transport evidence",
        None,
        &ModelSettings::default(),
        &AtomicBool::new(false),
        |effect| {
            if matches!(mode, "tail-tool" | "tail-tool-bootstrap-id")
                && matches!(&effect, provider::Effect::ProtocolObservation { value, .. }
                    if value["method"] == "turn/completed"
                        && value["params"]["threadId"] == "fixture-session"
                        && value["params"]["turn"]["id"] == "fixture-turn"
                        && value["params"]["turn"]["status"] == "completed")
            {
                // runner.take_stream_chunks() has already taken this poll's
                // snapshot. New bytes stay in its pipe for the real final drain.
                // Never use this full-write barrier for the 160KiB fixture:
                // blocking the reader while that payload fills the pipe deadlocks.
                fs::write(fixture.root.join("closing-tail-release"), b"original terminal observed").unwrap();
                eprintln!("Closing fixture {mode}: waiting for full tail emission under the existing fixture deadline");
                fixture.until(|| fs::read_to_string(fixture.root.join("tail-written"))
                    .ok().and_then(|value| value.parse::<usize>().ok()).filter(|count| *count > 0));
            }
            effects.push(effect);
            Ok(())
        },
        || Ok(vec![]),
        |_, _| {
            tool_calls += 1;
            Ok(serde_json::json!({}))
        },
        || Ok(None),
    )
    .unwrap();
    (fixture, outcome, effects, tool_calls)
}

#[test]
fn codex_final_drain_retains_more_than_one_poll_quota_before_normalization() {
    let (fixture, outcome, effects, tool_calls) = observe_fixture("tail-large");
    assert!(outcome.settled && outcome.completed, "{:?}", outcome.error);
    assert_eq!(tool_calls, 0);
    assert!(
        fs::read_to_string(fixture.root.join("tail-written"))
            .unwrap()
            .parse::<usize>()
            .unwrap()
            > 128 * 1024
    );
    let raw = effects.iter().position(|effect| matches!(effect,
        provider::Effect::ProtocolObservation { source_event_id: Some(id), .. } if id == "tail-message")).unwrap();
    let normalized = effects.iter().position(|effect| matches!(effect,
        provider::Effect::StreamMessage { id, text, complete: true } if id == "tail-message" && text.len() > 128 * 1024)).unwrap();
    assert!(raw < normalized);
    assert_eq!(
        effects
            .iter()
            .filter(|effect| matches!(effect,
        provider::Effect::StreamMessage { id, .. } if id == "tail-message"))
            .count(),
        1
    );
}

#[test]
fn forced_shutdown_retains_completed_facts_without_settling_the_original_turn() {
    let (_, outcome, effects, tool_calls) = observe_fixture("forced-after-completion");
    assert!(outcome.completed && outcome.submitted && outcome.launched);
    assert!(!outcome.settled);
    assert_eq!(tool_calls, 0);
    let error = outcome.error.as_deref().expect("shutdown evidence failure");
    assert!(error.contains("signal: 9"), "{error}");
    assert!(effects.iter().any(|effect| matches!(effect,
        provider::Effect::ProtocolObservation { value, .. }
            if value["method"] == "turn/completed"
                && value["params"]["turn"]["status"] == "completed")));
    assert_eq!(
        effects
            .iter()
            .filter(|effect| matches!(effect,
        provider::Effect::CommandCompleted { command, exit_code: Some(0), .. }
            if command == "fixture check"))
            .count(),
        1
    );
}

#[test]
fn nonzero_shutdown_retains_completed_facts_without_settling_the_original_turn() {
    let (_, outcome, effects, tool_calls) = observe_fixture("nonzero-after-completion");
    assert!(outcome.completed && outcome.submitted && outcome.launched);
    assert!(!outcome.settled);
    assert_eq!(tool_calls, 0);
    let error = outcome.error.as_deref().expect("shutdown evidence failure");
    assert!(error.contains("exit status: 7"), "{error}");
    assert!(effects.iter().any(|effect| matches!(effect,
        provider::Effect::ProtocolObservation { value, .. }
            if value["method"] == "turn/completed"
                && value["params"]["turn"]["status"] == "completed")));
    assert!(effects.iter().any(|effect| matches!(
        effect,
        provider::Effect::CommandCompleted {
            exit_code: Some(0),
            ..
        }
    )));
}

#[test]
fn expected_sigterm_preserves_independently_confirmed_turn_and_command_completion() {
    let (_, outcome, effects, tool_calls) = observe_fixture("term-after-completion");
    assert!(outcome.completed && outcome.settled, "{:?}", outcome.error);
    assert_eq!(tool_calls, 0);
    assert!(effects.iter().any(|effect| matches!(
        effect,
        provider::Effect::CommandCompleted {
            exit_code: Some(0),
            ..
        }
    )));
}

#[test]
fn codex_final_drain_completes_a_frame_split_across_transport_close() {
    let (_, outcome, effects, _) = observe_fixture("tail-split");
    assert!(outcome.settled && outcome.completed, "{:?}", outcome.error);
    assert!(effects.iter().any(|effect| matches!(effect,
        provider::Effect::StreamMessage { text, complete: true, .. } if text == "split final frame retained exactly")));
}

#[test]
fn codex_final_drain_never_dispatches_a_closing_tool_request() {
    for mode in [
        "tail-tool",
        "tail-tool-bootstrap-id",
        "hold-tool-after-terminal",
    ] {
        let (fixture, outcome, effects, tool_calls) = observe_fixture(mode);
        // Only synthetic fixture identities/status are logged, never raw frames.
        let tail_written = fs::read_to_string(fixture.root.join("tail-written"))
            .ok()
            .map(|value| value.chars().take(32).collect::<String>());
        let received_methods = effects
            .iter()
            .filter_map(|effect| match effect {
                provider::Effect::ProtocolObservation { value, .. } => value["method"]
                    .as_str()
                    .map(|method| method.chars().take(80).collect::<String>()),
                _ => None,
            })
            .take(32)
            .collect::<Vec<_>>();
        eprintln!("Closing fixture {mode}: completed={} stopped={} settled={} submitted={} launched={} tools={tool_calls} tail_written={tail_written:?} received_methods={received_methods:?} error={:?}",
            outcome.completed, outcome.stopped, outcome.settled, outcome.submitted, outcome.launched,
            outcome.error.as_ref().map(|error| error.chars().take(256).collect::<String>()));
        assert!(
            !outcome.settled,
            "{mode}: closing request must retain uncertainty"
        );
        assert_eq!(tool_calls, 0, "{mode}: closing request must not dispatch");
        assert!(
            outcome
                .error
                .as_deref()
                .unwrap()
                .contains("retained without dispatch"),
            "{mode}: original request rejection was not retained"
        );
        assert!(effects.iter().any(|effect| matches!(effect,
            provider::Effect::ProtocolObservation { value, .. }
            if value["method"] == "item/tool/call" && (value["id"] == "closing-tool" || value["id"] == 2))), "{mode}: original raw request missing");
        assert!(
            !effects.iter().any(|effect| matches!(
                effect,
                provider::Effect::Request(_) | provider::Effect::StreamMessage { .. }
            )),
            "{mode}: rejected request produced a normalized effect"
        );
        if mode != "hold-tool-after-terminal" {
            assert!(
                outcome
                    .error
                    .as_deref()
                    .unwrap()
                    .contains("Final provider evidence is incomplete"),
                "{mode}: omission was not disclosed"
            );
        }
    }
}

#[test]
fn codex_final_drain_errors_and_synthetic_status_keep_original_writer_fenced() {
    for mode in [
        "tail-wrong-turn",
        "tail-malformed",
        "tail-synthetic",
        "tail-error",
        "tail-missing-scope",
        "tail-turn-missing-thread",
        "tail-failed-turn",
        "tail-completed-after-failed",
        "hold-inline-error",
        "hold-tool-after-terminal",
    ] {
        let fixture = Fixture::held_with_provider_current(mode);
        let request = fixture.request("Retain original final evidence", None);
        let started = fixture
            .service
            .send(request.clone())
            .unwrap()
            .conversation
            .unwrap();
        let done = fixture.wait(&started.id);
        assert_eq!(done.turns[0].phase, Phase::Interrupted, "{mode}");
        let expected_error = match mode {
            "tail-wrong-turn" | "tail-missing-scope" | "tail-turn-missing-thread" => {
                "does not match the original conversation and turn"
            }
            "tail-malformed" => "incomplete progress frame",
            "tail-synthetic" => "command completion could not be confirmed",
            "tail-error" => "Final fixture error",
            "tail-failed-turn" | "tail-completed-after-failed" => {
                "changed the original turn's terminal outcome"
            }
            "hold-inline-error" => "Error after terminal in same chunk",
            "hold-tool-after-terminal" => "retained without dispatch",
            _ => unreachable!(),
        };
        assert!(
            done.turns[0]
                .error
                .as_deref()
                .is_some_and(|error| error.contains(expected_error)),
            "{mode}: expected {expected_error:?}, received {:?}",
            done.turns[0].error
        );
        if mode.starts_with("tail-") {
            assert!(
                fs::read_to_string(fixture.root.join("tail-written"))
                    .ok()
                    .and_then(|value| value.parse::<usize>().ok())
                    .is_some_and(|count| count > 0),
                "{mode}: fixture did not acknowledge complete tail emission"
            );
        }
        let original = fixture.service.send(request).unwrap().conversation.unwrap();
        assert_eq!(original.turns.len(), 1, "{mode}");
        assert!(
            fixture
                .service
                .send(fixture.request("No replacement writer", None))
                .unwrap()
                .error
                .is_some(),
            "{mode}"
        );
        assert_eq!(
            fs::read_to_string(fixture.root.join("calls")).unwrap(),
            "x",
            "{mode}"
        );
        if mode == "tail-synthetic" {
            assert!(done.turns[0]
                .events
                .iter()
                .any(|event| event.text.contains("command exit is unconfirmed")));
            assert!(!done.turns[0]
                .events
                .iter()
                .any(|event| event.text.contains("Observed command exit: -1")));
        }
    }
}

#[test]
fn codex_final_drain_retention_failure_cannot_publish_normalized_evidence() {
    let fixture = Fixture::held_with_provider_current("tail-large");
    let mut normalized = false;
    let outcome = provider::run_codex_with_settings(
        &fixture.service.tools,
        &fixture.root,
        "Fixture failed evidence retention",
        None,
        &ModelSettings::default(),
        &AtomicBool::new(false),
        |effect| {
            match effect {
                provider::Effect::ProtocolObservation {
                    source_event_id: Some(id),
                    ..
                } if id == "tail-message" => {
                    return Err("Fixture final retention unavailable".into())
                }
                provider::Effect::StreamMessage { id, .. } if id == "tail-message" => {
                    normalized = true
                }
                _ => {}
            }
            Ok(())
        },
        || Ok(vec![]),
        |_, _| panic!("Final evidence cannot invoke tools"),
        || Ok(None),
    )
    .unwrap();
    assert!(!outcome.settled);
    assert!(!normalized);
    assert_eq!(
        outcome.error.as_deref(),
        Some("Final provider evidence is incomplete. Fixture final retention unavailable")
    );
}

#[test]
fn codex_stop_window_never_dispatches_a_queued_helper_request() {
    for mode in ["hold-tool-on-stop", "hold-tool-with-ack"] {
        let fixture = Fixture::held_with_provider_current(mode);
        let stop = AtomicBool::new(false);
        let mut effects = Vec::new();
        let mut tool_calls = 0;
        let outcome = provider::run_codex_with_settings(
            &fixture.service.tools,
            &fixture.root,
            "Stop before queued helper dispatch",
            None,
            &ModelSettings::default(),
            &stop,
            |effect| {
                if matches!(effect, provider::Effect::Delivered(true)) {
                    stop.store(true, Ordering::Release);
                }
                effects.push(effect);
                Ok(())
            },
            || Ok(vec![]),
            |_, _| {
                tool_calls += 1;
                Ok(serde_json::json!({}))
            },
            || Ok(None),
        )
        .unwrap();
        assert!(outcome.stopped && !outcome.settled);
        assert_eq!(tool_calls, 0);
        assert!(outcome.error.as_deref().unwrap().contains("after Stop"));
        assert!(effects.iter().any(|effect| matches!(effect,
            provider::Effect::ProtocolObservation { value, .. } if value["id"] == "stopped-tool")));
        assert!(!effects
            .iter()
            .any(|effect| matches!(effect, provider::Effect::Request(_))));
        assert_eq!(fs::read_to_string(fixture.root.join("calls")).unwrap(), "x");
    }
}
