//! Genuine local process reads and original Send custody; fixture runtime
//! qualification is synthetic. These tests create no provider or network call.
use super::*;
fn input_sent() -> Fixture {
    input_sent_with_fault("none")
}
fn input_sent_with_fault(fault: &str) -> Fixture {
    let mut f = Fixture::new(ChargeExposure::SubscriptionOnly, fault);
    f.ready();
    assert_eq!(f.admit().unwrap(), OrdinaryStartupProgress::InputHeld);
    let deadline = Instant::now() + Duration::from_secs(3);
    while f.write().unwrap() != OrdinaryStartupProgress::InputSent {
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    f
}
fn capture(f: &mut Fixture) -> NativeOrdinaryOutputBatch {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(batch) = f
            .service
            .capture_ordinary_history_startup_output(&f.session, &mut f.owner)
            .unwrap()
        {
            return batch;
        }
        assert!(
            Instant::now() < deadline,
            "original local output did not arrive"
        );
        thread::sleep(Duration::from_millis(1));
    }
}
#[test]
fn actual_consumed_batch_survives_lost_ack_and_raw_reader_cannot_poll_past_it() {
    let mut f = input_sent();
    let first = capture(&mut f);
    assert_eq!(first.original(), f.owner.identity());
    assert_eq!(first.sequence(), 1);
    assert!(!first.output().chunks.is_empty());
    let original = first.output() as *const OrdinaryStartupOutput;
    let bytes: Vec<_> = first
        .output()
        .chunks
        .iter()
        .flat_map(|chunk| chunk.bytes.iter().copied())
        .collect();
    assert!(!bytes.is_empty());
    assert!(first.retained_bytes() >= bytes.len());
    assert!(f
        .service
        .ordinary_history_startup_output(&f.session, &mut f.owner)
        .is_err());
    drop(first); // Simulated lost outward acknowledgment; native Send retains it.
    let recovered = capture(&mut f);
    assert_eq!(recovered.output() as *const OrdinaryStartupOutput, original);
    assert_eq!(recovered.sequence(), 1);
    assert_eq!(
        recovered
            .output()
            .chunks
            .iter()
            .flat_map(|chunk| chunk.bytes.iter().copied())
            .collect::<Vec<_>>(),
        bytes
    );
    f.assert_held();
}
#[test]
fn only_the_same_live_batch_can_prepare_original_bookkeeping() {
    let mut f = input_sent();
    let batch = capture(&mut f);
    let foreign = input_sent();
    assert!(foreign
        .service
        .prepare_ordinary_history_output_observation(
            &foreign.session,
            &foreign.owner,
            &batch,
            OrdinarySendBookkeeping::None
        )
        .is_err());
    f.service
        .prepare_ordinary_history_output_observation(
            &f.session,
            &f.owner,
            &batch,
            OrdinarySendBookkeeping::None,
        )
        .unwrap();
    f.owner.cancellation_control().request_stop();
    f.service
        .stop_ordinary_history_startup(&mut f.owner)
        .unwrap();
    let repeated = capture(&mut f);
    assert!(std::ptr::eq(repeated.output(), batch.output()));
    // A native Stop does not turn consumed bytes into a new batch or a writer release.
    assert_eq!(repeated.sequence(), 1);
    f.assert_held();
}

fn seed_original_evidence(f: &Fixture) -> crate::chat_evidence::AppendChatEvidence {
    use crate::chat_evidence::*;
    let original = f.owner.identity();
    let request = AppendChatEvidence {
        command_id: Uuid::new_v4(),
        expected_revision: 0,
        identity: ChatEvidenceIdentity {
            project_id: original.project_id,
            conversation_id: original.conversation_id,
            turn_id: original.turn_id,
            originating_request_id: original.request_id,
            run_id: None,
            provider: Provider::Codex,
            native_session_id: None,
            account_binding: None,
            runtime_version: None,
            runtime_fingerprint: None,
            requested_model: None,
            effective_model: None,
            requested_effort: None,
            effective_effort: None,
            admission_id: None,
        },
        observations: vec![ChatObservationInput {
            event_id: Uuid::new_v4(),
            source_event_id: None,
            data: ChatEvidenceData::UserMessage {
                text: "Native output fixture original user input".into(),
            },
            normalized_pre_redacted: false,
            raw: RawChatEvidenceInput::Unavailable {
                reason: "User input has no provider raw event".into(),
            },
        }],
    };
    f.service
        .append_chat_evidence(&f.session, &f.owner.append.blobs, &request)
        .unwrap();
    request
}
fn prepare_evidence(f: &mut Fixture) {
    for _ in 0..2000 {
        match f
            .service
            .advance_ordinary_history_output_evidence(&f.session, &mut f.owner)
            .unwrap()
        {
            NativeOrdinaryOutputEvidenceProgress::Inspecting => {}
            NativeOrdinaryOutputEvidenceProgress::Prepared => return,
            NativeOrdinaryOutputEvidenceProgress::Published => panic!("fixture has not published"),
        }
    }
    panic!("bounded original evidence inspection did not finish")
}
#[test]
fn genuine_native_batch_publishes_format_two_and_lost_ack_never_releases_or_recreates_it() {
    use crate::chat_evidence::*;
    let mut f = input_sent();
    seed_original_evidence(&f);
    let batch = capture(&mut f);
    prepare_evidence(&mut f);
    let request = f
        .owner
        .startup
        .as_ref()
        .unwrap()
        .output_evidence
        .as_ref()
        .unwrap()
        .request
        .as_ref()
        .unwrap()
        .clone();
    // Even this exact native payload has no accepting public/provider append route.
    assert!(f
        .service
        .append_chat_evidence(&f.session, &f.owner.append.blobs, &request)
        .is_err());
    let blobs = Arc::clone(&f.owner.append.blobs);
    let receipt = f
        .service
        .publish_ordinary_history_output_evidence(&f.session, &blobs, &mut f.owner)
        .unwrap();
    assert!(!receipt.duplicate);
    assert_eq!(receipt.revision, 2);
    // Lose both the outward receipt and native in-memory ACK. Only the original
    // persisted receipt can be recovered; the request itself remains retained.
    f.owner
        .startup
        .as_mut()
        .unwrap()
        .output_evidence
        .as_mut()
        .unwrap()
        .receipt = None;
    let recovered = f
        .service
        .publish_ordinary_history_output_evidence(&f.session, &blobs, &mut f.owner)
        .unwrap();
    assert!(recovered.duplicate);
    assert_eq!(receipt.command_id, recovered.command_id);
    assert_eq!(receipt.request_digest, recovered.request_digest);
    let original = f.owner.identity();
    let page = f
        .service
        .read_chat_evidence(
            &f.session,
            original.project_id,
            original.conversation_id,
            None,
            None,
            16,
        )
        .unwrap();
    assert_eq!(page.batches.len(), 2);
    let event = &page.batches[1].events[0];
    assert_eq!(event.format, 2);
    assert!(matches!(event.raw, RawChatEvidence::Omitted { .. }));
    let ChatEvidenceData::NativeTransportBatch { observation } = &event.data else {
        panic!()
    };
    assert_eq!(
        observation,
        &NativeTransportObservation::capture(&batch).unwrap()
    );
    assert!(!observation.exit_observed);
    assert_eq!(observation.exit_code, None);
    assert!(std::ptr::eq(capture(&mut f).output(), batch.output()));
    assert!(f
        .service
        .ordinary_history_startup_output(&f.session, &mut f.owner)
        .is_err());
    f.assert_held();
}
#[test]
fn selected_head_change_does_not_rebase_retained_native_original() {
    let mut f = input_sent();
    let mut source = seed_original_evidence(&f);
    let batch = capture(&mut f);
    prepare_evidence(&mut f);
    let retained = f
        .owner
        .startup
        .as_ref()
        .unwrap()
        .output_evidence
        .as_ref()
        .unwrap()
        .request
        .as_ref()
        .unwrap()
        .command_id;
    source.command_id = Uuid::new_v4();
    source.expected_revision = 1;
    source.observations[0].event_id = Uuid::new_v4();
    f.service
        .append_chat_evidence(&f.session, &f.owner.append.blobs, &source)
        .unwrap();
    let blobs = Arc::clone(&f.owner.append.blobs);
    assert!(f
        .service
        .publish_ordinary_history_output_evidence(&f.session, &blobs, &mut f.owner)
        .is_err());
    assert_eq!(
        f.owner
            .startup
            .as_ref()
            .unwrap()
            .output_evidence
            .as_ref()
            .unwrap()
            .request
            .as_ref()
            .unwrap()
            .command_id,
        retained
    );
    let id = f.owner.identity();
    assert!(f
        .service
        .chat_evidence_receipt(&f.session, id.project_id, id.conversation_id, retained)
        .unwrap()
        .is_none());
    assert!(std::ptr::eq(capture(&mut f).output(), batch.output()));
    f.assert_held();
}
#[test]
fn absent_original_evidence_never_initializes_from_consumed_output() {
    let mut f = input_sent();
    let batch = capture(&mut f);
    assert!(f
        .service
        .advance_ordinary_history_output_evidence(&f.session, &mut f.owner)
        .is_err());
    assert!(f.owner.startup.as_ref().unwrap().output_evidence.is_none());
    assert!(std::ptr::eq(capture(&mut f).output(), batch.output()));
    f.assert_held();
}

#[test]
fn genuine_output_parser_source_binds_original_written_frame_and_exact_working_copy() {
    let mut f = input_sent();
    let batch = capture(&mut f);
    assert!(f
        .service
        .ordinary_history_output_source(&f.session, &f.owner, &batch)
        .is_err());
    seed_original_evidence(&f);
    prepare_evidence(&mut f);
    let blobs = Arc::clone(&f.owner.append.blobs);
    f.service
        .publish_ordinary_history_output_evidence(&f.session, &blobs, &mut f.owner)
        .unwrap();
    let actual = f
        .service
        .ordinary_history_output_source(&f.session, &f.owner, &batch)
        .unwrap()
        .unwrap();
    assert_eq!(actual.0, f.owner.run.as_ref().unwrap().run_id);
    assert_eq!(
        actual.1,
        f.owner
            .startup
            .as_ref()
            .unwrap()
            .initial_frame
            .as_ref()
            .unwrap()
            .native_session()
    );
    assert_eq!(actual.2, f.owner.original.root);
    let foreign = input_sent();
    assert!(foreign
        .service
        .ordinary_history_output_source(&foreign.session, &foreign.owner, &batch)
        .is_err());
    let old_core = f.owner.append.core;
    f.owner.append.core.1 += 1;
    assert!(f
        .service
        .ordinary_history_output_source(&f.session, &f.owner, &batch)
        .is_err());
    f.owner.append.core = old_core;
    assert_eq!(
        f.service
            .ordinary_history_output_source(&f.session, &f.owner, &batch)
            .unwrap()
            .unwrap(),
        actual
    );
    f.assert_held();
}

#[test]
fn stopped_input_held_output_cannot_create_a_provider_turn_binding() {
    let mut f = Fixture::new(ChargeExposure::SubscriptionOnly, "none");
    f.ready();
    assert_eq!(f.admit().unwrap(), OrdinaryStartupProgress::InputHeld);
    f.owner.cancellation_control().request_stop();
    f.service
        .stop_ordinary_history_startup(&mut f.owner)
        .unwrap();
    let batch = capture(&mut f);
    assert!(f
        .service
        .ordinary_history_output_source(&f.session, &f.owner, &batch)
        .unwrap()
        .is_none());
    f.assert_held();
}

#[test]
fn read_only_receipt_observations_require_original_archive_delivery_and_native_completion() {
    let mut f = input_sent();
    let batch = capture(&mut f);
    let mut evidence = seed_original_evidence(&f);
    evidence.command_id = Uuid::new_v4();
    evidence.observations[0].event_id = Uuid::new_v4();
    evidence.identity.run_id = f.owner.run.as_ref().map(|run| run.run_id);
    let update = f
        .service
        .prepare_ordinary_history_update(
            &f.session,
            &f.owner.append.blobs,
            f.owner.identity().project_id,
            f.owner.identity().request_id,
            |source| {
                let mut header = source.conversation.record.clone();
                header.catalog.updated_at += 1;
                Ok(OrdinaryHistoryUpdateContent {
                    conversation_body: source.conversation.body.clone(),
                    turn_body: None,
                    changes: vec![ArchiveRecordChange::Conversation {
                        expected_revision: source.conversation.revision,
                        record: header,
                    }],
                })
            },
        )
        .unwrap();
    let mut observation = f
        .service
        .prepare_ordinary_history_output_observation(
            &f.session,
            &f.owner,
            &batch,
            OrdinarySendBookkeeping::None,
        )
        .unwrap();
    let authenticate = |request: &crate::chat_evidence::AppendChatEvidence,
                        observation: &NativeOrdinarySendObservation| {
        f.service.observe_ordinary_history_output_receipts(
            &f.session,
            &f.owner,
            &batch,
            &update,
            request,
            observation,
        )
    };
    assert!(authenticate(&evidence, &observation).is_err());
    f.service
        .publish_ordinary_history_update(&f.session, &f.owner.append.blobs, &update)
        .unwrap();
    f.service
        .stage_chat_evidence(&f.session, &evidence)
        .unwrap();
    assert!(authenticate(&evidence, &observation).is_err());
    f.service
        .publish_ordinary_history_send_observation(&f.session, &f.owner, &mut observation)
        .unwrap();
    // A recoverable pending outbox descriptor is insufficient for this join.
    assert!(authenticate(&evidence, &observation).is_err());
    f.service
        .flush_chat_evidence(&f.session, &f.owner.append.blobs, evidence.command_id)
        .unwrap();
    let commands = || {
        let c = rusqlite::Connection::open(f._dir.path().join("projects.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", "8b".repeat(32)))
            .unwrap();
        c.query_row("SELECT count(*) FROM commands", [], |row| {
            row.get::<_, u64>(0)
        })
        .unwrap()
    };
    let before = commands();
    for _ in 0..3 {
        authenticate(&evidence, &observation).unwrap();
    }
    let mut changed = evidence.clone();
    changed.observations[0].source_event_id = Some("different original".into());
    assert!(authenticate(&changed, &observation).is_err());
    let foreign = input_sent();
    assert!(foreign
        .service
        .observe_ordinary_history_output_receipts(
            &foreign.session,
            &foreign.owner,
            &batch,
            &update,
            &evidence,
            &observation,
        )
        .is_err());
    assert_eq!(commands(), before);
    assert!(f
        .service
        .ordinary_history_startup_output(&f.session, &mut f.owner)
        .is_err());
    let retained = capture(&mut f);
    assert!(std::ptr::eq(retained.output(), batch.output()));
    f.assert_held();
}

fn protocol_source_child(
    f: &Fixture,
    batch: &NativeOrdinaryOutputBatch,
    ordinal: usize,
) -> (
    PreparedOrdinaryHistoryUpdate,
    crate::chat_evidence::AppendChatEvidence,
    NativeOrdinarySendObservation,
    NativeOrdinaryOutputChildSource,
) {
    use crate::chat_evidence::*;
    use codeswitch_providers::{runner::ProcessStream, JsonLineDecoder};
    let mut decoder = JsonLineDecoder::default();
    let mut frames = vec![];
    for chunk in &batch.output().chunks {
        if chunk.stream == ProcessStream::Stdout {
            frames.extend(decoder.push(&chunk.bytes).unwrap());
        }
    }
    let bytes = &frames[ordinal - 1];
    let value: serde_json::Value = serde_json::from_slice(bytes).unwrap();
    let mut hash = Sha256::new();
    hash.update(b"CodeSwitchOS/original-output-child/v1\0");
    hash.update(serde_json::to_vec(batch.original()).unwrap());
    hash.update(batch.sequence().to_be_bytes());
    hash.update((ordinal as u64).to_be_bytes());
    hash.update(0u64.to_be_bytes());
    hash.update(bytes);
    let hash = hash.finalize();
    let mut id = [0; 16];
    id.copy_from_slice(&hash[..16]);
    id[6] = (id[6] & 15) | 0x80;
    id[8] = (id[8] & 63) | 0x80;
    let command = Uuid::from_bytes(id);
    let hash = Sha256::digest(
        format!("codeswitch-chat-evidence-v1:retained-native-output-child:{command}").as_bytes(),
    );
    let mut id = [0; 16];
    id.copy_from_slice(&hash[..16]);
    let original = f.owner.identity();
    let request = AppendChatEvidence {
        command_id: command,
        expected_revision: 0,
        identity: ChatEvidenceIdentity {
            project_id: original.project_id,
            conversation_id: original.conversation_id,
            turn_id: original.turn_id,
            originating_request_id: original.request_id,
            run_id: f.owner.run.as_ref().map(|run| run.run_id),
            provider: Provider::Codex,
            native_session_id: Some("native-fixture-thread".into()),
            account_binding: None,
            runtime_version: None,
            runtime_fingerprint: None,
            requested_model: None,
            effective_model: None,
            requested_effort: None,
            effective_effort: None,
            admission_id: None,
        },
        observations: vec![ChatObservationInput {
            event_id: Uuid::from_bytes(id),
            source_event_id: Some(command.to_string()),
            normalized_pre_redacted: false,
            data: ChatEvidenceData::ProviderObservation {
                name: "providerProtocol".into(),
                summary: value
                    .get("method")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("response")
                    .into(),
            },
            raw: RawChatEvidenceInput::Captured {
                value,
                pre_redacted: false,
            },
        }],
    };
    let update = f
        .service
        .prepare_ordinary_history_update(
            &f.session,
            &f.owner.append.blobs,
            original.project_id,
            original.request_id,
            |source| {
                let mut record = source.conversation.record.clone();
                record.catalog.updated_at += 1;
                Ok(OrdinaryHistoryUpdateContent {
                    conversation_body: source.conversation.body.clone(),
                    turn_body: None,
                    changes: vec![ArchiveRecordChange::Conversation {
                        expected_revision: source.conversation.revision,
                        record,
                    }],
                })
            },
        )
        .unwrap();
    let observation = f
        .service
        .prepare_ordinary_history_output_observation(
            &f.session,
            &f.owner,
            batch,
            OrdinarySendBookkeeping::None,
        )
        .unwrap();
    let source = f
        .service
        .prepare_ordinary_history_output_child_source(
            &f.session,
            &f.owner,
            batch,
            &update,
            &request,
            &observation,
            ordinal as u64,
            0,
        )
        .unwrap();
    (update, request, observation, source)
}

#[test]
fn native_frame_source_freezes_exact_input_and_rejects_crossed_original_receipts_without_release() {
    let mut f = input_sent_with_fault("output-children");
    seed_original_evidence(&f);
    let batch = capture(&mut f);
    prepare_evidence(&mut f);
    f.service
        .publish_ordinary_history_output_evidence(
            &f.session,
            &f.owner.append.blobs.clone(),
            &mut f.owner,
        )
        .unwrap();
    let (a, request_a, mut observation_a, source_a) = protocol_source_child(&f, &batch, 1);
    assert!(f
        .service
        .observe_ordinary_history_output_child_source(
            &f.session,
            &f.owner,
            &source_a,
            &a,
            &request_a,
            &observation_a
        )
        .is_err());
    f.service
        .stage_chat_evidence(&f.session, &request_a)
        .unwrap();
    f.service
        .flush_chat_evidence(&f.session, &f.owner.append.blobs, request_a.command_id)
        .unwrap();
    f.service
        .publish_ordinary_history_update(&f.session, &f.owner.append.blobs, &a)
        .unwrap();
    f.service
        .publish_ordinary_history_send_observation(&f.session, &f.owner, &mut observation_a)
        .unwrap();
    let (b, request_b, mut observation_b, source_b) = protocol_source_child(&f, &batch, 2);
    let mut changed = request_b.clone();
    changed.observations[0].raw = crate::chat_evidence::RawChatEvidenceInput::Captured {
        value: json!({"different":"frame"}),
        pre_redacted: false,
    };
    assert!(f
        .service
        .prepare_ordinary_history_output_child_source(
            &f.session,
            &f.owner,
            &batch,
            &b,
            &changed,
            &observation_b,
            2,
            0
        )
        .is_err());
    assert!(f
        .service
        .prepare_ordinary_history_output_child_source(
            &f.session,
            &f.owner,
            &batch,
            &b,
            &request_b,
            &observation_b,
            1,
            0
        )
        .is_err());
    f.service
        .stage_chat_evidence(&f.session, &request_b)
        .unwrap();
    f.service
        .flush_chat_evidence(&f.session, &f.owner.append.blobs, request_b.command_id)
        .unwrap();
    f.service
        .publish_ordinary_history_update(&f.session, &f.owner.append.blobs, &b)
        .unwrap();
    f.service
        .publish_ordinary_history_send_observation(&f.session, &f.owner, &mut observation_b)
        .unwrap();
    let count = || {
        let c = rusqlite::Connection::open(f._dir.path().join("projects.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", "8b".repeat(32)))
            .unwrap();
        c.query_row("SELECT count(*) FROM commands", [], |r| r.get::<_, u64>(0))
            .unwrap()
    };
    let before = count();
    for _ in 0..2 {
        f.service
            .observe_ordinary_history_output_child_source(
                &f.session,
                &f.owner,
                &source_a,
                &a,
                &request_a,
                &observation_a,
            )
            .unwrap();
        f.service
            .observe_ordinary_history_output_child_source(
                &f.session,
                &f.owner,
                &source_b,
                &b,
                &request_b,
                &observation_b,
            )
            .unwrap();
    }
    assert!(f
        .service
        .observe_ordinary_history_output_child_source(
            &f.session,
            &f.owner,
            &source_a,
            &b,
            &request_a,
            &observation_a
        )
        .is_err());
    assert!(f
        .service
        .observe_ordinary_history_output_child_source(
            &f.session,
            &f.owner,
            &source_a,
            &a,
            &request_b,
            &observation_a
        )
        .is_err());
    assert!(f
        .service
        .observe_ordinary_history_output_child_source(
            &f.session,
            &f.owner,
            &source_a,
            &a,
            &request_a,
            &observation_b
        )
        .is_err());
    assert_eq!(count(), before);
    let retained = capture(&mut f);
    assert!(std::ptr::eq(retained.output(), batch.output()));
    f.assert_held();
}

fn fixed_fixture_codec(input: &OrdinaryOutputCodecInput<'_>) -> Result<OrdinaryOutputCodecBody> {
    use crate::chat_evidence::*;
    assert_eq!(input.effect_ordinal, 0);
    let id = &input.source.original.identity;
    let mut value: serde_json::Value =
        serde_json::from_slice(&input.source.conversation.body).unwrap();
    value["parsedOriginalFrame"] = input.frame.clone();
    let bytes = serde_json::to_vec(&value).unwrap();
    let mut record = input.source.conversation.record.clone();
    record.body = body_ref(&bytes);
    record.catalog.updated_at = input.observed_at;
    Ok(OrdinaryOutputCodecBody {
        content: OrdinaryHistoryUpdateContent {
            conversation_body: bytes,
            turn_body: None,
            changes: vec![ArchiveRecordChange::Conversation {
                expected_revision: input.source.conversation.revision,
                record,
            }],
        },
        evidence: AppendChatEvidence {
            command_id: input.source_id,
            expected_revision: 0,
            identity: ChatEvidenceIdentity {
                project_id: id.project_id,
                conversation_id: id.conversation_id,
                turn_id: id.turn_id,
                originating_request_id: id.request_id,
                run_id: Some(input.run),
                provider: Provider::Codex,
                native_session_id: Some(input.native_session.into()),
                account_binding: None,
                runtime_version: None,
                runtime_fingerprint: None,
                requested_model: None,
                effective_model: None,
                requested_effort: None,
                effective_effort: None,
                admission_id: None,
            },
            observations: vec![ChatObservationInput {
                event_id: input.event_id,
                source_event_id: Some(input.source_id.to_string()),
                normalized_pre_redacted: false,
                data: ChatEvidenceData::ProviderObservation {
                    name: "providerProtocol".into(),
                    summary: input
                        .frame
                        .get("method")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("response")
                        .into(),
                },
                raw: RawChatEvidenceInput::Captured {
                    value: input.frame.clone(),
                    pre_redacted: false,
                },
            }],
        },
        bookkeeping: OrdinarySendBookkeeping::None,
    })
}
fn crossed_fixture_codec(input: &OrdinaryOutputCodecInput<'_>) -> Result<OrdinaryOutputCodecBody> {
    let mut body = fixed_fixture_codec(input)?;
    body.evidence.observations[0].raw = crate::chat_evidence::RawChatEvidenceInput::Captured {
        value: json!({"method":"unrelated"}),
        pre_redacted: false,
    };
    Ok(body)
}
fn input_with_codec(codec: NativeOrdinaryOutputCodec) -> Fixture {
    let mut f = Fixture::with_provider_codec(
        ChargeExposure::SubscriptionOnly,
        "output-children",
        "Exact immutable fixture prompt",
        ProviderKind::Codex,
        Some(codec),
    );
    f.ready();
    assert_eq!(f.admit().unwrap(), OrdinaryStartupProgress::InputHeld);
    let deadline = Instant::now() + Duration::from_secs(3);
    while f.write().unwrap() != OrdinaryStartupProgress::InputSent {
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    f
}
#[test]
fn installed_codec_prepares_indivisible_original_child_and_crossed_frame_is_refused_without_writes()
{
    let mut f = input_with_codec(NativeOrdinaryOutputCodec::new(fixed_fixture_codec));
    let batch = capture_with_transport_receipt(&mut f);
    let before = codec_fixture_command_count(&f);
    let a = f
        .service
        .prepare_native_ordinary_output_child(&f.session, &f.owner, &batch, 1, 0)
        .unwrap();
    let b = f
        .service
        .prepare_native_ordinary_output_child(&f.session, &f.owner, &batch, 2, 0)
        .unwrap();
    assert_ne!(a.correlation(), b.correlation());
    assert_ne!(a.update().publication_id(), b.update().publication_id());
    assert_eq!(a.correlation().2, a.evidence().command_id);
    assert_eq!(b.correlation().2, b.evidence().command_id);
    assert!(a.retained_bytes() > a.update().retained_body_bytes());
    // Pending receipts cannot become completion merely by inspecting the tuple.
    assert!(f
        .service
        .observe_native_ordinary_output_child(&f.session, &f.owner, &a)
        .is_err());
    assert!(f
        .service
        .observe_native_ordinary_output_child(&f.session, &f.owner, &b)
        .is_err());
    assert_eq!(codec_fixture_command_count(&f), before);
    let retained = capture(&mut f);
    assert!(std::ptr::eq(retained.output(), batch.output()));
    f.assert_held();
    let mut absent = input_sent_with_fault("output-children");
    let absent_batch = capture_with_transport_receipt(&mut absent);
    assert!(absent
        .service
        .prepare_native_ordinary_output_child(&absent.session, &absent.owner, &absent_batch, 1, 0)
        .is_err());
    absent.assert_held();
    let mut crossed = input_with_codec(NativeOrdinaryOutputCodec::new(crossed_fixture_codec));
    let crossed_batch = capture_with_transport_receipt(&mut crossed);
    let before = codec_fixture_command_count(&crossed);
    assert!(crossed
        .service
        .prepare_native_ordinary_output_child(
            &crossed.session,
            &crossed.owner,
            &crossed_batch,
            1,
            0
        )
        .is_err());
    assert_eq!(codec_fixture_command_count(&crossed), before);
    crossed.assert_held();
}

fn codec_fixture_database(f: &Fixture) -> rusqlite::Connection {
    let c = rusqlite::Connection::open(f._dir.path().join("projects.db")).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "8b".repeat(32)))
        .unwrap();
    c
}
fn codec_fixture_command_count(f: &Fixture) -> u64 {
    let c = codec_fixture_database(f);
    c.query_row("SELECT count(*) FROM commands", [], |r| r.get::<_, u64>(0))
        .unwrap()
}

fn capture_with_transport_receipt(f: &mut Fixture) -> NativeOrdinaryOutputBatch {
    seed_original_evidence(f);
    let batch = capture(f);
    prepare_evidence(f);
    let blobs = Arc::clone(&f.owner.append.blobs);
    f.service
        .publish_ordinary_history_output_evidence(&f.session, &blobs, &mut f.owner)
        .unwrap();
    batch
}

#[test]
fn exact_sealed_child_publication_recovers_original_receipts_without_releasing_raw_batch() {
    let mut f = input_with_codec(NativeOrdinaryOutputCodec::new(fixed_fixture_codec));
    let batch = capture_with_transport_receipt(&mut f);
    let mut child = f
        .service
        .prepare_native_ordinary_output_child(&f.session, &f.owner, &batch, 1, 0)
        .unwrap();
    // Retain the real local evidence writes while losing their outward replies.
    // The child still starts at StageEvidence and must recover these originals.
    f.service
        .stage_chat_evidence(&f.session, child.evidence())
        .unwrap();
    f.service
        .flush_chat_evidence(
            &f.session,
            &f.owner.append.blobs,
            child.evidence().command_id,
        )
        .unwrap();
    let before = codec_fixture_command_count(&f);
    for _ in 0..2 {
        assert!(!f
            .service
            .advance_native_ordinary_output_child_publication(&f.session, &f.owner, &mut child,)
            .unwrap());
    }
    assert_eq!(codec_fixture_command_count(&f), before);
    f.service
        .publish_ordinary_history_update(&f.session, &f.owner.append.blobs, child.update())
        .unwrap();
    let before = codec_fixture_command_count(&f);
    assert!(!f
        .service
        .advance_native_ordinary_output_child_publication(&f.session, &f.owner, &mut child,)
        .unwrap());
    assert_eq!(codec_fixture_command_count(&f), before);
    // Archive receipt alone cannot satisfy pending native bookkeeping.
    assert!(f
        .service
        .observe_native_ordinary_output_child(&f.session, &f.owner, &child,)
        .is_err());
    assert!(!f
        .service
        .advance_native_ordinary_output_child_publication(&f.session, &f.owner, &mut child,)
        .unwrap());
    assert!(f
        .service
        .advance_native_ordinary_output_child_publication(&f.session, &f.owner, &mut child,)
        .unwrap());
    let before = codec_fixture_command_count(&f);
    // Lost final outward ACK is a read of the original tuple, not another write.
    for _ in 0..3 {
        assert!(f
            .service
            .advance_native_ordinary_output_child_publication(&f.session, &f.owner, &mut child,)
            .unwrap());
    }
    assert_eq!(codec_fixture_command_count(&f), before);
    let retained = capture(&mut f);
    assert!(std::ptr::eq(retained.output(), batch.output()));
    assert!(f
        .service
        .ordinary_history_startup_output(&f.session, &mut f.owner)
        .is_err());
    f.assert_held();
}

#[test]
fn sealed_child_publication_refuses_foreign_owner_and_cold_service_without_writes() {
    let mut f = input_with_codec(NativeOrdinaryOutputCodec::new(fixed_fixture_codec));
    let batch = capture_with_transport_receipt(&mut f);
    let mut child = f
        .service
        .prepare_native_ordinary_output_child(&f.session, &f.owner, &batch, 1, 0)
        .unwrap();
    let foreign = input_sent();
    let before = codec_fixture_command_count(&f);
    assert!(f
        .service
        .advance_native_ordinary_output_child_publication(&f.session, &foreign.owner, &mut child,)
        .is_err());
    assert!(foreign
        .service
        .advance_native_ordinary_output_child_publication(
            &foreign.session,
            &foreign.owner,
            &mut child,
        )
        .is_err());
    let cold = CoordinatorService::new(
        codeswitch_storage::Store::open(f._dir.path().join("projects.db"), &[0x8b; 32]).unwrap(),
    )
    .with_ordinary_output_codec(NativeOrdinaryOutputCodec::new(fixed_fixture_codec))
    .unwrap();
    assert!(cold
        .advance_native_ordinary_output_child_publication(&f.session, &f.owner, &mut child,)
        .is_err());
    assert_eq!(codec_fixture_command_count(&f), before);
    let retained = capture(&mut f);
    assert!(std::ptr::eq(retained.output(), batch.output()));
    f.assert_held();
}

#[test]
fn output_inspection_authenticates_selected_children_and_reports_missing_receipts_without_release()
{
    let mut f = input_with_codec(NativeOrdinaryOutputCodec::new(fixed_fixture_codec));
    let batch = capture_with_transport_receipt(&mut f);
    let before = codec_fixture_command_count(&f);
    let initial = f
        .service
        .inspect_native_ordinary_output_batch(&f.session, &f.owner, &batch, &[])
        .unwrap();
    assert_eq!(initial.examined_frames, 2);
    assert_eq!(initial.expected_children, 3);
    assert_eq!(initial.authenticated_children, 0);
    assert_eq!(initial.unverified_children, 3);
    assert_eq!(initial.partial_stdout_bytes, Some(0));
    assert_eq!(initial.unresolved_frame, None);
    assert_eq!(codec_fixture_command_count(&f), before);
    let mut child = f
        .service
        .prepare_native_ordinary_output_child(&f.session, &f.owner, &batch, 1, 0)
        .unwrap();
    assert!(f
        .service
        .inspect_native_ordinary_output_batch(&f.session, &f.owner, &batch, &[&child],)
        .is_err());
    for step in 0..5 {
        assert_eq!(
            f.service
                .advance_native_ordinary_output_child_publication(&f.session, &f.owner, &mut child,)
                .unwrap(),
            step == 4
        );
    }
    let before = codec_fixture_command_count(&f);
    // The selected child's provider evidence advanced the same conversation
    // head. Inspection must authenticate the earlier native original without
    // requiring that immutable receipt to own today's mutable head.
    let transport = f
        .owner
        .startup
        .as_ref()
        .unwrap()
        .output_evidence
        .as_ref()
        .unwrap();
    let transport_request = transport.request.as_ref().unwrap();
    let transport_receipt = transport.receipt.as_ref().unwrap();
    let current = f
        .service
        .store
        .load_projection(&crate::chat_evidence::head_key(
            transport_request.identity.conversation_id,
        ))
        .unwrap()
        .unwrap();
    assert!(current.revision > transport_receipt.revision);
    let report = f
        .service
        .inspect_native_ordinary_output_batch(&f.session, &f.owner, &batch, &[&child])
        .unwrap();
    assert_eq!(report.authenticated_children, 1);
    assert_eq!(report.unverified_children, 2);
    assert_eq!(report.expected_children, initial.expected_children);
    assert!(f
        .service
        .inspect_native_ordinary_output_batch(&f.session, &f.owner, &batch, &[&child, &child],)
        .is_err());
    let foreign = input_sent();
    assert!(f
        .service
        .inspect_native_ordinary_output_batch(&f.session, &foreign.owner, &batch, &[&child],)
        .is_err());
    for _ in 0..2 {
        assert_eq!(
            f.service
                .inspect_native_ordinary_output_batch(&f.session, &f.owner, &batch, &[&child],)
                .unwrap(),
            report
        );
    }
    assert_eq!(codec_fixture_command_count(&f), before);
    let retained = capture(&mut f);
    assert!(std::ptr::eq(retained.output(), batch.output()));
    assert!(f
        .service
        .ordinary_history_startup_output(&f.session, &mut f.owner)
        .is_err());
    f.assert_held();

    let native = f
        .owner
        .startup
        .as_ref()
        .unwrap()
        .output_evidence
        .as_ref()
        .unwrap()
        .request
        .as_ref()
        .unwrap()
        .command_id;
    let db = codec_fixture_database(&f);
    db.pragma_update(None, "foreign_keys", false).unwrap();
    assert_eq!(
        db.execute(
            "DELETE FROM commands WHERE command_id=?1",
            [crate::chat_evidence::command_key(native)]
        )
        .unwrap(),
        1
    );
    drop(db);
    let before = codec_fixture_command_count(&f);
    // Cached transport identifiers remain present in the older source accessor;
    // inspection requires the actual protected original transport record.
    assert!(f
        .service
        .ordinary_history_output_source(&f.session, &f.owner, &batch)
        .unwrap()
        .is_some());
    assert!(f
        .service
        .inspect_native_ordinary_output_batch(&f.session, &f.owner, &batch, &[&child])
        .is_err());
    assert_eq!(codec_fixture_command_count(&f), before);
    let retained = capture(&mut f);
    assert!(std::ptr::eq(retained.output(), batch.output()));
    f.assert_held();
}
