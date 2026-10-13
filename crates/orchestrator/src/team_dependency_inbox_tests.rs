//! Actual encrypted artifact receipts and synthetic filesystem fixtures only.
use super::*;
use crate::plans::{AssignmentProposal, PlanActor, PlanCommand, PlanOperation};
use crate::team_context_preview::{
    TeamContextPreviewRequest, TeamContextPreviewService, TeamEvidenceDetailAccess,
    TeamEvidenceReadRequest,
};
use crate::team_inbox::{
    dependency as ingestion, InboxSourceDetailScope, RecipientInboxEntry, RecipientInboxQuery,
    ReconcileTeamInboxRequest, TeamInboxService,
};

fn inbox(f: &Fixture) -> TeamInboxService<'_> {
    TeamInboxService::new(&f.service.store)
}
fn team_id(f: &Fixture) -> Uuid {
    f.requests[0].selection.expected_team_id
}
fn reconcile(
    f: &Fixture,
    limit: usize,
) -> crate::Result<crate::team_inbox::TeamInboxIngestionView> {
    inbox(f).reconcile(
        &f.session,
        &ReconcileTeamInboxRequest {
            team_id: team_id(f),
            max_events: limit,
        },
    )
}
fn dependency_entries(f: &Fixture, assignment: Option<Uuid>) -> Vec<RecipientInboxEntry> {
    let recipient = inbox(f)
        .recipients(&f.session, team_id(f))
        .unwrap()
        .recipients
        .into_iter()
        .find(|r| r.assignment_id == assignment)
        .unwrap();
    let mut after = None;
    let mut entries = vec![];
    loop {
        let page = inbox(f)
            .recipient_page(
                &f.session,
                &RecipientInboxQuery {
                    recipient: recipient.clone(),
                    after,
                    limit: 16,
                },
            )
            .unwrap();
        entries.extend(page.entries.into_iter().filter(|e| {
            e.update.source_detail_scope == InboxSourceDetailScope::RequiredDependency
        }));
        after = page.next_cursor;
        if after.is_none() {
            return entries;
        }
    }
}
fn change_detail(entry: &RecipientInboxEntry) -> serde_json::Value {
    serde_json::from_str(&entry.update.detail).unwrap()
}
fn second_select(
    f: &Fixture,
    prior: &DependencyVersionReceipt,
    artifact: &WorkerArtifactRecord,
) -> DependencyVersionReceipt {
    let mut command = select_command(f, artifact);
    command.expected_revision = prior.record.revision;
    f.service
        .artifact_dependencies()
        .change_user(&f.session, &command)
        .unwrap()
}
fn reapprove(f: &Fixture, changed_generation: bool) {
    let plans = PlanRegistry::new(&f.service.store);
    let team = plans.snapshot(team_id(f)).unwrap().unwrap();
    let approved = team.approved.as_ref().unwrap();
    let assignments = approved
        .assignments
        .iter()
        .map(|a| AssignmentProposal {
            id: a.id,
            worker_id: a.worker_id,
            provider: a.provider,
            title: if changed_generation && a.id == f.requests[1].assignment_id {
                "New consumer generation".into()
            } else {
                a.title.clone()
            },
            scope: a.scope.clone(),
            deliverables: a.deliverables.clone(),
            acceptance_checks: a.acceptance_checks.clone(),
            depends_on: a.depends_on.clone(),
        })
        .collect();
    let draft = plans
        .execute(
            &f.session,
            &PlanCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: team.revision,
                team_id: team.team_id,
                actor: PlanActor::User,
                operation: PlanOperation::Propose {
                    expected_draft_revision: team.draft_revision,
                    assignments,
                },
            },
        )
        .unwrap()
        .snapshot;
    let proposed = draft.draft.as_ref().unwrap();
    plans
        .execute(
            &f.session,
            &PlanCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: draft.revision,
                team_id: team.team_id,
                actor: PlanActor::User,
                operation: PlanOperation::Approve {
                    draft_revision: proposed.revision,
                    content_hash: proposed.content_hash.clone(),
                },
            },
        )
        .unwrap();
}
struct FaultReset;
impl Drop for FaultReset {
    fn drop(&mut self) {
        ingestion::FAULT.set(None);
    }
}

#[test]
fn exact_selection_and_supersession_are_ordered_only_to_supervisor_and_consumer() {
    let f = Fixture::with_dependency(true);
    let versions = producer(&f, 2);
    let first = select(&f, &versions[0]);
    let second = second_select(&f, &first, &versions[1]);
    let original = f
        .service
        .store
        .replay(&dependencies::event_domain(first.record.edge_id), 0, 16)
        .unwrap();
    reconcile(&f, 1).unwrap();
    let view = inbox(&f)
        .dependency_ingestion(&f.session, team_id(&f))
        .unwrap()
        .unwrap();
    assert_eq!(
        (view.revision, view.routed_updates, view.has_more),
        (1, 1, true)
    );
    reconcile(&f, 1).unwrap();
    let current = inbox(&f)
        .dependency_ingestion(&f.session, team_id(&f))
        .unwrap()
        .unwrap();
    crate::team_input_inventory_tests::assert_original(
        &f.service.store,
        current.project_id,
        &format!(
            "team.inbox.dependency-ingestion.v1.{}.{}",
            current.team_id, current.edge_id
        ),
        &format!(
            "team-dependency-inbox.{}.{}",
            current.edge_id, current.source_cursor
        ),
        0,
        &[],
    );
    let supervisor = dependency_entries(&f, None);
    let consumer = dependency_entries(&f, Some(f.requests[1].assignment_id));
    assert_eq!(supervisor.len(), 2);
    assert_eq!(
        consumer.iter().map(|e| &e.update).collect::<Vec<_>>(),
        supervisor.iter().map(|e| &e.update).collect::<Vec<_>>()
    );
    assert!(dependency_entries(&f, Some(f.requests[0].assignment_id)).is_empty());
    assert_eq!(change_detail(&consumer[0])["kind"], "requiredInputSelected");
    assert_eq!(
        change_detail(&consumer[1])["kind"],
        "selectedProducerSuperseded"
    );
    assert_eq!(
        change_detail(&consumer[1])["previousSelection"],
        serde_json::to_value(&first.record.selection).unwrap()
    );
    assert_eq!(
        change_detail(&consumer[1])["selected"],
        serde_json::to_value(&second.record.selection).unwrap()
    );
    assert!(consumer[0].sequence < consumer[1].sequence);
    for (entry, event) in consumer.iter().zip(&original) {
        assert_eq!(entry.update.source.event_id.to_string(), event.id);
        assert_eq!(entry.update.source.event_sequence, event.sequence);
        assert_eq!(
            entry.update.source.event_digest,
            format!("{:x}", Sha256::digest(serde_json::to_vec(event).unwrap()))
        );
        assert!(!entry.update.instruction);
    }
    assert_eq!(
        serde_json::to_value(&original).unwrap(),
        serde_json::to_value(
            f.service
                .store
                .replay(&dependencies::event_domain(first.record.edge_id), 0, 16)
                .unwrap()
        )
        .unwrap()
    );
}
#[test]
fn optional_new_publication_is_not_an_invalidation_or_selection() {
    let f = Fixture::with_dependency(true);
    let versions = producer(&f, 2);
    let selected = select(&f, &versions[0]);
    for _ in 0..12 {
        reconcile(&f, 16).unwrap();
    }
    let entries = dependency_entries(&f, None);
    assert_eq!(entries.len(), 1);
    assert_eq!(
        change_detail(&entries[0])["selected"],
        serde_json::to_value(&selected.record.selection).unwrap()
    );
    assert_selected(&f, &selected, true);
}
#[test]
fn invalidate_and_withdraw_are_distinct_and_retain_the_original_selected_pin() {
    for invalidated in [false, true] {
        let f = Fixture::with_dependency(true);
        let a = producer(&f, 1);
        let selected = select(&f, &a[0]);
        let changed = change(&f, &selected, invalidated);
        reconcile(&f, 16).unwrap();
        let entries = dependency_entries(&f, None);
        let detail = change_detail(&entries[1]);
        assert_eq!(
            detail["kind"],
            if invalidated {
                "requiredInputInvalidated"
            } else {
                "requiredInputWithdrawn"
            }
        );
        assert_eq!(
            detail["selected"],
            serde_json::to_value(&selected.record.selection).unwrap()
        );
        assert_eq!(detail["previousSelection"], detail["selected"]);
        assert_eq!(entries[1].update.source.revision, changed.record.revision);
        for field in [
            "consumptionPinsChanged",
            "refreshCompleted",
            "executionAvailable",
            "quiescenceVerified",
        ] {
            assert_eq!(detail[field], false);
        }
        assert_eq!(
            detail["invalidationReason"],
            if invalidated {
                serde_json::json!("contractChanged")
            } else {
                serde_json::Value::Null
            }
        );
    }
}
#[test]
fn same_artifact_reselection_records_new_exact_pin_without_calling_it_new_output() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1);
    let first = select(&f, &a[0]);
    let second = second_select(&f, &first, &a[0]);
    reconcile(&f, 16).unwrap();
    let entries = dependency_entries(&f, None);
    assert_eq!(change_detail(&entries[1])["kind"], "selectionReaffirmed");
    assert_ne!(first.record.selection, second.record.selection);
}
#[test]
fn committed_route_and_missing_cursor_recover_after_actual_store_reopen_without_duplicate_positions(
) {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1);
    select(&f, &a[0]);
    let _reset = FaultReset;
    ingestion::FAULT.set(Some("before-checkpoint"));
    assert!(reconcile(&f, 16).is_err());
    let original = dependency_entries(&f, None);
    assert_eq!(original.len(), 1);
    assert_eq!(
        inbox(&f)
            .dependency_ingestion(&f.session, team_id(&f))
            .unwrap()
            .unwrap()
            .revision,
        0
    );
    let reopened = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
    let session = reopened.begin_execution_lifecycle().unwrap();
    let service = TeamInboxService::new(&reopened.store);
    service
        .reconcile(
            &session,
            &ReconcileTeamInboxRequest {
                team_id: team_id(&f),
                max_events: 16,
            },
        )
        .unwrap();
    let page = service
        .recipient_page(
            &session,
            &RecipientInboxQuery {
                recipient: original[0].recipient.clone(),
                after: None,
                limit: 16,
            },
        )
        .unwrap();
    let entries = page
        .entries
        .into_iter()
        .filter(|e| e.update.source_detail_scope == InboxSourceDetailScope::RequiredDependency)
        .collect::<Vec<_>>();
    assert_eq!(entries, original);
    assert_eq!(
        service
            .dependency_ingestion(&session, team_id(&f))
            .unwrap()
            .unwrap()
            .routed_updates,
        1
    );
    assert!(reconcile(&f, 16).is_err());
}
#[test]
fn lost_cursor_ack_recovers_exact_committed_checkpoint() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1);
    select(&f, &a[0]);
    let _reset = FaultReset;
    ingestion::FAULT.set(Some("after-checkpoint"));
    reconcile(&f, 16).unwrap();
    reconcile(&f, 16).unwrap();
    assert_eq!(dependency_entries(&f, None).len(), 1);
    let view = inbox(&f)
        .dependency_ingestion(&f.session, team_id(&f))
        .unwrap()
        .unwrap();
    assert_eq!(
        (view.revision, view.routed_updates, view.has_more),
        (1, 1, false)
    );
}
#[test]
fn actual_source_payload_retrieval_keeps_edge_domain_hash_and_recipient_scope() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1);
    let selected = select(&f, &a[0]);
    change(&f, &selected, true);
    reconcile(&f, 16).unwrap();
    let team = PlanRegistry::new(&f.service.store)
        .snapshot(team_id(&f))
        .unwrap()
        .unwrap();
    let reader = TeamContextPreviewService::new(&f.service.store);
    for assignment in [None, Some(f.requests[1].assignment_id)] {
        let entries = dependency_entries(&f, assignment);
        let entry = &entries[1];
        let preview = reader
            .preview(
                &f.session,
                &TeamContextPreviewRequest {
                    recipient: entry.recipient.clone(),
                    expected_team_revision: team.revision,
                    after: None,
                    limit: 16,
                    max_bytes: 128 * 1024,
                    excluded_event_ids: Default::default(),
                },
            )
            .unwrap();
        assert!(preview
            .package
            .manifest
            .included_event_ids
            .contains(&entry.update.source.event_id.to_string()));
        assert!(preview
            .package
            .provider_input
            .contains("requiredDependency"));
        assert!(preview
            .package
            .provider_input
            .contains(&entry.update.source.event_digest));
        assert!(preview.preview_only);
        assert!(!preview.execution_available);
        let request = TeamEvidenceReadRequest {
            recipient: entry.recipient.clone(),
            expected_team_revision: team.revision,
            sequence: entry.sequence,
            update_id: entry.update.update_id.clone(),
        };
        let full = reader.read_evidence(&f.session, &request).unwrap();
        assert_eq!(full.detail_access, TeamEvidenceDetailAccess::Full);
        assert_eq!(full.entry.update.source, entry.update.source);
        let payload: serde_json::Value = serde_json::from_str(&full.entry.update.detail).unwrap();
        assert_eq!(payload["command"]["operation"]["kind"], "invalidate");
        assert_eq!(
            payload["selection"],
            serde_json::to_value(&selected.record.selection).unwrap()
        );
        assert!(!full.execution_available);
        let producer = inbox(&f)
            .recipients(&f.session, team_id(&f))
            .unwrap()
            .recipients
            .into_iter()
            .find(|r| r.assignment_id == Some(f.requests[0].assignment_id))
            .unwrap();
        assert!(reader
            .read_evidence(
                &f.session,
                &TeamEvidenceReadRequest {
                    recipient: producer,
                    ..request
                }
            )
            .is_err());
    }
}
#[test]
fn same_generation_new_plan_classifies_old_source_without_routing_to_new_plan() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1);
    let selected = select(&f, &a[0]);
    reapprove(&f, false);
    reconcile(&f, 16).unwrap();
    let view = inbox(&f)
        .dependency_ingestion(&f.session, team_id(&f))
        .unwrap()
        .unwrap();
    assert_eq!(view.edge_id, selected.record.edge_id);
    assert_eq!(
        (view.revision, view.routed_updates, view.historical_events),
        (1, 0, 1)
    );
    assert_eq!(
        view.last_disposition,
        Some(crate::team_inbox::DependencyInboxDisposition::HistoricalPlan)
    );
    assert!(dependency_entries(&f, None).is_empty());
}
#[test]
fn changed_consumer_generation_never_inherits_old_edge_updates_or_cursor() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1);
    let selected = select(&f, &a[0]);
    reconcile(&f, 16).unwrap();
    let old = dependency_entries(&f, None);
    reapprove(&f, true);
    reconcile(&f, 16).unwrap();
    let view = inbox(&f)
        .dependency_ingestion(&f.session, team_id(&f))
        .unwrap()
        .unwrap();
    assert_ne!(view.edge_id, selected.record.edge_id);
    assert_eq!(view.revision, 0);
    assert!(dependency_entries(&f, None).is_empty());
    let page = inbox(&f)
        .recipient_page(
            &f.session,
            &RecipientInboxQuery {
                recipient: old[0].recipient.clone(),
                after: None,
                limit: 16,
            },
        )
        .unwrap();
    assert!(!page.current_authority);
    assert!(page.entries.iter().any(|e| e == &old[0]));
}
#[test]
fn bounded_continuous_pump_reports_dependency_backlog_without_relabeling_project_counts() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1);
    let mut selected = select(&f, &a[0]);
    for _ in 0..17 {
        selected = second_select(&f, &selected, &a[0]);
    }
    let mut scan = crate::team_inbox_pump::TeamInboxScan::default();
    let polled = f.service.poll_team_inboxes(&f.session, &mut scan).unwrap();
    assert!(polled.issues.is_empty());
    assert!(polled.checkpoints[0].has_more);
    assert_eq!(
        inbox(&f)
            .dependency_ingestion(&f.session, team_id(&f))
            .unwrap()
            .unwrap()
            .revision,
        16
    );
    f.service.poll_team_inboxes(&f.session, &mut scan).unwrap();
    let view = inbox(&f)
        .dependency_ingestion(&f.session, team_id(&f))
        .unwrap()
        .unwrap();
    assert_eq!(
        (view.revision, view.routed_updates, view.has_more),
        (18, 18, false)
    );
    assert_eq!(dependency_entries(&f, None).len(), 18);
}
#[test]
fn orphan_edge_event_and_missing_original_receipt_fail_without_inbox_write() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1);
    let selected = select(&f, &a[0]);
    {
        let _reset = ProjectionOverride::set(dependencies::edge_key(selected.record.edge_id), None);
        assert!(reconcile(&f, 16).is_err());
    }
    assert!(dependency_entries(&f, None).is_empty());
    {
        let key = dependencies::edge_key(selected.record.edge_id);
        let original = f.service.store.load_projection(&key).unwrap();
        let _reset = ProjectionOverride::set(key, original);
        dependencies::hooks::MISSING_RECEIPT.set(Some(selected.record.command.command_id));
        assert!(reconcile(&f, 16).is_err());
    }
    f.service
        .store
        .commit(
            "fixture-orphan",
            0,
            "fixture-orphan-command",
            &serde_json::json!({}),
            &[codeswitch_storage::NewEvent::new(
                dependencies::event_domain(selected.record.edge_id),
                "artifactDependencyChanged",
                serde_json::to_value(&selected.record).unwrap(),
            )],
        )
        .unwrap();
    assert!(reconcile(&f, 16).is_err());
    assert!(dependency_entries(&f, None).is_empty());
}
#[test]
fn invalidated_consumed_owner_stays_fenced_and_immutable_pin_does_not_change_when_routed() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1);
    let selected = select(&f, &a[0]);
    with_dependent(
        &f,
        &selected,
        &VolumeOperationOptions::default(),
        |owner, _| {
            let original = complete(owner);
            let root = owner.execution()?.root().to_path_buf();
            let bytes = fs::read(root.join("app.txt")).unwrap();
            change(&f, &selected, true);
            reconcile(&f, 16)?;
            assert!(owner.execution().is_err());
            assert_eq!(
                serde_json::to_value(owner.progress().record.unwrap()).unwrap(),
                serde_json::to_value(&original).unwrap()
            );
            assert_eq!(fs::read(root.join("app.txt")).unwrap(), bytes);
            assert_eq!(dependency_entries(&f, None).len(), 2);
            Ok(())
        },
    )
    .unwrap();
}
#[test]
fn status_does_not_route_and_invalid_bounds_do_not_advance() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1);
    select(&f, &a[0]);
    let before = inbox(&f)
        .dependency_ingestion(&f.session, team_id(&f))
        .unwrap()
        .unwrap();
    assert_eq!(before.revision, 0);
    assert!(before.has_more);
    for limit in [0, 17, usize::MAX] {
        assert!(reconcile(&f, limit).is_err());
    }
    assert_eq!(
        inbox(&f)
            .dependency_ingestion(&f.session, team_id(&f))
            .unwrap()
            .unwrap(),
        before
    );
    assert!(dependency_entries(&f, None).is_empty());
}
#[test]
fn independent_team_has_no_dependency_cursor_or_native_effect() {
    let f = Fixture::new();
    assert!(inbox(&f)
        .dependency_ingestion(&f.session, team_id(&f))
        .unwrap()
        .is_none());
    reconcile(&f, 16).unwrap();
    assert!(dependency_entries(&f, None).is_empty());
}

#[path = "supervisor_dependency_triggers_tests.rs"]
mod supervisor_triggers;
