//! Joined service/Store tests. The shared fixture's activation classifier is a
//! test stub; these prove publication/recovery, never production quiescence.
use super::*;
use codeswitch_storage::{
    ordinary_archive::{
        ActiveTurnRecord, ArchiveAppendBaseline, ArchivePhase, ArchiveProvider,
        ArchiveRecordChange, CatalogMetadata, IndexedConversationRecord, IndexedTurnRecord,
        INDEXED_RECORD_FORMAT,
    },
    BlobRef, RequestClaimCommit,
};
use sha2::{Digest, Sha256};
use std::sync::Arc;

struct Fixture {
    _directory: tempfile::TempDir,
    service: Arc<CoordinatorService>,
    session: CoreSession,
    project: Uuid,
    blobs: Arc<BlobStore>,
}
fn reference(bytes: &[u8]) -> BlobRef {
    BlobRef {
        hash: format!("{:x}", Sha256::digest(bytes)),
        size: bytes.len() as u64,
    }
}
impl Fixture {
    fn new() -> Self {
        let source = super::reads::tests::Fixture::new();
        source.activate_empty();
        Self {
            _directory: source.dir,
            service: Arc::new(source.service),
            session: source.session,
            project: source.project,
            blobs: Arc::new(source.blobs),
        }
    }
    fn prepare(&self) -> PreparedOrdinaryHistoryAppend {
        self.prepare_for(self.project)
    }
    fn prepare_for(&self, project: Uuid) -> PreparedOrdinaryHistoryAppend {
        let native = self
            .service
            .mint_ordinary_history_request(&self.session, project, None)
            .unwrap();
        self.service
            .prepare_ordinary_history_append(
                &self.session,
                &self.blobs,
                native,
                b"original input",
                |baseline, id| {
                    assert!(matches!(baseline, ArchiveAppendBaseline::New { .. }));
                    let header = b"original header".to_vec();
                    let turn = b"original turn".to_vec();
                    Ok(OrdinaryHistoryUpdateContent {
                        conversation_body: header.clone(),
                        turn_body: Some(turn.clone()),
                        changes: vec![
                            ArchiveRecordChange::Conversation {
                                expected_revision: 0,
                                record: IndexedConversationRecord {
                                    format: INDEXED_RECORD_FORMAT,
                                    project_id: id.project_id,
                                    conversation_id: id.conversation_id,
                                    body: reference(&header),
                                    catalog: CatalogMetadata {
                                        title: "Joined publication".into(),
                                        provider: ArchiveProvider::Codex,
                                        updated_at: 1,
                                        phase: Some(ArchivePhase::Queued),
                                        needs_attention: false,
                                    },
                                    first_turn: Some(id.clone()),
                                    last_turn_ordinal: 1,
                                    closed_through_ordinal: 0,
                                    redaction_generation: 1,
                                },
                            },
                            ArchiveRecordChange::Turn {
                                expected_revision: 0,
                                record: IndexedTurnRecord {
                                    format: INDEXED_RECORD_FORMAT,
                                    identity: id.clone(),
                                    body: reference(&turn),
                                    ordinal: 1,
                                    closed: false,
                                },
                            },
                            ArchiveRecordChange::ActiveTurn {
                                expected_revision: 0,
                                record: ActiveTurnRecord {
                                    format: INDEXED_RECORD_FORMAT,
                                    project_id: id.project_id,
                                    conversation_id: id.conversation_id,
                                    identity: Some(id.clone()),
                                },
                            },
                        ],
                    })
                },
            )
            .unwrap()
    }
    fn update(
        &self,
        original: &PreparedOrdinaryHistoryAppend,
        body: &[u8],
    ) -> PreparedOrdinaryHistoryUpdate {
        self.service
            .prepare_ordinary_history_update(
                &self.session,
                &self.blobs,
                self.project,
                original.identity().request_id,
                |source| {
                    let mut header = source.conversation.record.clone();
                    header.body = reference(body);
                    header.catalog.updated_at += 1;
                    Ok(OrdinaryHistoryUpdateContent {
                        conversation_body: body.to_vec(),
                        turn_body: None,
                        changes: vec![ArchiveRecordChange::Conversation {
                            expected_revision: source.conversation.revision,
                            record: header,
                        }],
                    })
                },
            )
            .unwrap()
    }
}

#[test]
fn native_append_retry_recovers_only_the_original_claim_and_keeps_ownership() {
    let f = Fixture::new();
    let mut original = f.prepare();
    let first = match f
        .service
        .publish_ordinary_history_append(&f.session, &mut original)
        .unwrap()
    {
        RequestClaimCommit::Fresh { receipt, claim } => {
            assert_eq!(claim.into_identity().0, original.identity().request_id);
            receipt
        }
        RequestClaimCommit::Existing { .. } => panic!("first native intent must publish once"),
    };
    assert!(!first.duplicate);
    let mut recovered = first.clone();
    recovered.duplicate = true;
    for _ in 0..3 {
        let retry = f
            .service
            .publish_ordinary_history_append(&f.session, &mut original)
            .unwrap();
        let RequestClaimCommit::Existing { receipt } = retry else {
            panic!("retry created another Fresh claim")
        };
        assert_eq!(receipt, recovered);
    }
    let view = f
        .service
        .ordinary_history_working_view(
            &f.session,
            &f.blobs,
            f.project,
            original.identity().conversation_id,
        )
        .unwrap();
    let ArchiveRecordRead::Present(active) = view.active.unwrap() else {
        panic!()
    };
    assert_eq!(active.record.identity.as_ref(), Some(original.identity()));
    let ArchiveRecordRead::Present(content) = view.content.unwrap() else {
        panic!()
    };
    assert_eq!(content.conversation.record.last_turn_ordinal, 1);
    assert_eq!(content.latest.turn.unwrap().revision, 1);
}

#[test]
fn original_update_retry_does_not_advance_records_or_clear_the_active_owner() {
    let f = Fixture::new();
    let mut original = f.prepare();
    assert!(matches!(
        f.service
            .publish_ordinary_history_append(&f.session, &mut original)
            .unwrap(),
        RequestClaimCommit::Fresh { .. }
    ));
    let update = f.update(&original, b"updated header");
    let first = f
        .service
        .publish_ordinary_history_update(&f.session, &f.blobs, &update)
        .unwrap();
    assert!(!first.receipt.duplicate);
    let mut recovered = first.clone();
    recovered.receipt.duplicate = true;
    for _ in 0..3 {
        assert_eq!(
            f.service
                .publish_ordinary_history_update(&f.session, &f.blobs, &update)
                .unwrap(),
            recovered
        );
    }
    let view = f
        .service
        .ordinary_history_working_view(
            &f.session,
            &f.blobs,
            f.project,
            original.identity().conversation_id,
        )
        .unwrap();
    let ArchiveRecordRead::Present(active) = view.active.unwrap() else {
        panic!()
    };
    assert_eq!(active.record.identity.as_ref(), Some(original.identity()));
    let ArchiveRecordRead::Present(content) = view.content.unwrap() else {
        panic!()
    };
    assert_eq!(content.conversation.revision, 2);
    assert_eq!(content.conversation.body, b"updated header");
    assert_eq!(content.latest.turn.unwrap().revision, 1);
}

#[test]
fn unrelated_original_claim_progress_does_not_invalidate_another_native_new_conversation() {
    let f = Fixture::new();
    let mut first = f.prepare();
    let mut second = f.prepare();
    assert_ne!(
        first.identity().conversation_id,
        second.identity().conversation_id
    );
    for prepared in [&mut first, &mut second] {
        assert!(matches!(
            f.service
                .publish_ordinary_history_append(&f.session, prepared)
                .unwrap(),
            RequestClaimCommit::Fresh { .. }
        ));
    }
}

#[test]
fn newer_content_and_replaced_native_lifecycle_refuse_stale_preparations() {
    let f = Fixture::new();
    let mut original = f.prepare();
    f.service
        .publish_ordinary_history_append(&f.session, &mut original)
        .unwrap();
    let earlier = f.update(&original, b"earlier");
    let winner = f.update(&original, b"winner");
    f.service
        .publish_ordinary_history_update(&f.session, &f.blobs, &winner)
        .unwrap();
    assert!(f
        .service
        .publish_ordinary_history_update(&f.session, &f.blobs, &earlier)
        .is_err());
    let mut pending = f.prepare();
    let replacement = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .publish_ordinary_history_append(&replacement, &mut pending)
        .is_err());
    assert!(f
        .service
        .publish_ordinary_history_update(&replacement, &f.blobs, &winner)
        .is_err());
}

#[path = "ordinary_history_append_blob_intent_tests.rs"]
mod blob_intent_tests;

#[path = "ordinary_history_mutation_blob_intent_tests.rs"]
mod mutation_blob_intent_tests;
