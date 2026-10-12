use super::*;

fn epoch() -> (Uuid, u64) {
    (Uuid::from_u128(123), 7)
}

fn request() -> PrepareRequest {
    PrepareRequest {
        project_id: Uuid::new_v4().to_string(),
        conversation_id: None,
        prompt: "Implement the selected change".into(),
        provider: ChatProvider::Codex,
        parallel_enabled: false,
        working_copy_id: Some("original".into()),
        selected_skill: None,
        recall: None,
        settings: None,
    }
}
fn submit(message: &PreparedMessage) -> SubmitRequest {
    SubmitRequest {
        intent_id: message.intent_id.clone(),
        input: message.input.clone(),
    }
}

#[test]
fn native_generated_requests_are_distinct_and_consumed_once() {
    let input = request();
    let first = input.clone().freeze().unwrap();
    let second = input.freeze().unwrap();
    assert_ne!(first.command_id, second.command_id);
    let mut registry = PreparedIntents::default();
    let prepared = registry.prepare(first, epoch(), Instant::now()).unwrap();
    assert!(registry
        .consume(&submit(&prepared), epoch(), Instant::now())
        .unwrap()
        .is_some());
    assert!(registry
        .consume(&submit(&prepared), epoch(), Instant::now())
        .unwrap()
        .is_none());
}

#[test]
fn renderer_cannot_supply_original_uuid_during_preparation() {
    let mut value = serde_json::to_value(request().freeze().unwrap()).unwrap();
    assert!(serde_json::from_value::<PrepareRequest>(value.clone()).is_err());
    value.as_object_mut().unwrap().remove("commandId");
    assert!(serde_json::from_value::<PrepareRequest>(value).is_ok());
}

#[test]
fn full_prompt_limit_survives_json_escaping_while_metadata_is_bounded() {
    let mut input = request();
    input.prompt = "\\".repeat(MAX_PROMPT);
    assert!(input.clone().freeze().is_ok());
    input.prompt.push('x');
    assert!(input.freeze().is_err());
    let mut input = request();
    input.working_copy_id = Some("x".repeat(8192));
    assert!(input.freeze().is_err());
}

#[test]
fn every_frozen_input_change_refuses_before_consuming_original() {
    for field in 0..10 {
        let mut registry = PreparedIntents::default();
        let prepared = registry
            .prepare(request().freeze().unwrap(), epoch(), Instant::now())
            .unwrap();
        let mut changed = submit(&prepared);
        match field {
            0 => changed.input.project_id = Uuid::new_v4().to_string(),
            1 => changed.input.conversation_id = Some(Uuid::new_v4().to_string()),
            2 => changed.input.command_id = Uuid::new_v4().to_string(),
            3 => changed.input.prompt.push_str(" changed"),
            4 => changed.input.provider = ChatProvider::Claude,
            5 => changed.input.parallel_enabled = true,
            6 => changed.input.working_copy_id = Some("other".into()),
            7 => changed.input.settings = Some(ModelSettings::default()),
            8 => changed.input.selected_skill = Some(serde_json::from_value(serde_json::json!({"namespace":"project","name":"Instructions","version":"1","bundleHash":"a".repeat(64)})).unwrap()),
            _ => changed.input.recall = Some(codeswitch_orchestrator::recall::RecallSelection { max_bytes:8192, items:vec![] }),
        }
        assert!(registry.consume(&changed, epoch(), Instant::now()).is_err());
        assert!(registry
            .consume(&submit(&prepared), epoch(), Instant::now())
            .unwrap()
            .is_some());
    }
}

#[test]
fn restart_unknown_or_expired_handles_never_produce_fresh_input() {
    let start = Instant::now();
    let mut registry = PreparedIntents::default();
    let prepared = registry
        .prepare(request().freeze().unwrap(), epoch(), start)
        .unwrap();
    let mut restarted = PreparedIntents::default();
    assert!(restarted
        .consume(&submit(&prepared), epoch(), start)
        .unwrap()
        .is_none());
    assert!(registry
        .consume(&submit(&prepared), epoch(), start + PREPARED_TTL)
        .unwrap()
        .is_none());
    assert!(registry
        .consume(&submit(&prepared), epoch(), start)
        .unwrap()
        .is_none());
}

#[test]
fn replaced_native_core_cannot_consume_an_old_live_handle() {
    for changed_epoch in [(Uuid::new_v4(), epoch().1), (epoch().0, epoch().1 + 1)] {
        let mut registry = PreparedIntents::default();
        let prepared = registry
            .prepare(request().freeze().unwrap(), epoch(), Instant::now())
            .unwrap();
        assert!(registry
            .consume(&submit(&prepared), changed_epoch, Instant::now())
            .unwrap()
            .is_none());
        assert!(registry
            .consume(&submit(&prepared), epoch(), Instant::now())
            .unwrap()
            .is_none());
    }
}

#[test]
fn capacity_and_expiry_only_discard_unsubmitted_authority() {
    let start = Instant::now();
    let mut registry = PreparedIntents::default();
    let first = registry
        .prepare(request().freeze().unwrap(), epoch(), start)
        .unwrap();
    for _ in 1..MAX_PREPARED {
        registry
            .prepare(request().freeze().unwrap(), epoch(), start)
            .unwrap();
    }
    assert!(registry
        .prepare(request().freeze().unwrap(), epoch(), start)
        .is_err());
    assert!(registry
        .consume(&submit(&first), epoch(), start)
        .unwrap()
        .is_some());
    registry
        .prepare(request().freeze().unwrap(), epoch(), start)
        .unwrap();
    registry
        .prepare(request().freeze().unwrap(), epoch(), start + PREPARED_TTL)
        .unwrap();
    assert_eq!(registry.entries.len(), 1);
    assert!(registry
        .consume(&submit(&first), epoch(), start + PREPARED_TTL)
        .unwrap()
        .is_none());
}

#[test]
fn concurrent_submissions_have_one_native_winner() {
    let mut registry = PreparedIntents::default();
    let prepared = registry
        .prepare(request().freeze().unwrap(), epoch(), Instant::now())
        .unwrap();
    let registry = Arc::new(Mutex::new(registry));
    let threads: Vec<_> = (0..16)
        .map(|_| {
            let registry = Arc::clone(&registry);
            let request = submit(&prepared);
            std::thread::spawn(move || {
                usize::from(
                    registry
                        .lock()
                        .unwrap()
                        .consume(&request, epoch(), Instant::now())
                        .unwrap()
                        .is_some(),
                )
            })
        })
        .collect();
    assert_eq!(
        threads
            .into_iter()
            .map(|t| t.join().unwrap())
            .sum::<usize>(),
        1
    );
}
