use super::*;
use crate::chat_evidence::*;
use crate::file_operations::{
    evidence::FileEvidenceSearchRequest, FileEntryChange, FileEntryOperation, FileEntryOutcome,
    FileEntryPhase, FileEntryRequest,
};
use crate::native_process_evidence::*;
use crate::native_process_evidence_query::*;

fn draft(f: &Fixture, pins: Vec<LearningNativePin>) -> LearningDraft {
    LearningDraft {
        scope: f.scope(),
        proposal_id: Uuid::new_v4(),
        expected_version: 0,
        previous: None,
        title: "Original native observations".into(),
        rationale: "Retain selected observations for explicit evaluation.".into(),
        confidence_basis_points: 2000,
        risk: LearningRisk::Low,
        content: LearningContent::MemoryAdd {
            text: "Check the recorded evidence before choosing a procedure.".into(),
        },
        evidence: pins
            .into_iter()
            .map(|pin| LearningEvidenceRequest::NativeObservation { pin })
            .collect(),
    }
}
fn chat(f: &Fixture, text: &str) -> (LearningNativePin, u64) {
    let request = AppendChatEvidence {
        command_id: Uuid::new_v4(),
        expected_revision: 0,
        identity: ChatEvidenceIdentity {
            project_id: f.project,
            conversation_id: Uuid::new_v4(),
            turn_id: Uuid::new_v4(),
            originating_request_id: Uuid::new_v4(),
            run_id: None,
            provider: crate::Provider::Codex,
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
            data: ChatEvidenceData::AssistantMessage {
                text: text.into(),
                complete: true,
            },
            normalized_pre_redacted: false,
            raw: RawChatEvidenceInput::Unavailable {
                reason: "Fixture has no provider frame".into(),
            },
        }],
    };
    f.service
        .append_chat_evidence(&f.session, &f.blobs, &request)
        .unwrap();
    let pin = LearningNativePin::OrdinaryChat {
        conversation_id: request.identity.conversation_id,
        command_id: request.command_id,
        event_id: request.observations[0].event_id,
    };
    let sequence = crate::chat_evidence_query::exact_event(
        &f.service,
        f.project,
        request.identity.conversation_id,
        request.command_id,
        request.observations[0].event_id,
    )
    .unwrap()
    .0;
    (pin, sequence)
}
fn file(f: &Fixture) -> LearningNativePin {
    let binding = f
        .service
        .resolve_working_copy(&f.session, f.project, "original")
        .unwrap()
        .binding;
    let request = FileEntryRequest {
        project_id: f.project,
        original_project_revision: f.scope().expected_project_revision,
        requested_binding: Some(binding),
        command_id: Uuid::new_v4(),
        operation: FileEntryOperation::CreateFile {
            path: "learning-evidence.txt".into(),
        },
    };
    f.service
        .perform_file_entry(&f.session, &request, |root| {
            std::fs::write(root.join("learning-evidence.txt"), "original fixture").unwrap();
            FileEntryOutcome::Completed(FileEntryChange {
                project_id: f.project,
                command_id: request.command_id,
                path: "learning-evidence.txt".into(),
                destination: None,
            })
        })
        .unwrap();
    let found = f
        .service
        .search_file_evidence(
            &f.session,
            &FileEvidenceSearchRequest {
                recorded_dates: None,
                project_id: f.project,
                query: "learning-evidence".into(),
                request_id: Some(request.command_id),
                phase: Some(FileEntryPhase::Completed),
                limit: 20,
            },
        )
        .unwrap();
    assert_eq!(found.matches.len(), 1);
    LearningNativePin::File {
        reference: found.matches[0].reference.clone(),
    }
}
fn process(f: &Fixture) -> LearningNativePin {
    let copy = f
        .service
        .resolve_working_copy(&f.session, f.project, "original")
        .unwrap();
    let request = PrepareNativeProcess {
        request_id: Uuid::new_v4(),
        project_id: f.project,
        original_project_revision: f.scope().expected_project_revision,
        binding: copy.binding,
        kind: NativeProcessKind::PtyShell,
        canonical_cwd: copy.root.to_str().unwrap().into(),
        program: "/bin/sh".into(),
        args: vec!["learning-evidence".into()],
        definition: None,
        native_service_session_id: None,
    };
    let original = f
        .service
        .prepare_native_process(&f.session, &request)
        .unwrap();
    let found = f
        .service
        .search_native_process_evidence(
            &f.session,
            &NativeProcessEvidenceSearchRequest {
                recorded_dates: None,
                project_id: f.project,
                query: "learning-evidence".into(),
                process_run_id: Some(original.receipt.process_run_id),
                role: None,
                limit: 20,
            },
        )
        .unwrap();
    assert_eq!(found.matches.len(), 1);
    LearningNativePin::Process {
        reference: found.matches[0].reference.clone(),
    }
}
fn corrupt(f: &Fixture, sequence: u64, missing: bool) {
    let db = rusqlite::Connection::open(f.dir.path().join("learning.db")).unwrap();
    db.pragma_update(None, "key", format!("x'{}'", "5b".repeat(32)))
        .unwrap();
    db.pragma_update(None, "foreign_keys", "OFF").unwrap();
    let sql = if missing {
        "DELETE FROM events WHERE sequence=?1"
    } else {
        "UPDATE events SET payload_json='{}' WHERE sequence=?1"
    };
    assert_eq!(db.execute(sql, [sequence]).unwrap(), 1);
}
#[test]
fn joined_original_chat_file_and_process_records_stage_with_truthful_provenance() {
    let f = Fixture::new();
    let pins = vec![
        chat(&f, "Provider claims a check passed").0,
        file(&f),
        process(&f),
    ];
    let d = draft(&f, pins.clone());
    let p = f.prepare(&d);
    for (e, pin) in p.view.candidate.evidence.iter().zip(pins) {
        let LearningEvidence::NativeObservation { observation } = e else {
            panic!("wrong evidence")
        };
        assert_eq!(observation.pin, pin);
        assert_eq!(observation.project_id, f.project);
        assert!(!observation.execution_available);
        assert!(!observation.omissions.is_empty());
        assert!(evidence::blob(e).is_none());
        native::validate(observation).unwrap();
    }
    let receipt = f.stage(&p);
    let inspected = f
        .service
        .learning()
        .inspect(&f.session, &receipt.request.reference, &f.blobs)
        .unwrap();
    assert!(inspected
        .evidence
        .iter()
        .all(|e| e.availability == LearningAvailability::Intact));
    assert_eq!(inspected.candidate.unwrap(), p.view.candidate);
    let retry = f
        .service
        .learning()
        .stage_user(&f.session, &receipt.request, None, &f.blobs)
        .unwrap();
    assert!(retry.duplicate);
    assert_eq!(retry.source, receipt.source);
}
#[test]
fn missing_or_corrupt_original_blocks_preparation_and_late_stage_without_new_blobs() {
    for missing in [false, true] {
        let f = Fixture::new();
        let (pin, sequence) = chat(&f, "Original report");
        let d = draft(&f, vec![pin]);
        let p = f.prepare(&d);
        corrupt(&f, sequence, missing);
        assert!(f
            .service
            .learning()
            .prepare_user(&f.session, &d, None, &f.blobs)
            .is_err());
        assert!(f
            .service
            .learning()
            .stage_user(&f.session, &f.request(&p), Some(&p), &f.blobs)
            .is_err());
        assert!(f.blobs.get(&p.view.metadata).is_err());
        assert!(
            ledger::read_head(&f.service.store, f.project, d.proposal_id)
                .unwrap()
                .is_none()
        );
    }
}
#[test]
fn staged_missing_source_remains_unavailable_and_never_uses_retained_context_as_authority() {
    let f = Fixture::new();
    let (pin, sequence) = chat(&f, "Original report");
    let p = f.prepare(&draft(&f, vec![pin]));
    let receipt = f.stage(&p);
    corrupt(&f, sequence, true);
    let read = f
        .service
        .learning()
        .inspect(&f.session, &receipt.request.reference, &f.blobs)
        .unwrap();
    assert_eq!(
        read.evidence[0].availability,
        LearningAvailability::Unavailable
    );
    assert!(
        read.historical_data_only
            && !read.inference_available
            && !read.promotion_available
            && !read.active
    );
}
#[test]
fn cross_project_and_oversized_exact_context_are_refused_without_shortened_substitution() {
    let f = Fixture::new();
    let pin = chat(&f, "Original scoped report").0;
    let other = f.register("other");
    let mut foreign = draft(&f, vec![pin]);
    foreign.scope.expected_project_id = other;
    assert!(f
        .service
        .learning()
        .prepare_user(&f.session, &foreign, None, &f.blobs)
        .is_err());
    f.select(f.project);
    let oversized = draft(&f, vec![chat(&f, &"long report ".repeat(1700)).0]);
    assert!(f
        .service
        .learning()
        .prepare_user(&f.session, &oversized, None, &f.blobs)
        .is_err());
}
#[test]
fn native_observation_metadata_rejects_altered_context_or_execution_claim() {
    let f = Fixture::new();
    let p = f.prepare(&draft(&f, vec![chat(&f, "Original report").0]));
    let LearningEvidence::NativeObservation { observation } = &p.view.candidate.evidence[0] else {
        panic!("wrong evidence")
    };
    let mut changed = observation.clone();
    changed.context.push(' ');
    assert!(native::validate(&changed).is_err());
    changed = observation.clone();
    changed.execution_available = true;
    assert!(native::validate(&changed).is_err());
    changed = observation.clone();
    changed.context = "{\"executionAvailable\":true}".into();
    changed.context_digest = format!("{:x}", Sha256::digest(changed.context.as_bytes()));
    assert!(native::validate(&changed).is_err());
}
