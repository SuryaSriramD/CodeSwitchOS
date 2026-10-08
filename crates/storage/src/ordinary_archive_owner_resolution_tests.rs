use super::*;
use crate::{AuthenticatedAnchoredProjection, DirectChatWriterKeyObservation};
const ACTIVITY: &str = "project.activity.commit-head.v1";
const REGISTRY: &str = "project.activity.registry.v1";
fn activity(store: &Store, revision: u64) {
    let gate = store.dispatch_guard().unwrap();
    activity_with_dispatch(store, &gate, revision);
}
fn activity_with_dispatch(store: &Store, gate: &DispatchGuard<'_>, revision: u64) {
    let owner = application();
    store.commit_with_inventory_with_dispatch(gate,ACTIVITY,revision,&format!("fixture-activity:{}",revision+1),&json!({"registryRevision":revision+1}),&[],&[ProjectionUpdate {key:REGISTRY.into(),expected_revision:revision,value:json!({"nativePrivatePath":"private native owner path","generation":revision+1})}],&[],&CommitInventory {primary:owner.clone(),command:owner.clone(),companions:[(REGISTRY.into(),owner)].into(),events:vec![]}).unwrap();
}
fn quarantine(f: &Fixture) -> Uuid {
    let c = f.store.lock().unwrap();
    *f.quarantines
        .iter()
        .find(|id| {
            original(&c, &APP_KEY, **id).unwrap().unwrap().1.quarantine
                == Some(ArchiveBodyQuarantine::OwnerEvidenceRequired)
        })
        .unwrap()
}
fn coverage(f: &Fixture, gate: &DispatchGuard<'_>) -> ArchiveConversationCoverage {
    let mut scan = f
        .store
        .begin_archive_conversation_coverage(gate, quarantine(f))
        .unwrap();
    while let Some(page) = f
        .store
        .prepare_archive_conversation_coverage_page(gate, &scan)
        .unwrap()
    {
        f.store
            .advance_archive_conversation_coverage(gate, &mut scan, &page)
            .unwrap();
    }
    f.store
        .finish_archive_conversation_coverage(gate, scan)
        .unwrap()
}
fn captures(
    f: &Fixture,
    gate: &DispatchGuard<'_>,
) -> (
    ArchiveConversationCoverage,
    DirectChatWriterKeyObservation,
    AuthenticatedAnchoredProjection,
) {
    (
        coverage(f, gate),
        f.store.observe_direct_chat_writer_keys(gate).unwrap(),
        f.store
            .authenticated_projection_from_latest_primary_with_dispatch(gate, ACTIVITY, REGISTRY)
            .unwrap(),
    )
}
fn active(f: &Fixture, coverage: &ArchiveConversationCoverage) -> Option<ActiveTurnRecord> {
    let record = ActiveTurnRecord {
        format: INDEXED_RECORD_FORMAT,
        project_id: coverage.project_id(),
        conversation_id: coverage.conversation_id(),
        identity: None,
    };
    publication::bound_head_in(
        &f.store.lock().unwrap(),
        &APP_KEY,
        &record.key(),
        &InventoryOwnership::project(coverage.project_id().to_string()),
    )
    .unwrap()
    .map(|p| serde_json::from_value(p.projection).unwrap())
}
#[test]
fn settled_atomically_resolves_original_ledger_and_publishes_explicit_empty_active_pointer() {
    let f = Fixture::new(0, true);
    f.finish();
    activity(&f.store, 0);
    let gate = f.store.dispatch_guard().unwrap();
    let (coverage, writers, activity) = captures(&f, &gate);
    let original = request_claims::original_request_projection_in(
        &f.store.lock().unwrap(),
        &APP_KEY,
        coverage.project_id(),
        f.request.unwrap(),
    )
    .unwrap()
    .unwrap()
    .projection;
    let intent = f
        .store
        .prepare_archive_ownership_resolution(&gate, &coverage, &writers, Some(&activity))
        .unwrap();
    let receipt = f
        .store
        .resolve_archive_owner_quarantine(
            &gate,
            &intent,
            &coverage,
            &writers,
            Some(&activity),
            |c, w, a| {
                assert_eq!(c.coverage_digest(), coverage.coverage_digest());
                assert!(w.keys().is_empty());
                assert_eq!(a.unwrap().projection(), activity.projection());
                Ok(ArchiveOwnershipDecision::Settled)
            },
        )
        .unwrap();
    assert!(!receipt.publication.receipt.duplicate);
    assert_eq!(receipt.outcome, ArchiveOwnershipOutcome::Settled);
    assert_eq!(active(&f, &coverage).unwrap().identity, None);
    let ledger = f
        .store
        .read_archive_quarantine_accounting(&gate, quarantine(&f))
        .unwrap()
        .unwrap();
    assert_eq!(
        ledger.latest_resolution.unwrap().publication_id,
        intent.publication_id()
    );
    let clear = f
        .store
        .read_archive_scoped_blockers(
            &gate,
            ArchiveBlockerQuery::ProjectCleanup {
                project_id: Uuid::new_v4(),
            },
        )
        .unwrap();
    assert!(!clear.is_blocked());
    assert_eq!(
        request_claims::original_request_projection_in(
            &f.store.lock().unwrap(),
            &APP_KEY,
            coverage.project_id(),
            f.request.unwrap()
        )
        .unwrap()
        .unwrap()
        .projection,
        original
    );
    assert!(publication::activation(&f.store.lock().unwrap()).is_err());
    let protected = original_at(
        &f.store.lock().unwrap(),
        &APP_KEY,
        receipt.publication.receipt.revision,
    )
    .unwrap()
    .0
    .projection
    .to_string();
    assert!(!protected.contains("private native owner path"));
    assert!(!protected.contains("source-only private prompt"));
}
#[test]
fn terminal_or_missing_body_does_not_erase_authenticated_original_active_identity() {
    let f = Fixture::new(0, true);
    f.finish();
    activity(&f.store, 0);
    let gate = f.store.dispatch_guard().unwrap();
    let (coverage, writers, activity) = captures(&f, &gate);
    let request = f.request.unwrap();
    let intent = f
        .store
        .prepare_archive_ownership_resolution(&gate, &coverage, &writers, Some(&activity))
        .unwrap();
    f.store
        .resolve_archive_owner_quarantine(
            &gate,
            &intent,
            &coverage,
            &writers,
            Some(&activity),
            |_, _, _| Ok(ArchiveOwnershipDecision::OneOriginalOwner(request)),
        )
        .unwrap();
    let id = active(&f, &coverage).unwrap().identity.unwrap();
    assert_eq!(id.request_id, request);
    assert!(publication::bound_head_in(
        &f.store.lock().unwrap(),
        &APP_KEY,
        &id.turn_key(),
        &InventoryOwnership::project(id.project_id.to_string())
    )
    .unwrap()
    .is_none());
    let prior = f.store.latest_command_id(KEY).unwrap();
    let replay = f
        .store
        .resolve_archive_owner_quarantine(
            &gate,
            &intent,
            &coverage,
            &writers,
            Some(&activity),
            |_, _, _| panic!("original retry must not classify or republish"),
        )
        .unwrap();
    assert!(replay.publication.receipt.duplicate);
    assert_eq!(f.store.latest_command_id(KEY).unwrap(), prior);
}
#[test]
fn unknown_keeps_global_blocker_and_narrowing_requires_complete_native_callback() {
    let f = Fixture::new(0, true);
    f.finish();
    activity(&f.store, 0);
    let gate = f.store.dispatch_guard().unwrap();
    let (first, writers, activity) = captures(&f, &gate);
    let intent = f
        .store
        .prepare_archive_ownership_resolution(&gate, &first, &writers, Some(&activity))
        .unwrap();
    f.store
        .resolve_archive_owner_quarantine(
            &gate,
            &intent,
            &first,
            &writers,
            Some(&activity),
            |_, _, _| Ok(ArchiveOwnershipDecision::Unknown),
        )
        .unwrap();
    assert!(active(&f, &first).is_none());
    assert!(f
        .store
        .read_archive_scoped_blockers(
            &gate,
            ArchiveBlockerQuery::ProjectCleanup {
                project_id: Uuid::new_v4()
            }
        )
        .unwrap()
        .is_blocked());
    let next = coverage(&f, &gate);
    let intent = f
        .store
        .prepare_archive_ownership_resolution(&gate, &next, &writers, Some(&activity))
        .unwrap();
    f.store
        .resolve_archive_owner_quarantine(
            &gate,
            &intent,
            &next,
            &writers,
            Some(&activity),
            |_, _, _| Ok(ArchiveOwnershipDecision::BlockedInConversation),
        )
        .unwrap();
    assert!(active(&f, &next).is_none());
    assert!(!f
        .store
        .read_archive_scoped_blockers(
            &gate,
            ArchiveBlockerQuery::ProjectCleanup {
                project_id: Uuid::new_v4()
            }
        )
        .unwrap()
        .is_blocked());
    let value = f
        .store
        .read_archive_quarantine_accounting(&gate, quarantine(&f))
        .unwrap()
        .unwrap();
    assert_eq!(
        value.scope,
        ArchiveBlockerScope::Conversation {
            project_id: next.project_id(),
            conversation_id: next.conversation_id()
        }
    );
}
#[test]
fn missing_activity_cannot_be_promoted_and_unknown_request_cannot_be_active() {
    let f = Fixture::new(0, true);
    f.finish();
    activity(&f.store, 0);
    let gate = f.store.dispatch_guard().unwrap();
    let (coverage, writers, activity) = captures(&f, &gate);
    let before = f.store.latest_command_id(KEY).unwrap();
    let intent = f
        .store
        .prepare_archive_ownership_resolution(&gate, &coverage, &writers, None)
        .unwrap();
    assert!(f
        .store
        .resolve_archive_owner_quarantine(&gate, &intent, &coverage, &writers, None, |_, _, _| Ok(
            ArchiveOwnershipDecision::Settled
        ))
        .is_err());
    let intent = f
        .store
        .prepare_archive_ownership_resolution(&gate, &coverage, &writers, Some(&activity))
        .unwrap();
    assert!(f
        .store
        .resolve_archive_owner_quarantine(
            &gate,
            &intent,
            &coverage,
            &writers,
            Some(&activity),
            |_, _, _| Ok(ArchiveOwnershipDecision::OneOriginalOwner(Uuid::new_v4()))
        )
        .is_err());
    assert_eq!(f.store.latest_command_id(KEY).unwrap(), before);
    assert!(active(&f, &coverage).is_none());
}
#[test]
fn owner_resolution_faults_rollback_or_recover_original_after_lost_ack() {
    use observation::CommitBoundary::*;
    for boundary in [
        TransactionOpened,
        EventStaged,
        EventsStaged,
        ProjectionStaged,
        BeforeCommit,
        Committed,
    ] {
        let f = Fixture::new(0, true);
        f.finish();
        activity(&f.store, 0);
        let gate = f.store.dispatch_guard().unwrap();
        let (coverage, writers, activity) = captures(&f, &gate);
        let intent = f
            .store
            .prepare_archive_ownership_resolution(&gate, &coverage, &writers, Some(&activity))
            .unwrap();
        let before = f.store.latest_command_id(KEY).unwrap();
        assert!(f
            .store
            .resolve_archive_owner_quarantine_observed(
                &gate,
                &intent,
                &coverage,
                &writers,
                Some(&activity),
                |_, _, _| Ok(ArchiveOwnershipDecision::Settled),
                |seen| if seen == boundary {
                    Err(Error::InvalidInput)
                } else {
                    Ok(())
                }
            )
            .is_err());
        if boundary != Committed {
            assert_eq!(f.store.latest_command_id(KEY).unwrap(), before);
            assert!(active(&f, &coverage).is_none());
        }
        let result = f
            .store
            .resolve_archive_owner_quarantine(
                &gate,
                &intent,
                &coverage,
                &writers,
                Some(&activity),
                |_, _, _| {
                    assert_ne!(boundary, Committed);
                    Ok(ArchiveOwnershipDecision::Settled)
                },
            )
            .unwrap();
        assert_eq!(result.publication.receipt.duplicate, boundary == Committed);
        assert!(active(&f, &coverage).unwrap().identity.is_none());
        assert!(f
            .store
            .read_archive_quarantine_accounting(&gate, quarantine(&f))
            .unwrap()
            .unwrap()
            .latest_resolution
            .is_some());
    }
}
#[test]
fn changed_native_bytes_and_project_deletion_refuse_before_callback_or_pointer_change() {
    for deleting in [false, true] {
        let f = Fixture::new(0, true);
        f.finish();
        activity(&f.store, 0);
        let gate = f.store.dispatch_guard().unwrap();
        let (coverage, writers, anchor) = captures(&f, &gate);
        let intent = f
            .store
            .prepare_archive_ownership_resolution(&gate, &coverage, &writers, Some(&anchor))
            .unwrap();
        if deleting {
            f.store.commit_with_inventory_with_dispatch(&gate,&format!("project.lifecycle.v1.{}",coverage.project_id()),0,"delete-before-resolution",&json!({"schema_version":1,"project_id":coverage.project_id(),"generation":1,"state":"deleting"}),&[],&[],&[],&CommitInventory::project(&coverage.project_id().to_string(),0)).unwrap();
        } else {
            f.store
                .lock()
                .unwrap()
                .execute(
                    "UPDATE projections SET value_json='{}' WHERE projection_key=?1",
                    [REGISTRY],
                )
                .unwrap();
        }
        let before = f.store.latest_command_id(KEY).unwrap();
        assert!(f
            .store
            .resolve_archive_owner_quarantine(
                &gate,
                &intent,
                &coverage,
                &writers,
                Some(&anchor),
                |_, _, _| panic!("stale observation must fail before classification")
            )
            .is_err());
        assert_eq!(f.store.latest_command_id(KEY).unwrap(), before);
        assert!(active(&f, &coverage).is_none());
    }
}
#[test]
fn exact_resolution_survives_reopen_and_ledger_refuses_missing_original_receipt() {
    let f = Fixture::new(0, true);
    f.finish();
    activity(&f.store, 0);
    let publication = {
        let gate = f.store.dispatch_guard().unwrap();
        let (coverage, writers, activity) = captures(&f, &gate);
        let intent = f
            .store
            .prepare_archive_ownership_resolution(&gate, &coverage, &writers, Some(&activity))
            .unwrap();
        f.store
            .resolve_archive_owner_quarantine(
                &gate,
                &intent,
                &coverage,
                &writers,
                Some(&activity),
                |_, _, _| Ok(ArchiveOwnershipDecision::Settled),
            )
            .unwrap();
        intent.publication_id()
    };
    let original_quarantine = quarantine(&f);
    let path = f.dir.path().join("blockers.db");
    drop(f.store);
    let store = Store::open(&path, &APP_KEY).unwrap();
    let gate = store.dispatch_guard().unwrap();
    assert_eq!(
        store
            .read_archive_ownership_resolution(&gate, publication)
            .unwrap()
            .unwrap()
            .outcome,
        ArchiveOwnershipOutcome::Settled
    );
    {
        let c = store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        c.execute(
            "DELETE FROM commands WHERE command_id=?1",
            [publication.to_string()],
        )
        .unwrap();
    }
    assert!(store
        .read_archive_ownership_resolution(&gate, publication)
        .is_err());
    assert!(store
        .read_archive_quarantine_accounting(&gate, original_quarantine)
        .is_err());
}
#[test]
fn new_native_audit_can_widen_resolved_quarantine_without_replaying_old_result() {
    let f = Fixture::new(0, true);
    f.finish();
    activity(&f.store, 0);
    let gate = f.store.dispatch_guard().unwrap();
    let (first, writers, anchor) = captures(&f, &gate);
    let first_intent = f
        .store
        .prepare_archive_ownership_resolution(&gate, &first, &writers, Some(&anchor))
        .unwrap();
    f.store
        .resolve_archive_owner_quarantine(
            &gate,
            &first_intent,
            &first,
            &writers,
            Some(&anchor),
            |_, _, _| Ok(ArchiveOwnershipDecision::Settled),
        )
        .unwrap();
    activity_with_dispatch(&f.store, &gate, 1);
    let (next, next_writers, next_anchor) = captures(&f, &gate);
    let next_intent = f
        .store
        .prepare_archive_ownership_resolution(&gate, &next, &next_writers, Some(&next_anchor))
        .unwrap();
    f.store
        .resolve_archive_owner_quarantine(
            &gate,
            &next_intent,
            &next,
            &next_writers,
            Some(&next_anchor),
            |_, _, _| Ok(ArchiveOwnershipDecision::Unknown),
        )
        .unwrap();
    let query = ArchiveBlockerQuery::ProjectCleanup {
        project_id: Uuid::new_v4(),
    };
    assert_eq!(
        f.store
            .read_archive_scoped_blockers(&gate, query.clone())
            .unwrap()
            .unresolved_count(),
        1
    );
    let latest = f.store.latest_command_id(KEY).unwrap();
    let old = f
        .store
        .resolve_archive_owner_quarantine(
            &gate,
            &first_intent,
            &first,
            &writers,
            Some(&anchor),
            |_, _, _| panic!("old result must remain historical"),
        )
        .unwrap();
    assert_eq!(old.outcome, ArchiveOwnershipOutcome::Settled);
    assert!(old.publication.receipt.duplicate);
    assert_eq!(f.store.latest_command_id(KEY).unwrap(), latest);
    assert_eq!(
        f.store
            .read_archive_scoped_blockers(&gate, query)
            .unwrap()
            .unresolved_count(),
        1
    );
    let current = f
        .store
        .read_archive_quarantine_accounting(&gate, quarantine(&f))
        .unwrap()
        .unwrap();
    assert_eq!(
        current.latest_resolution.unwrap().outcome,
        ArchiveOwnershipOutcome::Unknown
    );
}
#[test]
fn second_intent_on_same_old_snapshot_cannot_overwrite_first_publication() {
    let f = Fixture::new(0, true);
    f.finish();
    activity(&f.store, 0);
    let gate = f.store.dispatch_guard().unwrap();
    let (coverage, writers, anchor) = captures(&f, &gate);
    let first = f
        .store
        .prepare_archive_ownership_resolution(&gate, &coverage, &writers, Some(&anchor))
        .unwrap();
    let second = f
        .store
        .prepare_archive_ownership_resolution(&gate, &coverage, &writers, Some(&anchor))
        .unwrap();
    f.store
        .resolve_archive_owner_quarantine(
            &gate,
            &first,
            &coverage,
            &writers,
            Some(&anchor),
            |_, _, _| Ok(ArchiveOwnershipDecision::Settled),
        )
        .unwrap();
    let before = f.store.latest_command_id(KEY).unwrap();
    assert!(f
        .store
        .resolve_archive_owner_quarantine(
            &gate,
            &second,
            &coverage,
            &writers,
            Some(&anchor),
            |_, _, _| panic!("stale root must reject before callback")
        )
        .is_err());
    assert_eq!(f.store.latest_command_id(KEY).unwrap(), before);
    assert!(f
        .store
        .read_archive_ownership_resolution(&gate, second.publication_id())
        .unwrap()
        .is_none());
    assert!(active(&f, &coverage).unwrap().identity.is_none());
}
