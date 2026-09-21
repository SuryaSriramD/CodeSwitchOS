//! Real encrypted artifact/dependency receipts and original synthetic filesystem
//! owners. No provider process, native qualification or inferred validation.
use super::*;
use crate::execution::ExecutionAuthority;
use crate::supervisor_instructions::SupervisorInstructionService;
use crate::supervisor_review_selection::{
    SupervisorReviewSelectionPage, SupervisorReviewSelectionRequest,
};
use crate::supervisor_triggers::{
    self as triggers, CoalesceSupervisorTriggers, SupervisorTriggerCoalescingReceipt,
    SupervisorTriggerReason as Reason, SupervisorTriggerService,
};
use crate::team_inbox::{InboxRecipient, InboxRole};

fn recipient(f: &Fixture) -> InboxRecipient {
    inbox(f)
        .recipients(&f.session, team_id(f))
        .unwrap()
        .recipients
        .into_iter()
        .find(|r| r.role == InboxRole::Supervisor)
        .unwrap()
}
fn trigger_service(f: &Fixture) -> SupervisorTriggerService<'_> {
    SupervisorTriggerService::new(&f.service.store)
}
fn request(f: &Fixture, max_scan: u64) -> CoalesceSupervisorTriggers {
    let recipient = recipient(f);
    CoalesceSupervisorTriggers {
        command_id: Uuid::new_v4().to_string(),
        expected_revision: trigger_service(f).progress(&recipient).unwrap().revision,
        expected_team_revision: PlanRegistry::new(&f.service.store)
            .snapshot(team_id(f))
            .unwrap()
            .unwrap()
            .revision,
        recipient,
        max_scan,
    }
}
fn coalesce(f: &Fixture, max_scan: u64) -> SupervisorTriggerCoalescingReceipt {
    trigger_service(f)
        .coalesce(&f.session, &request(f, max_scan))
        .unwrap()
}
fn ingest_all(f: &Fixture) {
    for _ in 0..64 {
        let result = reconcile(f, 16).unwrap();
        if !result.has_more {
            return;
        }
    }
    panic!("bounded fixture ingestion did not settle");
}
fn scan_key(recipient: &InboxRecipient) -> String {
    format!(
        "supervisor.trigger.scan.v1:{:x}",
        Sha256::digest(serde_json::to_vec(recipient).unwrap())
    )
}
fn marker(f: &Fixture) -> serde_json::Value {
    f.service
        .store
        .load_projection(&scan_key(&recipient(f)))
        .unwrap()
        .unwrap()
        .value["dependencyBackfill"]
        .clone()
}
fn all_evidence(f: &Fixture) -> Vec<crate::supervisor_triggers::SupervisorTriggerEvidence> {
    let service = trigger_service(f);
    let recipient = recipient(f);
    let mut after = 0;
    let mut result = vec![];
    loop {
        let page = service.list(&recipient, after, 16).unwrap();
        for view in page.entries {
            result.extend(view.trigger.evidence);
        }
        if let Some(next) = page.next_after {
            after = next;
        } else {
            break;
        }
    }
    result.sort_by_key(|e| e.sequence);
    result
}
fn select_page(f: &Fixture) -> SupervisorReviewSelectionPage {
    f.service
        .supervisor_review_selection(
            &f.session,
            &SupervisorReviewSelectionRequest {
                selection: f.requests[0].selection.clone(),
                expected_team_revision: request(f, 64).expected_team_revision,
                cursor: None,
                limit: 16,
            },
        )
        .unwrap()
}
fn legacy_drain(
    f: &Fixture,
) -> (
    CoalesceSupervisorTriggers,
    SupervisorTriggerCoalescingReceipt,
) {
    let mut last = None;
    for _ in 0..64 {
        let req = request(f, 64);
        let receipt =
            triggers::with_legacy_classifier(|| trigger_service(f).coalesce(&f.session, &req))
                .unwrap();
        let done = !receipt.progress.has_more;
        last = Some((req, receipt));
        if done {
            break;
        }
    }
    let pair = last.unwrap();
    assert!(!pair.1.progress.has_more);
    assert!(pair.1.created.is_none());
    pair
}

#[test]
fn all_five_dependency_changes_reach_exact_review_selection_without_execution_authority() {
    let f = Fixture::with_dependency(true);
    let versions = producer(&f, 2);
    let first = select(&f, &versions[0]);
    let superseded = second_select(&f, &first, &versions[1]);
    let reaffirmed = second_select(&f, &superseded, &versions[1]);
    let withdrawn = change(&f, &reaffirmed, false);
    let selected_again = second_select(&f, &withdrawn, &versions[1]);
    let invalidated = change(&f, &selected_again, true);
    ingest_all(&f);
    let entries = dependency_entries(&f, None);
    assert_eq!(entries.len(), 6);
    let execution = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    let decisions = serde_json::to_value(
        SupervisorInstructionService::new(&f.service.store)
            .progress(&recipient(&f))
            .unwrap(),
    )
    .unwrap();
    let receipt = coalesce(&f, 64);
    let trigger = receipt.created.as_ref().unwrap();
    assert_eq!(
        trigger
            .evidence
            .iter()
            .map(|e| e.reason.clone())
            .collect::<Vec<_>>(),
        vec![
            Reason::RequiredInputSelectedObserved,
            Reason::SelectedProducerSupersededObserved,
            Reason::DependencySelectionReaffirmedObserved,
            Reason::RequiredInputWithdrawnObserved,
            Reason::DependencySelectionReaffirmedObserved,
            Reason::RequiredInputInvalidatedObserved,
        ]
    );
    for (e, entry) in trigger.evidence.iter().zip(&entries) {
        assert_eq!(
            (e.sequence, &e.update_id, &e.source),
            (
                entry.sequence,
                &entry.update.update_id,
                &entry.update.source
            )
        );
        assert_eq!(entry.update.evidence_kind, crate::EvidenceKind::Observed);
    }
    let page = select_page(&f);
    assert_eq!(page.entries.len(), 1);
    assert_eq!(page.entries[0].evidence, trigger.evidence);
    assert_eq!(
        page.entries[0].unresolved_sequences,
        entries.iter().map(|e| e.sequence).collect::<Vec<_>>()
    );
    assert!(page.read_only);
    assert!(!page.execution_available);
    assert!(!trigger.execution_available);
    assert!(page.entries[0].latest_attempt.is_none());
    assert_eq!(
        ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap(),
        execution
    );
    assert_eq!(
        serde_json::to_value(
            SupervisorInstructionService::new(&f.service.store)
                .progress(&recipient(&f))
                .unwrap()
        )
        .unwrap(),
        decisions
    );
    assert_selected(&f, &invalidated, false);
    assert!(coalesce(&f, 64).created.is_none());
    // Emit only real serializer bytes, after every assertion. This is consumer
    // contract evidence, explicitly separate from production native authority.
    if let Some(output) = std::env::var_os("CODESWITCH_DEPENDENCY_TRIGGER_WIRE") {
        let wire = serde_json::json!({
            "provenance":"encrypted-dependency-receipts-synthetic-filesystem-no-native-provider",
            "nativeQualification":false,"executionAvailable":false,
            "plan":f.service.production_plan_snapshot().unwrap(),"request":page.request,
            "page":page,"receipt":receipt,"dependencyEntries":entries,
        });
        fs::write(output, serde_json::to_vec_pretty(&wire).unwrap()).unwrap();
    }
}

#[test]
fn unselected_publications_and_declared_user_plan_do_not_fabricate_dependency_triggers() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 2);
    ingest_all(&f);
    let empty = coalesce(&f, 64);
    assert!(empty.created.is_none());
    assert!(dependency_entries(&f, None).is_empty());
    let chosen = select(&f, &a[0]);
    ingest_all(&f);
    let first = coalesce(&f, 64).created.unwrap();
    assert_eq!(first.evidence.len(), 1);
    assert_eq!(
        first.evidence[0].reason,
        Reason::RequiredInputSelectedObserved
    );
    assert!(coalesce(&f, 64).created.is_none());
    assert_selected(&f, &chosen, true);
}

#[test]
fn legacy_skipped_dependency_is_backfilled_by_real_pump_without_a_new_edge_command() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1);
    let selected = select(&f, &a[0]);
    ingest_all(&f);
    let (old_request, old) = legacy_drain(&f);
    let old_proof = f
        .service
        .store
        .load_command_evidence(&scan_key(&old_request.recipient), &old_request.command_id)
        .unwrap()
        .unwrap();
    assert!(old_proof.projection.get("dependencyBackfill").is_none());
    let events = f
        .service
        .store
        .replay(
            &dependencies::event_domain(selected.record.edge_id),
            0,
            1000,
        )
        .unwrap();
    let queue = inbox(&f).context_queued(&recipient(&f)).unwrap();
    let mut scan = crate::team_inbox_pump::TeamInboxScan::default();
    for _ in 0..8 {
        let polled = f.service.poll_team_inboxes(&f.session, &mut scan).unwrap();
        assert!(polled.issues.is_empty());
        assert!(!polled.execution_available);
        if trigger_service(&f)
            .progress(&recipient(&f))
            .unwrap()
            .trigger_count
            == 1
        {
            break;
        }
    }
    let new = trigger_service(&f).progress(&recipient(&f)).unwrap();
    assert_eq!(new.scanned_through, queue);
    assert_eq!(new.trigger_count, 1);
    assert!(!new.has_more);
    assert_eq!(all_evidence(&f).len(), 1);
    let retry = trigger_service(&f)
        .coalesce(&f.session, &old_request)
        .unwrap();
    assert!(retry.duplicate);
    assert_eq!(retry.progress, old.progress);
    assert_eq!(retry.coverage, old.coverage);
    assert!(retry.created.is_none());
    assert_eq!(
        f.service
            .store
            .load_command_evidence(&scan_key(&old_request.recipient), &old_request.command_id)
            .unwrap()
            .unwrap(),
        old_proof
    );
    assert_eq!(
        f.service
            .store
            .replay(
                &dependencies::event_domain(selected.record.edge_id),
                0,
                1000
            )
            .unwrap(),
        events
    );
    assert_eq!(inbox(&f).context_queued(&recipient(&f)).unwrap(), queue);
}

#[test]
fn max_one_scan_alternates_legacy_and_fresh_positions_and_never_starves_new_arrivals() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1);
    let mut selected = select(&f, &a[0]);
    for _ in 0..5 {
        selected = second_select(&f, &selected, &a[0]);
    }
    ingest_all(&f);
    let (_, old) = legacy_drain(&f);
    let upper = old.progress.scanned_through;
    selected = second_select(&f, &selected, &a[0]);
    ingest_all(&f);
    let first = coalesce(&f, 1);
    assert_eq!(first.progress.scanned_through, upper);
    assert!(first.progress.has_more);
    assert_eq!(
        marker(&f),
        serde_json::json!({"through":1,"upper":upper,"next":"fresh"})
    );
    let second = coalesce(&f, 1);
    assert_eq!(second.progress.scanned_through, upper + 1);
    assert_eq!(
        second.created.unwrap().evidence[0].source.command_id,
        selected.source.command_id
    );
    assert_eq!(marker(&f)["through"], 1);
    assert_eq!(marker(&f)["next"], "backfill");
    selected = second_select(&f, &selected, &a[0]);
    ingest_all(&f);
    let third = coalesce(&f, 1);
    assert_eq!(third.progress.scanned_through, upper + 1);
    assert_eq!(marker(&f)["through"], 2);
    let fourth = coalesce(&f, 1);
    assert_eq!(fourth.progress.scanned_through, upper + 2);
    assert_eq!(
        fourth.created.unwrap().evidence[0].source.command_id,
        selected.source.command_id
    );
    for _ in 0..64 {
        if !coalesce(&f, 1).progress.has_more {
            break;
        }
    }
    let evidence = all_evidence(&f);
    assert_eq!(evidence.len(), 8);
    assert!(evidence.windows(2).all(|p| p[0].sequence < p[1].sequence));
    assert!(
        !trigger_service(&f)
            .progress(&recipient(&f))
            .unwrap()
            .has_more
    );
}

#[test]
fn shared_evidence_cap_bounds_both_lanes_and_sorts_new_before_old_visits() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1);
    let mut selected = select(&f, &a[0]);
    for _ in 0..68 {
        selected = second_select(&f, &selected, &a[0]);
    }
    ingest_all(&f);
    let (_, old) = legacy_drain(&f);
    assert!(old.progress.scanned_through > 64);
    for _ in 0..3 {
        selected = second_select(&f, &selected, &a[0]);
    }
    ingest_all(&f);
    // First old position is the approved plan. Persist next=fresh so this next
    // call actually visits a new dependency before earlier dependency positions.
    coalesce(&f, 1);
    let before = marker(&f);
    let start = trigger_service(&f).progress(&recipient(&f)).unwrap();
    let batch = coalesce(&f, 64);
    let after = marker(&f);
    let created = batch.created.unwrap();
    assert_eq!(created.evidence.len(), 16);
    assert!(created
        .evidence
        .windows(2)
        .all(|p| p[0].sequence < p[1].sequence));
    let spent = after["through"].as_u64().unwrap() - before["through"].as_u64().unwrap()
        + batch.progress.scanned_through
        - start.scanned_through;
    assert!(spent <= 64);
    assert!(batch.progress.has_more);
    assert!(created
        .evidence
        .iter()
        .any(|e| e.sequence > old.progress.scanned_through));
    for _ in 0..16 {
        if !coalesce(&f, 64).progress.has_more {
            break;
        }
    }
    let all = all_evidence(&f);
    assert_eq!(all.len(), 72);
    assert!(all.windows(2).all(|p| p[0].sequence < p[1].sequence));
}

#[test]
fn dependency_backfill_before_commit_rolls_back_head_positions_and_membership_together() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1);
    select(&f, &a[0]);
    ingest_all(&f);
    legacy_drain(&f);
    let req = request(&f, 64);
    let before = trigger_service(&f).progress(&req.recipient).unwrap();
    let failed =
        triggers::with_scan_commit_fault(codeswitch_storage::CommitBoundary::BeforeCommit, || {
            trigger_service(&f).coalesce(&f.session, &req)
        });
    assert!(matches!(failed, Err(Error::Persistence(_))));
    assert_eq!(
        trigger_service(&f).progress(&req.recipient).unwrap(),
        before
    );
    assert!(all_evidence(&f).is_empty());
    assert!(f
        .service
        .store
        .load_command_evidence(&scan_key(&req.recipient), &req.command_id)
        .unwrap()
        .is_none());
    let committed = trigger_service(&f).coalesce(&f.session, &req).unwrap();
    assert_eq!(committed.created.unwrap().evidence.len(), 1);
    assert!(
        trigger_service(&f)
            .coalesce(&f.session, &req)
            .unwrap()
            .duplicate
    );
    assert_eq!(all_evidence(&f).len(), 1);
}

#[test]
fn dependency_backfill_lost_commit_ack_and_reopened_original_command_preserve_one_membership() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1);
    select(&f, &a[0]);
    ingest_all(&f);
    legacy_drain(&f);
    let req = request(&f, 64);
    let recovered =
        triggers::with_scan_commit_fault(codeswitch_storage::CommitBoundary::Committed, || {
            trigger_service(&f).coalesce(&f.session, &req)
        })
        .unwrap();
    assert!(recovered.duplicate);
    let trigger = recovered.created.unwrap();
    let second = Store::open(&f.database, &KEY).unwrap();
    let service = SupervisorTriggerService::new(&second);
    let ack = service.coalesce(&f.session, &req).unwrap();
    assert!(ack.duplicate);
    assert_eq!(ack.created, Some(trigger));
    assert_eq!(
        service.list(&req.recipient, 0, 16).unwrap().entries.len(),
        1
    );
    assert_eq!(all_evidence(&f).len(), 1);
}

#[test]
fn competing_encrypted_connections_backfill_one_original_scan_and_one_trigger() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1);
    select(&f, &a[0]);
    ingest_all(&f);
    legacy_drain(&f);
    let req = request(&f, 64);
    let one = Store::open(&f.database, &KEY).unwrap();
    let two = Store::open(&f.database, &KEY).unwrap();
    let barrier = std::sync::Barrier::new(2);
    let (a, b) = std::thread::scope(|s| {
        let a = s.spawn(|| {
            barrier.wait();
            SupervisorTriggerService::new(&one).coalesce(&f.session, &req)
        });
        let b = s.spawn(|| {
            barrier.wait();
            SupervisorTriggerService::new(&two).coalesce(&f.session, &req)
        });
        (a.join().unwrap().unwrap(), b.join().unwrap().unwrap())
    });
    assert_eq!(a.progress, b.progress);
    assert_eq!(a.created, b.created);
    assert_eq!(all_evidence(&f).len(), 1);
}

#[test]
fn missing_original_or_previous_dependency_receipt_blocks_fresh_and_saved_trigger_reads() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1);
    let first = select(&f, &a[0]);
    let second = second_select(&f, &first, &a[0]);
    ingest_all(&f);
    for missing in [
        first.record.command.command_id,
        second.record.command.command_id,
    ] {
        let key = dependencies::edge_key(first.record.edge_id);
        let saved = f.service.store.load_projection(&key).unwrap();
        let _reset = ProjectionOverride::set(key, saved);
        dependencies::hooks::MISSING_RECEIPT.set(Some(missing));
        assert!(trigger_service(&f)
            .coalesce(&f.session, &request(&f, 64))
            .is_err());
        assert_eq!(
            trigger_service(&f)
                .progress(&recipient(&f))
                .unwrap()
                .revision,
            0
        );
    }
    let trigger = coalesce(&f, 64).created.unwrap();
    for missing in [
        first.record.command.command_id,
        second.record.command.command_id,
    ] {
        let key = dependencies::edge_key(first.record.edge_id);
        let saved = f.service.store.load_projection(&key).unwrap();
        let _reset = ProjectionOverride::set(key, saved);
        dependencies::hooks::MISSING_RECEIPT.set(Some(missing));
        assert!(trigger_service(&f).trigger(&trigger.trigger_id).is_err());
        assert!(f
            .service
            .supervisor_review_selection(
                &f.session,
                &SupervisorReviewSelectionRequest {
                    selection: f.requests[0].selection.clone(),
                    expected_team_revision: request(&f, 64).expected_team_revision,
                    cursor: None,
                    limit: 16
                }
            )
            .is_err());
    }
    assert_eq!(
        trigger_service(&f).trigger(&trigger.trigger_id).unwrap(),
        Some(trigger)
    );
}

#[test]
fn shaped_or_foreign_dependency_entry_cannot_bypass_original_typed_route_authentication() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1);
    select(&f, &a[0]);
    ingest_all(&f);
    let entry = dependency_entries(&f, None).remove(0);
    assert!(
        crate::team_inbox::dependency::authenticated_change_kind(&f.service.store, &entry)
            .unwrap()
            .is_some()
    );
    let mut wrong = entry.clone();
    wrong.update.detail = "{\"kind\":\"requiredInputInvalidated\"}".into();
    assert!(
        crate::team_inbox::dependency::authenticated_change_kind(&f.service.store, &wrong).is_err()
    );
    let mut wrong = entry.clone();
    wrong.recipient.generation += 1;
    assert!(
        crate::team_inbox::dependency::authenticated_change_kind(&f.service.store, &wrong).is_err()
    );
    let mut wrong = entry;
    wrong.update.evidence_kind = crate::EvidenceKind::Validated;
    assert!(
        crate::team_inbox::dependency::authenticated_change_kind(&f.service.store, &wrong).is_err()
    );
    assert_eq!(
        trigger_service(&f)
            .progress(&recipient(&f))
            .unwrap()
            .revision,
        0
    );
}

#[test]
fn dependency_trigger_does_not_restore_invalidated_original_consumer_or_change_its_pin() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1);
    let selected = select(&f, &a[0]);
    with_dependent(
        &f,
        &selected,
        &VolumeOperationOptions::default(),
        |owner, _| {
            let original = complete(owner);
            change(&f, &selected, true);
            ingest_all(&f);
            assert!(owner.execution().is_err());
            let evidence = coalesce(&f, 64).created.unwrap().evidence;
            assert_eq!(
                evidence.last().unwrap().reason,
                Reason::RequiredInputInvalidatedObserved
            );
            assert!(owner.execution().is_err());
            assert_eq!(
                serde_json::to_value(owner.progress().record.unwrap()).unwrap(),
                serde_json::to_value(original).unwrap()
            );
            assert_eq!(
                SupervisorInstructionService::new(&f.service.store)
                    .progress(&recipient(&f))?
                    .revision,
                0
            );
            Ok(())
        },
    )
    .unwrap();
}

#[test]
fn core_restart_preserves_dependency_history_but_refuses_original_fresh_scan_owner() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1);
    select(&f, &a[0]);
    ingest_all(&f);
    let trigger = coalesce(&f, 64).created.unwrap();
    let old = request(&f, 64);
    let reopened = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
    let session = reopened.begin_execution_lifecycle().unwrap();
    assert!(trigger_service(&f).coalesce(&f.session, &old).is_err());
    let historical = SupervisorTriggerService::new(&reopened.store)
        .trigger(&trigger.trigger_id)
        .unwrap()
        .unwrap();
    assert_eq!(historical, trigger);
    let fresh = CoalesceSupervisorTriggers {
        command_id: Uuid::new_v4().to_string(),
        ..old
    };
    let idle = SupervisorTriggerService::new(&reopened.store)
        .coalesce(&session, &fresh)
        .unwrap();
    assert!(idle.created.is_none());
}

#[test]
fn new_plan_generation_refuses_old_dependency_scan_and_keeps_original_trigger_as_history() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1);
    select(&f, &a[0]);
    ingest_all(&f);
    let trigger = coalesce(&f, 64).created.unwrap();
    let old = request(&f, 64);
    reapprove(&f, true);
    assert!(trigger_service(&f).coalesce(&f.session, &old).is_err());
    assert_eq!(
        trigger_service(&f).trigger(&trigger.trigger_id).unwrap(),
        Some(trigger)
    );
    ingest_all(&f);
    assert!(dependency_entries(&f, None).is_empty());
    assert!(coalesce(&f, 64).created.is_none());
}
