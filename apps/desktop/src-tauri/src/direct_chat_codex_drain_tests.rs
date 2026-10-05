use super::*;

fn observe_fixture(mode: &str) -> (Fixture, provider::Outcome, Vec<provider::Effect>, usize) {
    let fixture = Fixture::held(mode);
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
        let (_, outcome, effects, tool_calls) = observe_fixture(mode);
        assert!(!outcome.settled);
        assert_eq!(tool_calls, 0);
        assert!(outcome
            .error
            .as_deref()
            .unwrap()
            .contains("retained without dispatch"));
        assert!(effects.iter().any(|effect| matches!(effect,
            provider::Effect::ProtocolObservation { value, .. }
            if value["method"] == "item/tool/call" && (value["id"] == "closing-tool" || value["id"] == 2))));
        assert!(!effects.iter().any(|effect| matches!(
            effect,
            provider::Effect::Request(_) | provider::Effect::StreamMessage { .. }
        )));
        if mode != "hold-tool-after-terminal" {
            assert!(outcome
                .error
                .as_deref()
                .unwrap()
                .contains("Final provider evidence is incomplete"));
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
        let fixture = Fixture::held(mode);
        let request = fixture.request("Retain original final evidence", None);
        let started = fixture
            .service
            .send(request.clone())
            .unwrap()
            .conversation
            .unwrap();
        let done = fixture.wait(&started.id);
        assert_eq!(done.turns[0].phase, Phase::Interrupted, "{mode}");
        assert!(done.turns[0].error.is_some(), "{mode}");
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
    let fixture = Fixture::held("tail-large");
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
        let fixture = Fixture::held(mode);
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
