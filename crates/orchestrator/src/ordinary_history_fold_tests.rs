use super::*;
use codeswitch_storage::{
    ordinary_archive::{
        ArchiveProvider, CatalogMetadata, IndexedConversationRecord, IndexedTurnRecord,
        INDEXED_RECORD_FORMAT,
    },
    BlobRef,
};
use std::collections::VecDeque;

struct Fixture {
    request: OrdinaryHistoryFoldRequest,
    header: ArchiveConversationView,
    latest: ArchiveLatestTurnView,
    turns: Vec<ArchiveTurnView>,
}
impl Fixture {
    fn new(count: u64, closed: u64) -> Self {
        let project = Uuid::new_v4();
        let conversation = Uuid::new_v4();
        let epoch = Uuid::new_v4();
        let turns: Vec<_> = (1..=count)
            .map(|ordinal| ArchiveTurnView {
                record: IndexedTurnRecord {
                    format: INDEXED_RECORD_FORMAT,
                    identity: RequestIdentity {
                        project_id: project,
                        conversation_id: conversation,
                        request_id: Uuid::new_v4(),
                        turn_id: Uuid::new_v4(),
                        descriptor_digest: "a".repeat(64),
                    },
                    body: BlobRef {
                        hash: "b".repeat(64),
                        size: 2,
                    },
                    ordinal,
                    closed: ordinal <= closed,
                },
                body: b"{}".to_vec(),
                revision: 1,
            })
            .collect();
        Self {
            request: OrdinaryHistoryFoldRequest {
                project_id: project,
                conversation_id: conversation,
                max_turns: 16,
                max_bytes: 64 * 1024,
            },
            header: ArchiveConversationView {
                record: IndexedConversationRecord {
                    format: INDEXED_RECORD_FORMAT,
                    project_id: project,
                    conversation_id: conversation,
                    body: BlobRef {
                        hash: "c".repeat(64),
                        size: 2,
                    },
                    catalog: CatalogMetadata {
                        title: "frozen".into(),
                        provider: ArchiveProvider::Codex,
                        updated_at: 1,
                        phase: None,
                        needs_attention: false,
                    },
                    last_turn_ordinal: count,
                    first_turn: turns.first().map(|turn| turn.record.identity.clone()),
                    closed_through_ordinal: closed,
                    redaction_generation: 1,
                },
                body: b"{}".to_vec(),
                revision: 9,
                epoch,
                lifecycle_revision: 3,
            },
            latest: ArchiveLatestTurnView {
                turn: turns.last().cloned(),
                epoch,
                lifecycle_revision: 3,
                conversation_revision: 9,
            },
            turns,
        }
    }
    fn pages(&self) -> VecDeque<ArchiveTurnPage> {
        let closed = self.header.record.closed_through_ordinal;
        (1..=closed)
            .rev()
            .map(|ordinal| ArchiveTurnPage {
                turns: vec![self.turns[(ordinal - 1) as usize].clone()],
                through_ordinal: closed,
                next_cursor: (ordinal > 1).then(|| format!("cursor-{ordinal}")),
            })
            .collect()
    }
    fn run(
        &self,
        mut pages: VecDeque<ArchiveTurnPage>,
        final_header: ArchiveConversationView,
    ) -> Result<ArchiveRecordRead<Vec<u64>>> {
        fold_complete(
            &self.request,
            FoldSnapshot {
                header: &self.header,
                latest: &self.latest,
            },
            Instant::now(),
            |_| Ok(Vec::new()),
            |mut result, turn| {
                result.push(turn.record.ordinal);
                Ok(result)
            },
            |_| {
                Ok(ArchiveRecordRead::Present(
                    pages.pop_front().expect("unexpected page read"),
                ))
            },
            || Ok(ArchiveRecordRead::Present(final_header)),
        )
    }
}
fn recovery<T>(result: Result<ArchiveRecordRead<T>>) {
    assert!(matches!(
        result.unwrap(),
        ArchiveRecordRead::RecoveryRequired {
            reason: RecoveryReason::AuthenticationUnavailable
        }
    ));
}

#[test]
fn complete_fold_includes_unclosed_latest_then_all_closed_turns() {
    let f = Fixture::new(3, 2);
    let ArchiveRecordRead::Present(value) = f.run(f.pages(), f.header.clone()).unwrap() else {
        panic!()
    };
    assert_eq!(value, vec![3, 2, 1]);
}
#[test]
fn closed_latest_is_not_folded_twice_and_empty_history_is_exact() {
    let f = Fixture::new(3, 3);
    let ArchiveRecordRead::Present(value) = f.run(f.pages(), f.header.clone()).unwrap() else {
        panic!()
    };
    assert_eq!(value, vec![3, 2, 1]);
    let f = Fixture::new(0, 0);
    let ArchiveRecordRead::Present(value) = f.run(f.pages(), f.header.clone()).unwrap() else {
        panic!()
    };
    assert!(value.is_empty());
}
#[test]
fn missing_or_reordered_ordinal_never_returns_partial_accumulator() {
    let f = Fixture::new(3, 3);
    let mut pages = f.pages();
    pages.remove(1);
    recovery(f.run(pages, f.header.clone()));
    let mut pages = f.pages();
    pages[1].turns[0] = f.turns[0].clone();
    recovery(f.run(pages, f.header.clone()));
}
#[test]
fn wrong_page_watermark_cursor_completion_and_repeated_cursor_refuse() {
    let f = Fixture::new(3, 3);
    let mut pages = f.pages();
    pages[0].through_ordinal = 2;
    recovery(f.run(pages, f.header.clone()));
    let mut pages = f.pages();
    pages[0].next_cursor = None;
    recovery(f.run(pages, f.header.clone()));
    let mut pages = f.pages();
    pages[1].next_cursor = pages[0].next_cursor.clone();
    recovery(f.run(pages, f.header.clone()));
}
#[test]
fn mismatched_first_identity_duplicate_request_and_cross_scope_refuse() {
    let f = Fixture::new(3, 3);
    let mut pages = f.pages();
    pages[2].turns[0].record.identity.request_id = Uuid::new_v4();
    recovery(f.run(pages, f.header.clone()));
    let mut pages = f.pages();
    pages[1].turns[0].record.identity.request_id = f.turns[2].record.identity.request_id;
    recovery(f.run(pages, f.header.clone()));
    let mut pages = f.pages();
    pages[1].turns[0].record.identity.project_id = Uuid::new_v4();
    recovery(f.run(pages, f.header.clone()));
}
#[test]
fn latest_body_revision_and_epoch_are_bound_to_exact_header_and_page() {
    let mut f = Fixture::new(3, 3);
    f.latest.turn.as_mut().unwrap().body = b"changed".to_vec();
    recovery(f.run(f.pages(), f.header.clone()));
    f.latest.turn = f.turns.last().cloned();
    f.latest.conversation_revision += 1;
    recovery(f.run(f.pages(), f.header.clone()));
    f.latest.conversation_revision -= 1;
    f.latest.epoch = Uuid::new_v4();
    recovery(f.run(f.pages(), f.header.clone()));
}
#[test]
fn changed_final_header_epoch_lifecycle_redaction_or_body_discards_result() {
    let f = Fixture::new(2, 2);
    for field in 0..5 {
        let mut final_header = f.header.clone();
        match field {
            0 => final_header.epoch = Uuid::new_v4(),
            1 => final_header.lifecycle_revision += 1,
            2 => final_header.record.redaction_generation += 1,
            3 => final_header.body.push(b' '),
            _ => final_header.revision += 1,
        }
        recovery(f.run(f.pages(), final_header));
    }
}
#[test]
fn canonical_byte_and_turn_budgets_refuse_without_partial_success() {
    let mut f = Fixture::new(3, 3);
    f.request.max_turns = 2;
    assert!(matches!(
        f.run(f.pages(), f.header.clone()),
        Err(Error::InvalidInput(_))
    ));
    f.request.max_turns = 16;
    f.request.max_bytes = encoded_bytes(&f.header.record).unwrap() + f.header.body.len() + 1;
    assert!(matches!(
        f.run(f.pages(), f.header.clone()),
        Err(Error::InvalidInput(_))
    ));
}
#[test]
fn elapsed_deadline_is_checked_before_any_callback() {
    let f = Fixture::new(1, 1);
    let result: Result<ArchiveRecordRead<()>> = fold_complete(
        &f.request,
        FoldSnapshot {
            header: &f.header,
            latest: &f.latest,
        },
        Instant::now() - Duration::from_secs(6),
        |_| panic!("expired initialization"),
        |_, _| panic!("expired reducer"),
        |_| panic!("expired page read"),
        || panic!("expired final read"),
    );
    assert!(matches!(result, Err(Error::InvalidInput(_))));
}
#[test]
fn page_failure_after_one_reduction_never_exposes_partial_success() {
    let f = Fixture::new(3, 3);
    let mut pages = f.pages();
    let result = fold_complete(
        &f.request,
        FoldSnapshot {
            header: &f.header,
            latest: &f.latest,
        },
        Instant::now(),
        |_| Ok(Vec::new()),
        |mut value, turn| {
            value.push(turn.record.ordinal);
            Ok(value)
        },
        |_| {
            if pages.len() == 3 {
                Ok(ArchiveRecordRead::Present(pages.pop_front().unwrap()))
            } else {
                Ok(ArchiveRecordRead::RecoveryRequired {
                    reason: RecoveryReason::ContentUnavailable,
                })
            }
        },
        || panic!("incomplete scan cannot finalize"),
    );
    assert!(matches!(
        result.unwrap(),
        ArchiveRecordRead::RecoveryRequired {
            reason: RecoveryReason::ContentUnavailable
        }
    ));
}
#[test]
fn multiple_unclosed_turns_and_oversized_limits_refuse_before_callbacks() {
    let f = Fixture::new(3, 1);
    recovery(f.run(f.pages(), f.header.clone()));
    for (turns, bytes) in [(0, 1), (4097, 1), (1, 0), (1, MAX_BYTES + 1)] {
        let mut f = Fixture::new(0, 0);
        f.request.max_turns = turns;
        f.request.max_bytes = bytes;
        assert!(matches!(
            f.run(f.pages(), f.header.clone()),
            Err(Error::InvalidInput(_))
        ));
    }
}
