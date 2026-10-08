//! Pure first-publication decision fixtures. Native minting, activation, crash
//! and duplicate transactions are covered independently by storage tests.
use super::*;
use codeswitch_storage::ordinary_archive::{
    ActiveTurnRecord, ArchiveBodyView, ArchivePhase, ArchiveProvider, ArchiveTurnView,
    CatalogMetadata, IndexedConversationRecord, IndexedTurnRecord, INDEXED_RECORD_FORMAT,
};

fn copy_baseline(value: &ArchiveAppendBaseline) -> ArchiveAppendBaseline {
    match value {
        ArchiveAppendBaseline::New {
            epoch,
            lifecycle_revision,
            claim_root_revision,
        } => ArchiveAppendBaseline::New {
            epoch: *epoch,
            lifecycle_revision: *lifecycle_revision,
            claim_root_revision: *claim_root_revision,
        },
        ArchiveAppendBaseline::Existing {
            header,
            latest,
            active,
            claim_root_revision,
        } => ArchiveAppendBaseline::Existing {
            header: header.clone(),
            latest: latest.clone(),
            active: active.clone(),
            claim_root_revision: *claim_root_revision,
        },
    }
}

fn fixture(
    existing: bool,
) -> (
    ArchiveAppendBaseline,
    RequestIdentity,
    OrdinaryHistoryUpdateContent,
) {
    let id = RequestIdentity {
        request_id: Uuid::new_v4(),
        project_id: Uuid::new_v4(),
        conversation_id: Uuid::new_v4(),
        turn_id: Uuid::new_v4(),
        descriptor_digest: "b".repeat(64),
    };
    let epoch = Uuid::new_v4();
    let mut previous = id.clone();
    previous.request_id = Uuid::new_v4();
    previous.turn_id = Uuid::new_v4();
    let prior = IndexedConversationRecord {
        format: INDEXED_RECORD_FORMAT,
        project_id: id.project_id,
        conversation_id: id.conversation_id,
        body: body_ref(b"old header"),
        catalog: CatalogMetadata {
            title: "Retained conversation".into(),
            provider: ArchiveProvider::Codex,
            updated_at: 1,
            phase: Some(ArchivePhase::Completed),
            needs_attention: false,
        },
        first_turn: Some(previous.clone()),
        last_turn_ordinal: 201,
        closed_through_ordinal: 201,
        redaction_generation: 1,
    };
    let baseline = if existing {
        ArchiveAppendBaseline::Existing {
            header: Box::new(ArchiveBodyView {
                record: prior.clone(),
                body: b"old header".to_vec(),
                revision: 402,
                epoch,
                lifecycle_revision: 2,
            }),
            latest: Box::new(ArchiveLatestTurnView {
                turn: Some(ArchiveTurnView {
                    record: IndexedTurnRecord {
                        format: INDEXED_RECORD_FORMAT,
                        identity: previous.clone(),
                        body: body_ref(b"old turn"),
                        ordinal: 201,
                        closed: true,
                    },
                    body: b"old turn".to_vec(),
                    revision: 5,
                }),
                epoch,
                lifecycle_revision: 2,
                conversation_revision: 402,
            }),
            active: Box::new(ArchiveActiveTurnView {
                record: ActiveTurnRecord {
                    format: INDEXED_RECORD_FORMAT,
                    project_id: id.project_id,
                    conversation_id: id.conversation_id,
                    identity: None,
                },
                revision: 44,
                epoch,
                lifecycle_revision: 2,
            }),
            claim_root_revision: 500,
        }
    } else {
        ArchiveAppendBaseline::New {
            epoch,
            lifecycle_revision: 2,
            claim_root_revision: 500,
        }
    };
    let ordinal = if existing { 202 } else { 1 };
    let mut header = prior;
    header.body = body_ref(b"new header");
    header.catalog.updated_at = 2;
    header.catalog.phase = Some(ArchivePhase::Queued);
    header.last_turn_ordinal = ordinal;
    header.closed_through_ordinal = ordinal - 1;
    header.first_turn = Some(if existing { previous } else { id.clone() });
    let content = OrdinaryHistoryUpdateContent {
        conversation_body: b"new header".to_vec(),
        turn_body: Some(b"new turn".to_vec()),
        changes: vec![
            ArchiveRecordChange::Conversation {
                expected_revision: if existing { 402 } else { 0 },
                record: header,
            },
            ArchiveRecordChange::Turn {
                expected_revision: 0,
                record: IndexedTurnRecord {
                    format: INDEXED_RECORD_FORMAT,
                    identity: id.clone(),
                    body: body_ref(b"new turn"),
                    ordinal,
                    closed: false,
                },
            },
            ArchiveRecordChange::ActiveTurn {
                expected_revision: if existing { 44 } else { 0 },
                record: ActiveTurnRecord {
                    format: INDEXED_RECORD_FORMAT,
                    project_id: id.project_id,
                    conversation_id: id.conversation_id,
                    identity: Some(id.clone()),
                },
            },
        ],
    };
    (baseline, id, content)
}

#[test]
fn new_message_and_turn_beyond_former_lifetime_limit_have_exact_guards() {
    for existing in [false, true] {
        let (baseline, id, content) = fixture(existing);
        validate_content(&baseline, &id, &content).unwrap();
        let all = guards(&baseline, &id);
        assert_eq!(all.len(), if existing { 5 } else { 4 });
        assert!(all
            .iter()
            .any(|g| g.key == id.turn_key() && g.expected_revision == 0));
        if let ArchiveAppendBaseline::Existing { latest, active, .. } = baseline {
            assert!(all
                .iter()
                .any(|g| g.key == latest.turn.as_ref().unwrap().record.key()
                    && g.expected_revision == 5));
            assert!(all
                .iter()
                .any(|g| g.key == active.record.key() && g.expected_revision == 44));
        }
    }
}

#[test]
fn held_owner_or_unclosed_content_prevents_another_append() {
    for mode in 0..3 {
        let (mut baseline, id, content) = fixture(true);
        if let ArchiveAppendBaseline::Existing {
            header,
            latest,
            active,
            ..
        } = &mut baseline
        {
            match mode {
                0 => {
                    active.record.identity =
                        Some(latest.turn.as_ref().unwrap().record.identity.clone())
                }
                1 => latest.turn.as_mut().unwrap().record.closed = false,
                _ => header.record.closed_through_ordinal -= 1,
            }
        }
        assert!(validate_content(&baseline, &id, &content).is_err());
    }
}

#[test]
fn omission_duplicate_scope_body_and_owner_substitution_are_refused() {
    for mode in 0..8 {
        let (baseline, id, mut content) = fixture(false);
        match mode {
            0 => {
                content.changes.pop();
            }
            1 => content.changes[1] = content.changes[0].clone(),
            2 => content.conversation_body.push(0),
            3 => content.turn_body = None,
            4 => {
                if let ArchiveRecordChange::Turn { record, .. } = &mut content.changes[1] {
                    record.identity.project_id = Uuid::new_v4();
                }
            }
            5 => {
                if let ArchiveRecordChange::ActiveTurn { record, .. } = &mut content.changes[2] {
                    record.identity = None;
                }
            }
            6 => {
                if let ArchiveRecordChange::Conversation {
                    expected_revision, ..
                } = &mut content.changes[0]
                {
                    *expected_revision = 1;
                }
            }
            _ => {
                if let ArchiveRecordChange::Turn { record, .. } = &mut content.changes[1] {
                    record.closed = true;
                }
            }
        }
        assert!(
            validate_content(&baseline, &id, &content).is_err(),
            "mode {mode}"
        );
    }
}

#[test]
fn prior_first_request_provider_redaction_and_ordinal_cannot_be_replaced() {
    for mode in 0..5 {
        let (baseline, id, mut content) = fixture(true);
        if let ArchiveRecordChange::Conversation { record, .. } = &mut content.changes[0] {
            match mode {
                0 => record.first_turn = Some(id.clone()),
                1 => record.catalog.provider = ArchiveProvider::Claude,
                2 => record.redaction_generation += 1,
                3 => record.last_turn_ordinal += 1,
                _ => record.catalog.phase = Some(ArchivePhase::Completed),
            }
        }
        assert!(
            validate_content(&baseline, &id, &content).is_err(),
            "mode {mode}"
        );
    }
}

#[test]
fn unrelated_global_claim_progress_does_not_change_scoped_baseline() {
    for existing in [false, true] {
        let (baseline, _, _) = fixture(existing);
        let mut fresh = copy_baseline(&baseline);
        match &mut fresh {
            ArchiveAppendBaseline::New {
                claim_root_revision,
                ..
            }
            | ArchiveAppendBaseline::Existing {
                claim_root_revision,
                ..
            } => *claim_root_revision += 7,
        }
        assert!(same_baseline(&baseline, &fresh));
    }
}

#[test]
fn stale_header_latest_active_or_lifecycle_is_not_rebased() {
    let (baseline, _, _) = fixture(true);
    for mode in 0..6 {
        let mut changed = copy_baseline(&baseline);
        if let ArchiveAppendBaseline::Existing {
            header,
            latest,
            active,
            ..
        } = &mut changed
        {
            match mode {
                0 => header.revision += 1,
                1 => header.body.push(0),
                2 => latest.turn.as_mut().unwrap().revision += 1,
                3 => active.revision += 1,
                4 => header.lifecycle_revision += 1,
                _ => header.epoch = Uuid::new_v4(),
            }
        }
        assert!(!same_baseline(&baseline, &changed), "mode {mode}");
    }
}

#[test]
fn mixed_or_missing_original_source_records_cannot_form_an_append() {
    for mode in 0..7 {
        let (mut baseline, id, content) = fixture(true);
        if let ArchiveAppendBaseline::Existing {
            header,
            latest,
            active,
            ..
        } = &mut baseline
        {
            match mode {
                0 => latest.epoch = Uuid::new_v4(),
                1 => active.lifecycle_revision += 1,
                2 => latest.conversation_revision += 1,
                3 => latest.turn = None,
                4 => header.body.push(0),
                5 => latest.turn.as_mut().unwrap().body.push(0),
                _ => active.record.conversation_id = Uuid::new_v4(),
            }
        }
        assert!(
            validate_content(&baseline, &id, &content).is_err(),
            "mode {mode}"
        );
    }
}

#[test]
fn aggregate_body_limit_and_exhausted_ordinals_fail_before_publication() {
    let (baseline, id, mut content) = fixture(false);
    content.turn_body = Some(vec![0; 8 * 1024 * 1024]);
    assert!(validate_content(&baseline, &id, &content).is_err());
    let (mut baseline, id, content) = fixture(true);
    if let ArchiveAppendBaseline::Existing { header, latest, .. } = &mut baseline {
        header.record.last_turn_ordinal = i64::MAX as u64;
        header.record.closed_through_ordinal = i64::MAX as u64;
        latest.turn.as_mut().unwrap().record.ordinal = i64::MAX as u64;
    }
    assert!(validate_content(&baseline, &id, &content).is_err());
}

#[test]
fn prepared_append_cannot_be_used_with_another_service_holding_the_same_key() {
    let directory = tempfile::tempdir().unwrap();
    let key = [142; 32];
    let first = Arc::new(CoordinatorService::new(
        codeswitch_storage::Store::open(directory.path().join("first.db"), &key).unwrap(),
    ));
    let second = Arc::new(CoordinatorService::new(
        codeswitch_storage::Store::open(directory.path().join("second.db"), &key).unwrap(),
    ));
    let original_session = first.begin_execution_lifecycle().unwrap();
    let second_session = second.begin_execution_lifecycle().unwrap();
    let blobs = Arc::new(BlobStore::open(directory.path().join("bodies"), &key).unwrap());
    let (baseline, id, content) = fixture(false);
    let mut prepared = PreparedOrdinaryHistoryAppend {
        service: Arc::clone(&first),
        blobs: Arc::clone(&blobs),
        intent: None,
        core: (original_session.instance(), original_session.generation()),
        guards: guards(&baseline, &id),
        baseline,
        original: ProtectedRequestRecord {
            format: 1,
            identity: id.clone(),
            provenance: RequestProvenance::Live,
            publication_digest: None,
        },
        content,
        submitted: None,
    };
    let before = crate::execution::ExecutionAuthority::new(&second.store)
        .snapshot()
        .unwrap()
        .revision;
    assert!(second
        .publish_ordinary_history_append(&second_session, &mut prepared)
        .is_err());
    assert_eq!(
        crate::execution::ExecutionAuthority::new(&second.store)
            .snapshot()
            .unwrap()
            .revision,
        before
    );
    assert!(second
        .store
        .load_projection(&id.turn_key())
        .unwrap()
        .is_none());
    assert!(!directory
        .path()
        .join("bodies")
        .join(format!("{}.blob", body_ref(b"new turn").hash))
        .exists());
}
