//! Decision fixtures exercise bounded shape and original-record guards only.
//! Store publication/restart/fault behavior is independently tested by storage.
use super::*;
use codeswitch_storage::ordinary_archive::{
    ActiveTurnRecord, ArchiveBodyView, ArchivePhase, ArchiveProvider, ArchiveTurnView,
    CatalogMetadata, IndexedConversationRecord, IndexedTurnRecord, RequestIdentity,
    RequestProvenance, INDEXED_RECORD_FORMAT,
};

fn fixture() -> (OrdinaryHistoryUpdateSource, OrdinaryHistoryUpdateContent) {
    let id = RequestIdentity {
        request_id: Uuid::new_v4(),
        project_id: Uuid::new_v4(),
        conversation_id: Uuid::new_v4(),
        turn_id: Uuid::new_v4(),
        descriptor_digest: "a".repeat(64),
    };
    let epoch = Uuid::new_v4();
    let header = IndexedConversationRecord {
        format: INDEXED_RECORD_FORMAT,
        project_id: id.project_id,
        conversation_id: id.conversation_id,
        body: reference(b"header"),
        catalog: CatalogMetadata {
            title: "Original".into(),
            provider: ArchiveProvider::Codex,
            updated_at: 1,
            phase: Some(ArchivePhase::Running),
            needs_attention: false,
        },
        first_turn: Some(id.clone()),
        last_turn_ordinal: 201,
        closed_through_ordinal: 200,
        redaction_generation: 1,
    };
    let turn = IndexedTurnRecord {
        format: INDEXED_RECORD_FORMAT,
        identity: id.clone(),
        body: reference(b"turn"),
        ordinal: 201,
        closed: false,
    };
    let active = ActiveTurnRecord {
        format: INDEXED_RECORD_FORMAT,
        project_id: id.project_id,
        conversation_id: id.conversation_id,
        identity: Some(id.clone()),
    };
    let source = OrdinaryHistoryUpdateSource {
        original: ProtectedRequestRecord {
            format: 1,
            identity: id,
            provenance: RequestProvenance::Live,
            publication_digest: Some("b".repeat(64)),
        },
        conversation: ArchiveBodyView {
            record: header.clone(),
            body: b"header".to_vec(),
            revision: 401,
            epoch,
            lifecycle_revision: 2,
        },
        latest: ArchiveLatestTurnView {
            turn: Some(ArchiveTurnView {
                record: turn,
                body: b"turn".to_vec(),
                revision: 10,
            }),
            epoch,
            lifecycle_revision: 2,
            conversation_revision: 401,
        },
        active: ArchiveActiveTurnView {
            record: active,
            revision: 22,
            epoch,
            lifecycle_revision: 2,
        },
    };
    let content = OrdinaryHistoryUpdateContent {
        conversation_body: b"header".to_vec(),
        turn_body: None,
        changes: vec![ArchiveRecordChange::Conversation {
            expected_revision: 401,
            record: header,
        }],
    };
    (source, content)
}
#[test]
fn header_only_update_retains_omitted_original_turn_and_active_guards() {
    let (source, content) = fixture();
    validate_content(&source, &content).unwrap();
    let captured = guards(&source);
    assert_eq!(captured.len(), 4);
    assert!(captured
        .iter()
        .any(|g| g.key == source.active.record.key() && g.expected_revision == 22));
    assert!(captured.iter().any(
        |g| g.key == source.latest.turn.as_ref().unwrap().record.key() && g.expected_revision == 10
    ));
}
#[test]
fn closing_content_preserves_held_owner_and_supports_turns_above_legacy_cap() {
    let (source, mut content) = fixture();
    let mut turn = source.latest.turn.as_ref().unwrap().record.clone();
    turn.closed = true;
    content.turn_body = Some(b"turn".to_vec());
    content.changes.push(ArchiveRecordChange::Turn {
        expected_revision: 10,
        record: turn,
    });
    if let ArchiveRecordChange::Conversation { record, .. } = &mut content.changes[0] {
        record.closed_through_ordinal = 201;
    }
    validate_content(&source, &content).unwrap();
    assert!(source.active.record.identity.is_some());
}
#[test]
fn content_cannot_clear_replace_or_invent_an_active_owner() {
    for mode in 0..3 {
        let (source, mut content) = fixture();
        let mut record = source.active.record.clone();
        match mode {
            0 => record.identity = None,
            1 => record.identity.as_mut().unwrap().request_id = Uuid::new_v4(),
            _ => record.conversation_id = Uuid::new_v4(),
        }
        content.changes.push(ArchiveRecordChange::ActiveTurn {
            expected_revision: 22,
            record,
        });
        assert!(validate_content(&source, &content).is_err());
    }
}
#[test]
fn duplicate_and_foreign_records_or_wrong_body_references_are_refused() {
    for mode in 0..7 {
        let (source, mut content) = fixture();
        match mode {
            0 => content.changes.push(content.changes[0].clone()),
            1 => content.conversation_body.push(0),
            2 => content.turn_body = Some(b"unbound".to_vec()),
            _ => {
                if let ArchiveRecordChange::Conversation {
                    expected_revision,
                    record,
                } = &mut content.changes[0]
                {
                    match mode {
                        3 => *expected_revision += 1,
                        4 => record.project_id = Uuid::new_v4(),
                        5 => record.redaction_generation += 1,
                        _ => record.catalog.provider = ArchiveProvider::Claude,
                    }
                }
            }
        }
        assert!(validate_content(&source, &content).is_err(), "mode {mode}");
    }
}
#[test]
fn mixed_source_epochs_lifecycle_revisions_and_original_identity_are_refused() {
    for mode in 0..8 {
        let (mut source, content) = fixture();
        match mode {
            0 => source.active.epoch = Uuid::new_v4(),
            1 => source.latest.lifecycle_revision += 1,
            2 => source.latest.conversation_revision += 1,
            3 => {
                source
                    .latest
                    .turn
                    .as_mut()
                    .unwrap()
                    .record
                    .identity
                    .request_id = Uuid::new_v4()
            }
            4 => source.active.record.identity = None,
            5 => source.latest.turn.as_mut().unwrap().body.push(0),
            6 => source.conversation.body.push(0),
            _ => source.latest.turn.as_mut().unwrap().record.ordinal += 1,
        }
        assert!(validate_content(&source, &content).is_err(), "mode {mode}");
    }
}
#[test]
fn closed_original_bytes_and_monotonic_watermark_cannot_be_rewritten() {
    let (mut source, mut content) = fixture();
    source.latest.turn.as_mut().unwrap().record.closed = true;
    source.conversation.record.closed_through_ordinal = 201;
    if let ArchiveRecordChange::Conversation { record, .. } = &mut content.changes[0] {
        record.closed_through_ordinal = 201;
    }
    validate_content(&source, &content).unwrap();
    let mut turn = source.latest.turn.as_ref().unwrap().record.clone();
    turn.body = reference(b"rewritten");
    content.turn_body = Some(b"rewritten".to_vec());
    content.changes.push(ArchiveRecordChange::Turn {
        expected_revision: 10,
        record: turn,
    });
    assert!(validate_content(&source, &content).is_err());
}
#[test]
fn stale_omitted_active_or_original_turn_is_detected_by_full_baseline_comparison() {
    let (source, _) = fixture();
    let mut other = OrdinaryHistoryUpdateSource {
        original: source.original.clone(),
        conversation: source.conversation.clone(),
        latest: source.latest.clone(),
        active: source.active.clone(),
    };
    assert!(same_source(&source, &other));
    other.active.revision += 1;
    assert!(!same_source(&source, &other));
    other.active.revision -= 1;
    other.latest.turn.as_mut().unwrap().revision += 1;
    assert!(!same_source(&source, &other));
}
#[test]
fn aggregate_body_budget_is_checked_before_hashing_or_blob_writes() {
    let (source, mut content) = fixture();
    content.conversation_body = vec![0; MAX_UPDATE_BYTES + 1];
    assert!(validate_content(&source, &content).is_err());
}

#[test]
fn prepared_update_rejects_another_same_key_blob_store_before_any_effect() {
    // Private decision fixture for retained-reference identity. It cannot
    // activate an archive; rejection must occur before any source/body lookup.
    let directory = tempfile::tempdir().unwrap();
    let key = [141; 32];
    let service = Arc::new(CoordinatorService::new(
        codeswitch_storage::Store::open(directory.path().join("store.db"), &key).unwrap(),
    ));
    let session = service.begin_execution_lifecycle().unwrap();
    let blobs = Arc::new(BlobStore::open(directory.path().join("original"), &key).unwrap());
    let alternate = BlobStore::open(directory.path().join("alternate"), &key).unwrap();
    for blob_store in [blobs.as_ref(), &alternate] {
        blob_store.put(b"header").unwrap();
        blob_store.put(b"turn").unwrap();
    }
    let (source, content) = fixture();
    let prepared = PreparedOrdinaryHistoryUpdate {
        service: Arc::clone(&service),
        blobs: Arc::clone(&blobs),
        publication: Uuid::new_v4(),
        core: (session.instance(), session.generation()),
        guards: guards(&source),
        source,
        content,
    };
    let before = std::fs::read_dir(directory.path().join("alternate"))
        .unwrap()
        .count();
    let revision = crate::execution::ExecutionAuthority::new(&service.store)
        .snapshot()
        .unwrap()
        .revision;
    assert!(service
        .publish_ordinary_history_update(&session, &alternate, &prepared)
        .is_err());
    assert_eq!(
        std::fs::read_dir(directory.path().join("alternate"))
            .unwrap()
            .count(),
        before
    );
    assert_eq!(
        crate::execution::ExecutionAuthority::new(&service.store)
            .snapshot()
            .unwrap()
            .revision,
        revision
    );
    assert!(service
        .store
        .load_projection(&prepared.source.conversation.record.key())
        .unwrap()
        .is_none());
}
