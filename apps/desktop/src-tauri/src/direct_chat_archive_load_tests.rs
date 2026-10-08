use super::*;
use codeswitch_storage::ordinary_archive::{
    ActiveTurnRecord, ArchiveBodyView, ArchivePhase, ArchiveProvider, ArchiveTurnView,
    CatalogMetadata, IndexedConversationRecord, IndexedTurnRecord, RecoveryReason,
    INDEXED_RECORD_FORMAT,
};
use codeswitch_storage::BlobRef;
use serde_json::json;

struct Case {
    identity: RequestIdentity,
    epoch: Uuid,
}
fn body_ref(body: &[u8]) -> BlobRef {
    BlobRef {
        hash: format!("{:x}", Sha256::digest(body)),
        size: body.len() as u64,
    }
}
impl Case {
    fn new() -> Self {
        Self {
            identity: RequestIdentity {
                project_id: Uuid::new_v4(),
                conversation_id: Uuid::new_v4(),
                request_id: Uuid::new_v4(),
                turn_id: Uuid::new_v4(),
                descriptor_digest: "a".repeat(64),
            },
            epoch: Uuid::new_v4(),
        }
    }
    fn scope(&self) -> WorkingScope {
        WorkingScope {
            project: self.identity.project_id,
            conversation: self.identity.conversation_id,
        }
    }
    fn observed(&self) -> WorkingObservation {
        let header = bytes(&json!({"id":self.identity.conversation_id,"projectId":self.identity.project_id,"title":"Exact header","updatedAt":4,"provider":"codex"})).unwrap();
        let turn = bytes(&json!({"id":self.identity.turn_id,"commandId":self.identity.request_id,"prompt":"Original request","phase":"completed","events":[],"usage":null,"error":null})).unwrap();
        let original = ProtectedRequestRecord {
            format: 1,
            identity: self.identity.clone(),
            provenance: RequestProvenance::Live,
            publication_digest: None,
        };
        WorkingObservation {
            scope: self.scope(),
            content: Some((
                ArchiveBodyView {
                    record: IndexedConversationRecord {
                        format: INDEXED_RECORD_FORMAT,
                        project_id: self.identity.project_id,
                        conversation_id: self.identity.conversation_id,
                        body: body_ref(&header),
                        catalog: CatalogMetadata {
                            title: "Exact header".into(),
                            provider: ArchiveProvider::Codex,
                            updated_at: 4,
                            phase: Some(ArchivePhase::Completed),
                            needs_attention: false,
                        },
                        first_turn: Some(self.identity.clone()),
                        last_turn_ordinal: 1,
                        closed_through_ordinal: 1,
                        redaction_generation: 1,
                    },
                    body: header,
                    revision: 3,
                    epoch: self.epoch,
                    lifecycle_revision: 0,
                },
                ArchiveLatestTurnView {
                    turn: Some(ArchiveTurnView {
                        record: IndexedTurnRecord {
                            format: INDEXED_RECORD_FORMAT,
                            identity: self.identity.clone(),
                            body: body_ref(&turn),
                            ordinal: 1,
                            closed: true,
                        },
                        body: turn.clone(),
                        revision: 5,
                    }),
                    epoch: self.epoch,
                    lifecycle_revision: 0,
                    conversation_revision: 3,
                },
            )),
            active: Some(ArchiveActiveTurnView {
                record: ActiveTurnRecord {
                    format: INDEXED_RECORD_FORMAT,
                    project_id: self.identity.project_id,
                    conversation_id: self.identity.conversation_id,
                    identity: Some(self.identity.clone()),
                },
                revision: 2,
                epoch: self.epoch,
                lifecycle_revision: 0,
            }),
            active_request: Some(ExactRequestRead::Present {
                request: original,
                turn: TurnRecord {
                    format: 1,
                    identity: self.identity.clone(),
                    body: body_ref(&turn),
                },
                body: turn,
            }),
        }
    }
    fn entry(&self) -> WorkingEntry {
        WorkingEntry::from_observation(self.observed()).unwrap()
    }
}
fn present<T>(lookup: WorkingLookup<T>) -> T {
    match lookup {
        WorkingLookup::Present(value) => value,
        WorkingLookup::NeedsExactRead => panic!("expected exact working data"),
    }
}
fn view(c: &Case) -> OrdinaryHistoryWorkingView {
    let observed = c.observed();
    let (conversation, latest) = observed.content.unwrap();
    OrdinaryHistoryWorkingView {
        project_id: c.identity.project_id,
        conversation_id: c.identity.conversation_id,
        active: Ok(ArchiveRecordRead::Present(observed.active.unwrap())),
        active_request: observed.active_request.map(Ok),
        content: Ok(ArchiveRecordRead::Present(OrdinaryHistoryWorkingContent {
            conversation,
            latest,
        })),
    }
}
fn failure<T>() -> codeswitch_orchestrator::Result<T> {
    Err(codeswitch_orchestrator::Error::InvalidInput(
        "Fixture read failure".into(),
    ))
}
fn recovery<T>() -> codeswitch_orchestrator::Result<ArchiveRecordRead<T>> {
    Ok(ArchiveRecordRead::RecoveryRequired {
        reason: RecoveryReason::ContentUnavailable,
    })
}
fn content(v: &mut OrdinaryHistoryWorkingView) -> &mut OrdinaryHistoryWorkingContent {
    match &mut v.content {
        Ok(ArchiveRecordRead::Present(value)) => value,
        _ => panic!("fixture content"),
    }
}
fn original(v: &mut OrdinaryHistoryWorkingView) -> &mut ExactRequestRead {
    v.active_request.as_mut().unwrap().as_mut().unwrap()
}
fn held(loaded: &LoadedWorking, c: &Case) {
    assert_eq!(loaded.active, ReadState::Available);
    assert_eq!(
        present(loaded.entry.active()).record.identity.as_ref(),
        Some(&c.identity)
    );
}
fn exact_missing(loaded: &LoadedWorking, c: &Case) {
    assert!(matches!(
        loaded.entry.exact(&c.identity),
        WorkingLookup::NeedsExactRead
    ));
}
#[test]
fn actual_dtos_keep_terminal_original_and_complete_baselines() {
    let c = Case::new();
    let loaded = interpret(c.scope(), view(&c)).unwrap();
    held(&loaded, &c);
    assert_eq!(loaded.original_body, ReadState::Available);
    assert_eq!(loaded.content, ReadState::Available);
    assert_eq!(
        present(loaded.entry.exact(&c.identity)).phase,
        Phase::Completed
    );
    assert!(present(loaded.entry.header())
        .conversation_without_turns()
        .turns
        .is_empty());
    assert_eq!(present(loaded.entry.baselines()).0.revision, 3);
    assert!(loaded.entry.canonical_bytes() <= LOAD_CANONICAL_BYTES);
}
#[test]
fn independent_read_and_recovery_failures_preserve_held_original_body() {
    let c = Case::new();
    for failed in [false, true] {
        let mut v = view(&c);
        v.content = if failed { failure() } else { recovery() };
        let loaded = interpret(c.scope(), v).unwrap();
        held(&loaded, &c);
        assert_eq!(loaded.content, ReadState::Unavailable);
        assert_eq!(loaded.original_body, ReadState::Available);
        assert!(matches!(
            loaded.entry.header(),
            WorkingLookup::NeedsExactRead
        ));
        assert_eq!(
            present(loaded.entry.exact(&c.identity)).phase,
            Phase::Completed
        );
    }
}
#[test]
fn malformed_content_preserves_independent_identity_and_original_body() {
    let c = Case::new();
    for foreign in [false, true] {
        let mut v = view(&c);
        if foreign {
            content(&mut v).conversation.record.project_id = Uuid::new_v4();
        } else {
            content(&mut v).conversation.body.push(b' ');
        }
        let loaded = interpret(c.scope(), v).unwrap();
        held(&loaded, &c);
        assert_eq!(loaded.content, ReadState::Inconsistent);
        assert_eq!(loaded.original_body, ReadState::Available);
    }
}
#[test]
fn unavailable_or_corrupt_active_body_never_uses_latest_as_exact_original() {
    let c = Case::new();
    for mode in 0..4 {
        let mut v = view(&c);
        match mode {
            0 => v.active_request = Some(failure()),
            1 => {
                v.active_request = Some(Ok(ExactRequestRead::RecoveryRequired {
                    reason: RecoveryReason::ContentUnavailable,
                }))
            }
            2 => {
                if let ExactRequestRead::Present { body, .. } = original(&mut v) {
                    body.push(b' ');
                }
            }
            _ => {
                if let ExactRequestRead::Present { request, .. } = original(&mut v) {
                    request.identity.request_id = Uuid::new_v4();
                }
            }
        }
        let loaded = interpret(c.scope(), v).unwrap();
        held(&loaded, &c);
        assert_ne!(loaded.original_body, ReadState::Available);
        exact_missing(&loaded, &c);
        assert!(present(loaded.entry.latest()).is_some());
    }
}
#[test]
fn missing_active_metadata_keeps_content_without_claiming_empty_owner() {
    let c = Case::new();
    for mode in 0..3 {
        let mut v = view(&c);
        match mode {
            0 => v.active = failure(),
            1 => v.active = recovery(),
            _ => {
                if let Ok(ArchiveRecordRead::Present(active)) = &mut v.active {
                    active.record.project_id = Uuid::new_v4();
                }
            }
        }
        v.active_request = None;
        let loaded = interpret(c.scope(), v).unwrap();
        assert_ne!(loaded.active, ReadState::Available);
        assert!(matches!(
            loaded.entry.active(),
            WorkingLookup::NeedsExactRead
        ));
        assert_eq!(loaded.content, ReadState::Available);
        assert_eq!(loaded.original_body, ReadState::Unavailable);
    }
}
#[test]
fn foreign_top_level_scope_is_rejected_without_an_observation() {
    let c = Case::new();
    let mut v = view(&c);
    v.conversation_id = Uuid::new_v4();
    assert!(interpret(c.scope(), v).is_err());
    let mut v = view(&c);
    v.project_id = Uuid::new_v4();
    assert!(interpret(c.scope(), v).is_err());
}
#[test]
fn authenticated_empty_pointer_is_distinct_from_missing_active_metadata() {
    let c = Case::new();
    let mut v = view(&c);
    if let Ok(ArchiveRecordRead::Present(active)) = &mut v.active {
        active.record.identity = None;
    }
    v.active_request = None;
    let loaded = interpret(c.scope(), v).unwrap();
    assert_eq!(loaded.active, ReadState::Available);
    assert_eq!(loaded.original_body, ReadState::NotSelected);
    assert!(present(loaded.entry.active()).record.identity.is_none());
    assert_eq!(loaded.content, ReadState::Available);
}
#[test]
fn unexpected_body_on_empty_or_unknown_pointer_is_never_retained_as_original() {
    let c = Case::new();
    for missing in [false, true] {
        let mut v = view(&c);
        if missing {
            v.active = failure();
        } else if let Ok(ArchiveRecordRead::Present(active)) = &mut v.active {
            active.record.identity = None;
        }
        let loaded = interpret(c.scope(), v).unwrap();
        assert_eq!(loaded.original_body, ReadState::Inconsistent);
        assert!(loaded.entry.active_body.is_none());
    }
}
#[test]
fn mixed_snapshot_discards_content_and_preserves_original_owner() {
    let c = Case::new();
    for epoch in [false, true] {
        let mut v = view(&c);
        let body = content(&mut v);
        if epoch {
            body.conversation.epoch = Uuid::new_v4();
            body.latest.epoch = body.conversation.epoch;
        } else {
            body.conversation.lifecycle_revision = 1;
            body.latest.lifecycle_revision = 1;
        }
        let loaded = interpret(c.scope(), v).unwrap();
        held(&loaded, &c);
        assert_eq!(loaded.content, ReadState::Inconsistent);
        assert_eq!(loaded.original_body, ReadState::Available);
    }
}
#[test]
fn conflicting_latest_body_cannot_replace_exact_original_body() {
    let c = Case::new();
    let mut v = view(&c);
    let latest = content(&mut v).latest.turn.as_mut().unwrap();
    let mut value: Value = serde_json::from_slice(&latest.body).unwrap();
    value["prompt"] = json!("Conflicting body");
    latest.body = bytes(&value).unwrap();
    latest.record.body = body_ref(&latest.body);
    let loaded = interpret(c.scope(), v).unwrap();
    held(&loaded, &c);
    assert_eq!(loaded.content, ReadState::Inconsistent);
    assert_eq!(
        present(loaded.entry.exact(&c.identity)).prompt,
        "Original request"
    );
}
#[test]
fn retained_input_is_not_an_original_turn_even_with_a_complete_body() {
    let c = Case::new();
    let mut v = view(&c);
    if let ExactRequestRead::Present { request, .. } = original(&mut v) {
        request.provenance = RequestProvenance::RetainedInput {
            manifest_digest: "b".repeat(64),
            stage_revision: 1,
            source_digest: "c".repeat(64),
        };
    }
    let loaded = interpret(c.scope(), v).unwrap();
    held(&loaded, &c);
    assert_eq!(loaded.original_body, ReadState::Unavailable);
    exact_missing(&loaded, &c);
}
#[test]
fn oversized_original_is_refused_before_decode_without_losing_owner() {
    let c = Case::new();
    let mut v = view(&c);
    if let ExactRequestRead::Present { body, .. } = original(&mut v) {
        *body = vec![b'x'; LOAD_CANONICAL_BYTES + 1];
    }
    let loaded = interpret(c.scope(), v).unwrap();
    held(&loaded, &c);
    assert_eq!(loaded.original_body, ReadState::Unavailable);
    exact_missing(&loaded, &c);
    assert_eq!(loaded.content, ReadState::Available);
}
#[test]
fn aggregate_budget_prioritizes_original_body_and_preserves_atomic_cache_capacity() {
    let c = Case::new();
    let mut v = view(&c);
    let body = if let ExactRequestRead::Present { turn, body, .. } = original(&mut v) {
        let mut value: Value = serde_json::from_slice(body).unwrap();
        // Each body must fit the existing 8 MiB storage record bound. Two
        // maximal valid bodies plus metadata exceed the 16 MiB aggregate bound.
        value["prompt"] = json!("");
        let overhead = bytes(&value).unwrap().len();
        let maximum = codeswitch_storage::ordinary_archive::MAX_BODY_BYTES as usize;
        value["prompt"] = json!("x".repeat(maximum - overhead));
        *body = bytes(&value).unwrap();
        assert_eq!(body.len(), maximum);
        turn.body = body_ref(body);
        turn.validate().unwrap();
        body.clone()
    } else {
        unreachable!()
    };
    let latest = content(&mut v).latest.turn.as_mut().unwrap();
    latest.record.body = body_ref(&body);
    latest.body = body;
    let loaded = interpret(c.scope(), v).unwrap();
    held(&loaded, &c);
    assert_eq!(loaded.original_body, ReadState::Available);
    assert_eq!(loaded.content, ReadState::Unavailable);
    assert!(loaded.entry.canonical_bytes() <= LOAD_CANONICAL_BYTES);
    let mut set = BoundedWorkingSet::new(1, 1024 * 1024).unwrap();
    set.insert(c.entry()).unwrap();
    let before = set.canonical_bytes();
    assert!(set.insert(loaded.entry).is_err());
    assert_eq!(set.canonical_bytes(), before);
    assert_eq!(
        present(present(set.get(c.scope())).exact(&c.identity)).prompt,
        "Original request"
    );
}
