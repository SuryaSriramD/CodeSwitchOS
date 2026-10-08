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
#[test]
fn missing_conversation_and_original_never_mean_unused() {
    let c = Case::new();
    let mut set = BoundedWorkingSet::new(2, 1024 * 1024).unwrap();
    assert!(matches!(set.get(c.scope()), WorkingLookup::NeedsExactRead));
    set.insert(c.entry()).unwrap();
    let mut foreign = c.identity.clone();
    foreign.request_id = Uuid::new_v4();
    assert!(matches!(
        present(set.get(c.scope())).exact(&foreign),
        WorkingLookup::NeedsExactRead
    ));
    foreign = c.identity.clone();
    foreign.descriptor_digest = "b".repeat(64);
    assert!(matches!(
        present(set.get(c.scope())).exact(&foreign),
        WorkingLookup::NeedsExactRead
    ));
}
#[test]
fn terminal_body_keeps_independent_original_owner_and_empty_header_turns() {
    let c = Case::new();
    let e = c.entry();
    assert!(present(e.header())
        .conversation_without_turns()
        .turns
        .is_empty());
    assert_eq!(
        present(e.active()).record.identity.as_ref(),
        Some(&c.identity)
    );
    assert_eq!(present(e.exact(&c.identity)).phase, Phase::Completed);
    assert_eq!(present(e.latest()).unwrap().phase, Phase::Completed);
    let (header, latest) = present(e.baselines());
    assert_eq!(
        (
            header.revision,
            latest.turn.as_ref().unwrap().revision,
            present(e.active()).revision
        ),
        (3, 5, 2)
    );
}
#[test]
fn missing_all_content_still_keeps_exact_held_identity() {
    let c = Case::new();
    let mut o = c.observed();
    o.content = None;
    o.active_request = None;
    let e = WorkingEntry::from_observation(o).unwrap();
    assert_eq!(
        present(e.active()).record.identity.as_ref(),
        Some(&c.identity)
    );
    assert!(matches!(e.header(), WorkingLookup::NeedsExactRead));
    assert!(matches!(
        e.exact(&c.identity),
        WorkingLookup::NeedsExactRead
    ));
    assert!(matches!(
        e.is_single_turn_evaluation(&c.identity),
        WorkingLookup::NeedsExactRead
    ));
}
#[test]
fn failed_or_retained_input_active_read_cannot_fall_back_to_latest_as_exact_original() {
    let c = Case::new();
    for retained in [false, true] {
        let mut o = c.observed();
        if retained {
            if let Some(ExactRequestRead::Present { request, .. }) = &mut o.active_request {
                request.provenance = RequestProvenance::RetainedInput {
                    manifest_digest: "b".repeat(64),
                    stage_revision: 1,
                    source_digest: "c".repeat(64),
                };
            }
        } else {
            o.active_request = Some(ExactRequestRead::RecoveryRequired {
                reason: RecoveryReason::RequestNotOccupied,
            });
        }
        let e = WorkingEntry::from_observation(o).unwrap();
        assert!(matches!(
            e.exact(&c.identity),
            WorkingLookup::NeedsExactRead
        ));
        assert!(present(e.latest()).is_some());
        assert_eq!(
            present(e.active()).record.identity.as_ref(),
            Some(&c.identity)
        );
    }
}
#[test]
fn independent_active_body_survives_missing_header_and_latest() {
    let c = Case::new();
    let mut o = c.observed();
    o.content = None;
    let e = WorkingEntry::from_observation(o).unwrap();
    assert_eq!(
        present(e.exact(&c.identity)).command_id,
        c.identity.request_id.to_string()
    );
    assert!(matches!(e.baselines(), WorkingLookup::NeedsExactRead));
}
#[test]
fn single_turn_evaluation_uses_first_identity_and_exact_ordinal_not_cached_count() {
    let c = Case::new();
    assert!(present(c.entry().is_single_turn_evaluation(&c.identity)));
    let mut o = c.observed();
    let (h, l) = o.content.as_mut().unwrap();
    let mut first = c.identity.clone();
    first.request_id = Uuid::new_v4();
    first.turn_id = Uuid::new_v4();
    h.record.first_turn = Some(first.clone());
    h.record.last_turn_ordinal = 501;
    h.record.closed_through_ordinal = 501;
    l.turn.as_mut().unwrap().record.ordinal = 501;
    let e = WorkingEntry::from_observation(o).unwrap();
    assert!(!present(e.is_single_turn_evaluation(&first)));
    let mut other = c.identity.clone();
    other.turn_id = Uuid::new_v4();
    assert!(!present(c.entry().is_single_turn_evaluation(&other)));
}
#[test]
fn full_entry_and_aggregate_byte_budgets_refuse_atomically() {
    let a = Case::new();
    let b = Case::new();
    let size = a.entry().canonical_bytes();
    let mut count = BoundedWorkingSet::new(1, usize::MAX / 2).unwrap();
    count.insert(a.entry()).unwrap();
    assert!(count.insert(b.entry()).is_err());
    assert_eq!(count.len(), 1);
    assert_eq!(count.canonical_bytes(), size);
    let mut bytes = BoundedWorkingSet::new(2, size).unwrap();
    bytes.insert(a.entry()).unwrap();
    assert!(bytes.insert(b.entry()).is_err());
    assert_eq!(bytes.len(), 1);
    assert_eq!(bytes.canonical_bytes(), size);
    assert!(BoundedWorkingSet::new(0, 1).is_err());
    assert!(BoundedWorkingSet::new(1, 0).is_err());
}
#[test]
fn oversized_replacement_retains_prior_body_budget_and_pin() {
    let c = Case::new();
    let size = c.entry().canonical_bytes();
    let mut set = BoundedWorkingSet::new(1, size).unwrap();
    set.insert(c.entry()).unwrap();
    let pin = present(set.pin(c.scope()));
    let mut o = c.observed();
    let (h, _) = o.content.as_mut().unwrap();
    h.record.catalog.title = "x".repeat(1000);
    h.revision += 1;
    let mut v: Value = serde_json::from_slice(&h.body).unwrap();
    v["title"] = json!("x".repeat(1000));
    h.body = bytes(&v).unwrap();
    h.record.body = body_ref(&h.body);
    o.content.as_mut().unwrap().1.conversation_revision += 1;
    assert!(set
        .insert(WorkingEntry::from_observation(o).unwrap())
        .is_err());
    assert_eq!(set.canonical_bytes(), size);
    assert_eq!(
        present(present(set.get(c.scope())).header())
            .conversation_without_turns()
            .title,
        "Exact header"
    );
    assert!(set.evict(c.scope()).is_err());
    drop(pin);
    set.evict(c.scope()).unwrap();
    assert_eq!(set.len(), 0);
}
#[test]
fn pinned_terminal_original_cannot_be_evicted_cleared_or_replaced_by_another_owner() {
    let c = Case::new();
    let mut set = BoundedWorkingSet::new(1, 1024 * 1024).unwrap();
    set.insert(c.entry()).unwrap();
    let pin = present(set.pin(c.scope()));
    assert!(set.evict(c.scope()).is_err());
    let mut o = c.observed();
    o.active.as_mut().unwrap().record.identity = None;
    o.active.as_mut().unwrap().revision += 1;
    o.active_request = None;
    assert!(set
        .insert(WorkingEntry::from_observation(o).unwrap())
        .is_err());
    let mut o = c.observed();
    o.active = None;
    o.active_request = None;
    assert!(set
        .insert(WorkingEntry::from_observation(o).unwrap())
        .is_err());
    assert_eq!(
        present(present(set.get(c.scope())).active())
            .record
            .identity
            .as_ref(),
        Some(&c.identity)
    );
    drop(pin);
    set.evict(c.scope()).unwrap();
    assert!(matches!(set.get(c.scope()), WorkingLookup::NeedsExactRead));
}
#[test]
fn same_original_replacement_preserves_pin_and_legacy_canonical_bytes() {
    let c = Case::new();
    let mut set = BoundedWorkingSet::new(1, 1024 * 1024).unwrap();
    set.insert(c.entry()).unwrap();
    let pin = present(set.pin(c.scope()));
    let mut o = c.observed();
    let (h, l) = o.content.as_mut().unwrap();
    h.revision += 1;
    l.conversation_revision += 1;
    let expected = h.body.clone();
    set.insert(WorkingEntry::from_observation(o).unwrap())
        .unwrap();
    let e = present(set.get(c.scope()));
    assert_eq!(present(e.baselines()).0.body, expected);
    assert!(!std::str::from_utf8(&expected).unwrap().contains("settings"));
    assert!(set.evict(c.scope()).is_err());
    drop(pin);
}
#[test]
fn stale_revisions_epoch_and_changed_first_identity_refuse_without_replacement() {
    let c = Case::new();
    let mut set = BoundedWorkingSet::new(1, 1024 * 1024).unwrap();
    set.insert(c.entry()).unwrap();
    for kind in 0..4 {
        let mut o = c.observed();
        match kind {
            0 => {
                let (h, l) = o.content.as_mut().unwrap();
                h.revision -= 1;
                l.conversation_revision -= 1;
            }
            1 => {
                o.active.as_mut().unwrap().revision -= 1;
            }
            2 => {
                let epoch = Uuid::new_v4();
                let (h, l) = o.content.as_mut().unwrap();
                h.epoch = epoch;
                l.epoch = epoch;
                o.active.as_mut().unwrap().epoch = epoch;
            }
            _ => {
                let (h, l) = o.content.as_mut().unwrap();
                h.revision += 1;
                l.conversation_revision += 1;
                h.record.last_turn_ordinal = 2;
                h.record.closed_through_ordinal = 2;
                h.record.first_turn.as_mut().unwrap().turn_id = Uuid::new_v4();
                l.turn.as_mut().unwrap().record.ordinal = 2;
            }
        }
        assert!(set
            .insert(WorkingEntry::from_observation(o).unwrap())
            .is_err());
        assert_eq!(
            present(present(set.get(c.scope())).baselines()).0.revision,
            3
        );
    }
}
#[test]
fn foreign_scope_and_mixed_epoch_or_inconsistent_exact_body_are_refused() {
    let c = Case::new();
    for kind in 0..3 {
        let mut o = c.observed();
        match kind {
            0 => o.scope.project = Uuid::new_v4(),
            1 => o.active.as_mut().unwrap().epoch = Uuid::new_v4(),
            _ => {
                if let Some(ExactRequestRead::Present { body, turn, .. }) = &mut o.active_request {
                    let mut value: Value = serde_json::from_slice(body).unwrap();
                    value["prompt"] = json!("changed");
                    *body = bytes(&value).unwrap();
                    turn.body = body_ref(body);
                }
            }
        }
        assert!(WorkingEntry::from_observation(o).is_err());
    }
}

#[test]
fn temporary_content_loss_keeps_metadata_watermark_and_refuses_older_hydration() {
    let c = Case::new();
    let mut set = BoundedWorkingSet::new(1, 1024 * 1024).unwrap();
    set.insert(c.entry()).unwrap();
    let mut unavailable = c.observed();
    unavailable.content = None;
    unavailable.active = None;
    unavailable.active_request = None;
    set.insert(WorkingEntry::from_observation(unavailable).unwrap())
        .unwrap();
    assert!(matches!(
        present(set.get(c.scope())).baselines(),
        WorkingLookup::NeedsExactRead
    ));
    assert!(matches!(
        present(set.get(c.scope())).active(),
        WorkingLookup::NeedsExactRead
    ));
    for active in [false, true] {
        let mut older = c.observed();
        if active {
            older.active.as_mut().unwrap().revision -= 1;
        } else {
            let (h, l) = older.content.as_mut().unwrap();
            h.revision -= 1;
            l.conversation_revision -= 1;
        }
        assert!(set
            .insert(WorkingEntry::from_observation(older).unwrap())
            .is_err());
    }
    set.insert(c.entry()).unwrap();
    assert_eq!(
        present(present(set.get(c.scope())).baselines()).0.revision,
        3
    );
}
#[test]
fn unavailable_components_cannot_hide_epoch_conflict_between_later_partial_reads() {
    let c = Case::new();
    let mut set = BoundedWorkingSet::new(1, 1024 * 1024).unwrap();
    let mut header_only = c.observed();
    header_only.active = None;
    header_only.active_request = None;
    set.insert(WorkingEntry::from_observation(header_only).unwrap())
        .unwrap();
    let mut foreign_active = c.observed();
    foreign_active.content = None;
    foreign_active.active.as_mut().unwrap().epoch = Uuid::new_v4();
    assert!(set
        .insert(WorkingEntry::from_observation(foreign_active).unwrap())
        .is_err());
    assert!(matches!(
        present(set.get(c.scope())).active(),
        WorkingLookup::NeedsExactRead
    ));
}

#[test]
fn same_last_ordinal_cannot_change_original_identity_even_after_content_loss() {
    let c = Case::new();
    let mut first = c.identity.clone();
    first.turn_id = Uuid::new_v4();
    first.request_id = Uuid::new_v4();
    let changed = Case {
        identity: RequestIdentity {
            turn_id: Uuid::new_v4(),
            request_id: Uuid::new_v4(),
            ..c.identity.clone()
        },
        epoch: c.epoch,
    };
    let at_second = |case: &Case, revision| {
        let mut observed = case.observed();
        let (header, latest) = observed.content.as_mut().unwrap();
        header.record.first_turn = Some(first.clone());
        header.record.last_turn_ordinal = 2;
        header.record.closed_through_ordinal = 2;
        header.revision = revision;
        latest.conversation_revision = revision;
        latest.turn.as_mut().unwrap().record.ordinal = 2;
        observed.active.as_mut().unwrap().record.identity = None;
        observed.active_request = None;
        WorkingEntry::from_observation(observed).unwrap()
    };
    for unavailable in [false, true] {
        let mut set = BoundedWorkingSet::new(1, 1024 * 1024).unwrap();
        set.insert(at_second(&c, 3)).unwrap();
        if unavailable {
            set.insert(
                WorkingEntry::from_observation(WorkingObservation {
                    scope: c.scope(),
                    content: None,
                    active: None,
                    active_request: None,
                })
                .unwrap(),
            )
            .unwrap();
        }
        let retained_bytes = set.canonical_bytes();
        assert!(set.insert(at_second(&changed, 4)).is_err());
        assert_eq!(set.canonical_bytes(), retained_bytes);
    }
}
