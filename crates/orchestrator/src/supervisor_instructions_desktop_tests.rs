//! Synthetic receipt fixtures only; no native process, inference or credentials.
use super::*;
use crate::{
    execution::ObservedOutcome,
    plan_desktop::{
        ApproveProductionPlanRequest, CreateProductionTeamRequest, SaveProductionDraftRequest,
        UserAuthoredWorker,
    },
    supervisor_instructions::tests::Fixture,
    Actor, Command, Operation,
};
use codeswitch_providers::{ChargeExposure, ProviderKind};

struct Desktop {
    _temp: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
    request: SupervisorInstructionsRequest,
}
impl Desktop {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let service =
            CoordinatorService::new(Store::open(temp.path().join("store"), &[161; 32]).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let project = service
            .execute(Command {
                command_id: "project".into(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Read fixture".into(),
                    root_path: temp.path().to_str().unwrap().into(),
                },
            })
            .unwrap()
            .project
            .unwrap();
        let created = service
            .create_production_team(
                &session,
                &CreateProductionTeamRequest {
                    command_id: "team".into(),
                    expected_project_id: project.id.parse().unwrap(),
                    expected_selection_revision: 0,
                    objective: "Read supervisor status".into(),
                    supervisor_provider: ProviderKind::Codex,
                },
            )
            .unwrap();
        let selected = created.selection.unwrap();
        let team = created.team.unwrap();
        let selection = ProductionSelectionRequest {
            expected_project_id: selected.project_id,
            expected_selection_revision: selected.revision,
            expected_team_id: selected.team_id,
        };
        let drafted = service
            .save_production_draft(
                &session,
                &SaveProductionDraftRequest {
                    command_id: "draft".into(),
                    selection: selection.clone(),
                    expected_revision: team.revision,
                    expected_draft_revision: team.draft_revision,
                    workers: ["server", "client"]
                        .into_iter()
                        .map(|name| UserAuthoredWorker {
                            provider: ProviderKind::Codex,
                            title: name.into(),
                            scope: vec![format!("src/{name}")],
                            deliverables: vec!["Implementation".into()],
                            acceptance_checks: vec!["Review".into()],
                            depends_on: vec![],
                        })
                        .collect(),
                },
            )
            .unwrap()
            .team
            .unwrap();
        let draft = drafted.draft.unwrap();
        let approved = service
            .approve_production_plan(
                &session,
                &ApproveProductionPlanRequest {
                    command_id: "approve".into(),
                    selection: selection.clone(),
                    expected_revision: drafted.revision,
                    draft_revision: draft.revision,
                    content_hash: draft.content_hash,
                },
            )
            .unwrap()
            .team
            .unwrap();
        Self {
            _temp: temp,
            service,
            session,
            request: SupervisorInstructionsRequest {
                selection,
                expected_team_revision: approved.revision,
                target_assignment_id: None,
                after: None,
                limit: 1,
            },
        }
    }
}
fn scope(f: &Fixture) -> (SupervisorInstructionsRequest, SupervisorInstructionsBinding) {
    let plan = f.approved();
    let roster = TeamInboxService::new(&f.store)
        .recipients(&f.session, f.team)
        .unwrap();
    let supervisor = roster
        .recipients
        .iter()
        .find(|r| r.role == InboxRole::Supervisor)
        .unwrap()
        .clone();
    let workers = roster
        .recipients
        .into_iter()
        .filter(|r| r.role == InboxRole::Worker)
        .collect();
    (
        SupervisorInstructionsRequest {
            selection: ProductionSelectionRequest {
                expected_project_id: f.project,
                expected_selection_revision: 1,
                expected_team_id: f.team,
            },
            expected_team_revision: plan.revision,
            target_assignment_id: None,
            after: None,
            limit: 1,
        },
        SupervisorInstructionsBinding {
            selection_revision: 1,
            team_revision: plan.revision,
            supervisor,
            workers,
        },
    )
}
#[test]
fn empty_selected_history_and_worker_proposals_are_read_only() {
    let mut f = Desktop::new();
    let before = f.service.snapshot().unwrap();
    let execution = serde_json::to_value(
        ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap(),
    )
    .unwrap();
    let page = f
        .service
        .supervisor_instructions_history(&f.session, &f.request)
        .unwrap();
    assert!(
        page.decisions.is_empty() && page.instructions.is_empty() && page.next_cursor.is_none()
    );
    assert_eq!(page.progress, SupervisorDecisionProgress::default());
    assert!(page.read_only && !page.execution_available);
    f.request.target_assignment_id = page.binding.workers[0].assignment_id;
    let proposals = f
        .service
        .supervisor_instructions_history(&f.session, &f.request)
        .unwrap();
    assert_eq!(proposals.proposed_through, Some(0));
    assert!(proposals.instructions.is_empty());
    let after = f.service.snapshot().unwrap();
    assert_eq!(before.revision, after.revision);
    assert_eq!(before.events.len(), after.events.len());
    assert_eq!(
        execution,
        serde_json::to_value(
            ExecutionAuthority::new(&f.service.store)
                .snapshot()
                .unwrap()
        )
        .unwrap()
    );
}
#[test]
fn selected_project_team_revision_assignment_and_core_are_required() {
    let f = Desktop::new();
    for which in 0..6 {
        let mut request = f.request.clone();
        match which {
            0 => request.selection.expected_project_id = Uuid::new_v4(),
            1 => request.selection.expected_team_id = Uuid::new_v4(),
            2 => request.expected_team_revision += 1,
            3 => request.selection.expected_selection_revision += 1,
            4 => request.target_assignment_id = Some(Uuid::new_v4()),
            _ => request.limit = 17,
        }
        assert!(f
            .service
            .supervisor_instructions_history(&f.session, &request)
            .is_err());
    }
    f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .supervisor_instructions_history(&f.session, &f.request)
        .is_err());
}
#[test]
fn core_change_after_history_read_discards_the_result() {
    let f = Desktop::new();
    assert!(f
        .service
        .read_supervisor_instructions(&f.session, &f.request, || {
            f.service.begin_execution_lifecycle().unwrap();
        })
        .is_err());
}

#[test]
fn same_core_plan_stop_after_history_read_discards_the_result() {
    use crate::plans::{PlanActor, PlanCommand, PlanOperation, PlanRegistry};
    let f = Desktop::new();
    assert!(f
        .service
        .read_supervisor_instructions(&f.session, &f.request, || {
            PlanRegistry::new(&f.service.store)
                .execute(
                    &f.session,
                    &PlanCommand {
                        command_id: "stop-during-status-read".into(),
                        expected_revision: f.request.expected_team_revision,
                        team_id: f.request.selection.expected_team_id,
                        actor: PlanActor::User,
                        operation: PlanOperation::Stop,
                    },
                )
                .unwrap();
        })
        .is_err());
}
#[test]
fn renderer_cannot_supply_actor_recipient_source_or_decision_authority() {
    let f = Desktop::new();
    for field in ["actor", "recipient", "source", "decisionId"] {
        let mut value = serde_json::to_value(&f.request).unwrap();
        value[field] = serde_json::json!("untrusted");
        assert!(serde_json::from_value::<SupervisorInstructionsRequest>(value).is_err());
    }
}
#[test]
fn authenticated_proposals_preserve_original_source_without_moving_delivery() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let (_, command) = f.review(true, true, Some(ObservedOutcome::Succeeded));
    let original = f
        .instruction_service()
        .record_decision(&f.session, &command)
        .unwrap()
        .record;
    let (mut request, binding) = scope(&f);
    let execution =
        serde_json::to_value(ExecutionAuthority::new(&f.store).snapshot().unwrap()).unwrap();
    let admission = serde_json::to_value(f.admission().snapshot().unwrap()).unwrap();
    let delivery = crate::team_context::delivery_progress(&f.store, &binding.supervisor).unwrap();
    let page = read_page(&f.store, &f.session, &request, binding.clone()).unwrap();
    assert_eq!(page.decisions[0].decision_id, command.decision_id);
    assert_eq!(page.decisions[0].source, command.source);
    assert_eq!(page.decisions[0].evidence, original.evidence);
    assert_eq!(page.progress.decided_through, 1);
    request.target_assignment_id = original.instructions[0].target.assignment_id;
    let page = read_page(&f.store, &f.session, &request, binding.clone()).unwrap();
    assert_eq!(page.instructions[0].record, original.instructions[0]);
    assert_eq!(page.instructions[0].source, original.source);
    assert!(!page.execution_available && !page.instructions[0].record.execution_available);
    assert_eq!(
        execution,
        serde_json::to_value(ExecutionAuthority::new(&f.store).snapshot().unwrap()).unwrap()
    );
    assert_eq!(
        admission,
        serde_json::to_value(f.admission().snapshot().unwrap()).unwrap()
    );
    assert_eq!(
        delivery,
        crate::team_context::delivery_progress(&f.store, &binding.supervisor).unwrap()
    );
}
#[test]
fn no_change_decisions_remain_visible_without_synthetic_proposals() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let (_, mut command) = f.review(true, true, Some(ObservedOutcome::Succeeded));
    command.kind = SupervisorDecisionKind::NoChange;
    command.instructions.clear();
    f.instruction_service()
        .record_decision(&f.session, &command)
        .unwrap();
    let (mut request, binding) = scope(&f);
    let page = read_page(&f.store, &f.session, &request, binding.clone()).unwrap();
    assert_eq!(page.decisions[0].kind, SupervisorDecisionKind::NoChange);
    assert!(page.decisions[0].proposed_instruction_ids.is_empty());
    request.target_assignment_id = binding.workers[0].assignment_id;
    assert!(read_page(&f.store, &f.session, &request, binding)
        .unwrap()
        .instructions
        .is_empty());
}
#[test]
fn wrong_parent_generation_and_overwritten_decision_fail_closed() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let (_, command) = f.review(true, true, Some(ObservedOutcome::Succeeded));
    f.instruction_service()
        .record_decision(&f.session, &command)
        .unwrap();
    let (mut request, mut binding) = scope(&f);
    request.target_assignment_id = command.instructions[0].target.assignment_id;
    let worker = binding
        .workers
        .iter_mut()
        .find(|w| w.assignment_id == request.target_assignment_id)
        .unwrap();
    worker.parent_generation = Some(99);
    let empty = read_page(&f.store, &f.session, &request, binding).unwrap();
    assert!(empty.instructions.is_empty()); // exact new recipient has no old guidance
    let (request, binding) = scope(&f);
    let key = format!("{PREFIX}{}", command.decision_id);
    let original = f.store.load_projection(&key).unwrap().unwrap();
    let mut corrupted = original.value;
    corrupted["note"] = serde_json::json!("raw-secret-error-must-not-render");
    f.store
        .commit(&key, 1, "overwrite", &corrupted, &[])
        .unwrap();
    assert!(read_page(&f.store, &f.session, &request, binding).is_err());
}
#[test]
fn nested_summary_string_and_evidence_bounds_are_independent() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let (_, command) = f.review(true, true, Some(ObservedOutcome::Succeeded));
    let mut record = f
        .instruction_service()
        .record_decision(&f.session, &command)
        .unwrap()
        .record;
    validate_decision(&record).unwrap();
    record.source.result_command_id = "x".repeat(257);
    assert!(validate_decision(&record).is_err());
    record.source.result_command_id = "result".into();
    record.evidence = vec![record.evidence[0].clone(); 17];
    assert!(validate_decision(&record).is_err());
}

#[test]
fn pagination_authenticates_fixed_bounds_target_and_current_progress() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    f.add_evidence(2);
    let mut records = Vec::new();
    for sequence in [1, 2] {
        let (prepared, mut command) = f.review_selection(
            true,
            true,
            Some(ObservedOutcome::Succeeded),
            Some(&[sequence]),
        );
        command.decision_id = Uuid::from_u128(100 + u128::from(sequence));
        records.push(
            f.instruction_service()
                .record_decision(&f.session, &command)
                .unwrap()
                .record,
        );
        f.close_review(&prepared);
    }
    let (mut request, binding) = scope(&f);
    let first = read_page(&f.store, &f.session, &request, binding.clone()).unwrap();
    assert_eq!(first.decisions.len(), 1);
    request.after = first.next_cursor.clone();
    let second = read_page(&f.store, &f.session, &request, binding.clone()).unwrap();
    assert_eq!(second.decisions[0].decision_id, records[1].decision_id);
    assert!(second.next_cursor.is_none());
    let mut forged: serde_json::Value =
        serde_json::from_str(request.after.as_ref().unwrap()).unwrap();
    forged["position"]["upper"] = serde_json::json!(format!("{PREFIX}{}", Uuid::new_v4()));
    let mut bad = request.clone();
    bad.after = Some(forged.to_string());
    assert!(read_page(&f.store, &f.session, &bad, binding.clone()).is_err());
    let mut worker_request = request.clone();
    worker_request.target_assignment_id = records[0].instructions[0].target.assignment_id;
    worker_request.after = None;
    let worker_first = read_page(&f.store, &f.session, &worker_request, binding.clone()).unwrap();
    worker_request.after = worker_first.next_cursor.clone();
    let worker_next = read_page(&f.store, &f.session, &worker_request, binding.clone()).unwrap();
    assert_eq!(worker_next.instructions[0].record.sequence, 2);
    assert!(worker_next.next_cursor.is_none());
    let mut changed = binding.clone();
    changed.workers[0].generation += 1;
    assert!(read_page(&f.store, &f.session, &worker_request, changed).is_err());
    let (_, mut command) =
        f.review_selection(true, true, Some(ObservedOutcome::Succeeded), Some(&[3]));
    command.decision_id = Uuid::from_u128(999);
    f.instruction_service()
        .record_decision(&f.session, &command)
        .unwrap();
    assert!(read_page(&f.store, &f.session, &request, binding.clone()).is_err());
    assert!(read_page(&f.store, &f.session, &worker_request, binding).is_err());
}
