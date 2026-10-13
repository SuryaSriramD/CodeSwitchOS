#[path = "support/simulation_command.rs"]
mod simulation_command;
use codeswitch_orchestrator::{
    context::*, context_preview::ContextPreviewRequest, service::CoordinatorService, Actor,
    Command, EvidenceKind, Operation, Provider,
};
use codeswitch_storage::Store;
use std::collections::BTreeSet;

fn fixture() -> ContextInput {
    let evidence = (1..=6)
        .map(|sequence| ContextEvidence {
            event_id: format!("event-{sequence}"),
            project_id: "project".into(),
            conversation_id: "conversation".into(),
            actor_id: "worker".into(),
            sequence,
            source_revision: sequence,
            kind: EvidenceKind::Declared,
            title: format!("Progress {sequence}"),
            detail: format!("Synthetic work evidence {sequence}: {}", "x".repeat(100)),
            simulation: true,
            required: sequence == 2,
            priority: 0,
        })
        .collect::<Vec<_>>();
    ContextInput {
        binding: ContextBinding {
            phase: ContextPhase::Simulation,
            project_id: "project".into(),
            conversation_id: "conversation".into(),
            team_id: "team".into(),
            recipient_id: "worker".into(),
            assignment_id: Some("assignment".into()),
            supervisor_generation: 1,
            assignment_generation: Some(1),
            account_binding_id: None,
            account_generation: None,
            workspace_id: None,
            workspace_generation: None,
            policy_revision: 0,
            approved_plan_revision: 1,
            source_revision: 9,
            evidence_watermark: 6,
            simulation: true,
        },
        authority: ContextAuthority {
            objective: "Build the selected task".into(),
            scope: vec!["src".into()],
            constraints: vec!["Preserve public contract".into()],
            denials: vec!["No publishing".into()],
            skill_pins: vec![ContextPin {
                id: "skill".into(),
                version: "1".into(),
                content_hash: "a".repeat(64),
            }],
            artifact_pins: vec![],
            assignments: vec![],
        },
        roster: vec![ContextParticipant {
            agent_id: "worker".into(),
            parent_agent_id: Some("supervisor".into()),
            assignment_id: Some("assignment".into()),
            generation: 1,
            status: "working".into(),
            declared_task: "Build task".into(),
            last_received_watermark: 1,
            observation_coverage: "partial".into(),
        }],
        authorized_conversation_ids: BTreeSet::from(["conversation".into()]),
        authorized_event_ids: evidence
            .iter()
            .map(|event| event.event_id.clone())
            .collect(),
        evidence,
    }
}
fn options() -> ContextOptions {
    ContextOptions {
        max_bytes: 16_384,
        excluded_event_ids: BTreeSet::new(),
    }
}

#[test]
fn compilation_is_stable_bound_to_inputs_and_never_implies_delivery() {
    let a = compile(fixture(), &options()).unwrap();
    let mut reversed = fixture();
    reversed.evidence.reverse();
    let b = compile(reversed, &options()).unwrap();
    assert_eq!(a.provider_input, b.provider_input);
    assert_eq!(a.manifest.content_hash, b.manifest.content_hash);
    assert_eq!(a.manifest.delivery_status, "notDelivered");
    assert_eq!(a.manifest.binding.evidence_watermark, 6);
    assert_eq!(a.manifest.token_count, None);
    assert_eq!(a.manifest.actual_bytes, a.provider_input.len());
    let decoded: serde_json::Value = serde_json::from_str(&a.provider_input).unwrap();
    assert_eq!(decoded["roster"][0]["lastReceivedWatermark"], 1);
    assert_eq!(decoded["evidence"][0]["eventId"], "event-2");
    assert_eq!(decoded["evidence"][0]["kind"], "declared");
    let mut changed = fixture();
    changed.binding.supervisor_generation += 1;
    assert_ne!(
        a.manifest.content_hash,
        compile(changed, &options()).unwrap().manifest.content_hash
    );
}

#[test]
fn exact_size_and_exclusion_decisions_preserve_required_context() {
    let full = compile(fixture(), &options()).unwrap();
    let small = ContextOptions {
        max_bytes: full.manifest.actual_bytes - 700,
        excluded_event_ids: BTreeSet::from(["event-6".into()]),
    };
    let package = compile(fixture(), &small).unwrap();
    assert!(package.manifest.actual_bytes <= small.max_bytes);
    assert!(package
        .manifest
        .included_event_ids
        .contains(&"event-2".into()));
    assert!(!package.provider_input.contains("Synthetic work evidence 6"));
    assert!(package.provider_input.contains("No publishing"));
    assert!(package.provider_input.contains(&"a".repeat(64)));
    assert!(package
        .manifest
        .omissions
        .iter()
        .any(|item| item.reason == OmissionReason::UserExcluded));
    assert!(package
        .manifest
        .omissions
        .iter()
        .any(|item| item.reason == OmissionReason::SizeBudget));
    assert!(compile(
        fixture(),
        &ContextOptions {
            max_bytes: 100,
            excluded_event_ids: BTreeSet::new()
        }
    )
    .is_err());
    assert!(compile(
        fixture(),
        &ContextOptions {
            max_bytes: 16_384,
            excluded_event_ids: BTreeSet::from(["event-2".into()])
        }
    )
    .is_err());
}

#[test]
fn foreign_unauthorized_stale_duplicate_and_fabricated_evidence_is_rejected() {
    for case in 0..9 {
        let mut input = fixture();
        match case {
            0 => input.evidence[0].project_id = "other".into(),
            1 => input.evidence[0].conversation_id = "unselected".into(),
            2 => {
                input.authorized_event_ids.remove("event-1");
            }
            3 => input.evidence[0].sequence = 7,
            4 => input.evidence[0].source_revision = 10,
            5 => input.evidence.push(input.evidence[0].clone()),
            6 => input.binding.recipient_id = "outside".into(),
            7 => input.binding.simulation = false,
            _ => input.roster[0].last_received_watermark = 7,
        }
        assert!(compile(input, &options()).is_err(), "case {case}");
    }
    let mut invalid = options();
    invalid.excluded_event_ids.insert("missing".into());
    assert!(compile(fixture(), &invalid).is_err());
}

#[test]
fn redaction_and_unicode_bytes_apply_before_provider_bound_output() {
    let secret = "sk-proj-abcdefghijklmnopqrstuvwxyz1234567890";
    let mut input = fixture();
    input.authority.objective = format!("Keep {secret} private");
    input.evidence[0].detail = format!("{secret} {}", "🧭".repeat(300));
    input.roster[0].declared_task = secret.into();
    let package = compile(input, &options()).unwrap();
    assert!(!package.provider_input.contains(secret));
    assert!(package.provider_input.contains("[REDACTED]"));
    assert_eq!(package.manifest.actual_bytes, package.provider_input.len());
    assert!(package.provider_input.len() > package.provider_input.chars().count());
    let mut invalid = fixture();
    invalid.binding.project_id = secret.into();
    assert!(compile(invalid, &options()).is_err());
}

#[test]
fn preview_uses_committed_snapshot_and_does_not_change_evidence_or_receipts() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("context.db"), &[23; 32]).unwrap();
    let service = CoordinatorService::new(store);
    let session = service.begin_execution_lifecycle().unwrap();
    let execute = |revision, operation| {
        let command = Command {
            command_id: uuid::Uuid::new_v4().to_string(),
            expected_revision: revision,
            actor: Actor::User,
            operation,
        };
        if matches!(command.operation, Operation::CreateProject { .. }) {
            service.execute(command).unwrap()
        } else {
            simulation_command::execute(&service, &session, command).unwrap()
        }
    };
    execute(
        0,
        Operation::CreateProject {
            name: "Context test".into(),
            root_path: directory.path().to_string_lossy().into(),
        },
    );
    execute(
        1,
        Operation::ProposeDemoPlan {
            objective: "Test shared context".into(),
            supervisor_provider: Provider::Claude,
            worker_providers: [Provider::Claude, Provider::Codex],
        },
    );
    execute(2, Operation::ConfirmPlan);
    let before = execute(3, Operation::AdvanceSimulation);
    let team = before.team.as_ref().unwrap();
    let request = ContextPreviewRequest {
        recipient_id: team.supervisor.id.clone(),
        expected_revision: before.revision,
        max_bytes: 32_768,
        excluded_event_ids: BTreeSet::new(),
    };
    let package = service.preview_context(&request).unwrap();
    assert!(package.manifest.binding.simulation);
    assert!(package.manifest.binding.account_binding_id.is_none());
    assert!(!package.manifest.included_event_ids.is_empty());
    assert_eq!(
        serde_json::to_value(&before).unwrap(),
        serde_json::to_value(service.snapshot().unwrap()).unwrap()
    );
    let blocked = execute(4, Operation::AdvanceSimulation);
    assert!(service.preview_context(&request).is_err());
    let worker_request = ContextPreviewRequest {
        recipient_id: blocked.team.as_ref().unwrap().workers[1].id.clone(),
        expected_revision: blocked.revision,
        max_bytes: 32_768,
        excluded_event_ids: BTreeSet::new(),
    };
    let worker_context = service.preview_context(&worker_request).unwrap();
    assert!(worker_context
        .provider_input
        .contains("Contract update published"));
    assert!(worker_context
        .provider_input
        .contains("Combined workflow checks pass"));
    assert!(worker_context
        .provider_input
        .contains(&blocked.team.as_ref().unwrap().plan.assignments[0].id));
    let required = blocked
        .events
        .iter()
        .find(|event| event.required_context)
        .unwrap();
    let mut excluded_request = worker_request;
    excluded_request
        .excluded_event_ids
        .insert(required.id.clone());
    assert!(service.preview_context(&excluded_request).is_err());
}

#[test]
fn a_new_team_does_not_relabel_previous_conversation_evidence() {
    let directory = tempfile::tempdir().unwrap();
    let service =
        CoordinatorService::new(Store::open(directory.path().join("scope.db"), &[24; 32]).unwrap());
    let session = service.begin_execution_lifecycle().unwrap();
    let execute = |revision, operation| {
        let command = Command {
            command_id: uuid::Uuid::new_v4().to_string(),
            expected_revision: revision,
            actor: Actor::User,
            operation,
        };
        if matches!(command.operation, Operation::CreateProject { .. }) {
            service.execute(command).unwrap()
        } else {
            simulation_command::execute(&service, &session, command).unwrap()
        }
    };
    execute(
        0,
        Operation::CreateProject {
            name: "Scope test".into(),
            root_path: directory.path().to_string_lossy().into(),
        },
    );
    let proposal = || Operation::ProposeDemoPlan {
        objective: "Current task".into(),
        supervisor_provider: Provider::Claude,
        worker_providers: [Provider::Claude, Provider::Codex],
    };
    execute(1, proposal());
    let old = execute(2, Operation::StopTeam);
    let next = execute(3, proposal());
    assert!(next.events.len() > old.events.len());
    let request = ContextPreviewRequest {
        recipient_id: next.team.as_ref().unwrap().supervisor.id.clone(),
        expected_revision: next.revision,
        max_bytes: 32_768,
        excluded_event_ids: BTreeSet::new(),
    };
    let package = service.preview_context(&request).unwrap();
    assert_eq!(
        package.manifest.included_event_ids,
        vec![next.events.last().unwrap().id.clone()]
    );
    let data: serde_json::Value = serde_json::from_str(&package.provider_input).unwrap();
    assert_eq!(data["evidence"][0]["sourceRevision"], 4);
    for event in old.events {
        assert!(!package.provider_input.contains(&event.id));
    }
    // Legacy records remain readable as history, with absent provenance explicitly absent.
    let mut legacy = serde_json::to_value(next.events.last().unwrap()).unwrap();
    for field in [
        "teamId",
        "conversationId",
        "sourceRevision",
        "requiredContext",
    ] {
        legacy.as_object_mut().unwrap().remove(field);
    }
    let restored: codeswitch_orchestrator::EvidenceEvent = serde_json::from_value(legacy).unwrap();
    assert!(
        restored.team_id.is_none()
            && restored.conversation_id.is_none()
            && restored.source_revision.is_none()
    );
}

fn live_planning_fixture() -> ContextInput {
    let mut input = fixture();
    input.binding.phase = ContextPhase::DraftPlanning { draft_revision: 0 };
    input.binding.simulation = false;
    input.binding.approved_plan_revision = 0;
    input.binding.assignment_id = None;
    input.binding.assignment_generation = None;
    input.binding.account_binding_id = Some("selected-account".into());
    input.binding.account_generation = Some(1);
    input.binding.policy_revision = 1;
    input.roster[0].assignment_id = None;
    input.roster[0].parent_agent_id = None;
    input
        .evidence
        .iter_mut()
        .for_each(|event| event.simulation = false);
    input
}

#[test]
fn initial_planning_has_explicit_phase_without_fabricated_approval_or_workspace() {
    let package = compile(live_planning_fixture(), &options()).unwrap();
    assert_eq!(package.manifest.schema_version, 2);
    assert_eq!(package.manifest.binding.approved_plan_revision, 0);
    assert!(package.manifest.binding.assignment_id.is_none());
    assert!(package.manifest.binding.workspace_id.is_none());
    assert_eq!(package.manifest.delivery_status, "notDelivered");
    let json: serde_json::Value = serde_json::from_str(&package.provider_input).unwrap();
    assert_eq!(json["binding"]["phase"]["type"], "draftPlanning");
    assert_eq!(json["binding"]["phase"]["draftRevision"], 0);
    let mut next = live_planning_fixture();
    next.binding.phase = ContextPhase::DraftPlanning { draft_revision: 1 };
    assert_ne!(
        compile(next, &options()).unwrap().manifest.content_hash,
        package.manifest.content_hash
    );
    for case in 0..6 {
        let mut bad = live_planning_fixture();
        match case {
            0 => bad.binding.assignment_id = Some("fabricated".into()),
            1 => bad.binding.workspace_id = Some("fabricated".into()),
            2 => bad.binding.approved_plan_revision = 1,
            3 => bad.roster[0].parent_agent_id = Some("other-agent".into()),
            4 => bad.binding.account_generation = None,
            _ => bad.binding.phase = ContextPhase::Legacy,
        }
        assert!(compile(bad, &options()).is_err(), "case {case}");
    }
}

#[test]
fn approved_execution_cannot_reuse_draft_or_legacy_context_bindings() {
    let mut supervisor = live_planning_fixture();
    supervisor.binding.phase = ContextPhase::ApprovedExecution;
    assert!(compile(supervisor, &options()).is_err());
    let mut supervisor = live_planning_fixture();
    supervisor.binding.phase = ContextPhase::ApprovedExecution;
    supervisor.binding.approved_plan_revision = 2;
    assert!(compile(supervisor, &options()).is_ok());

    let mut worker = fixture();
    worker.binding.phase = ContextPhase::ApprovedExecution;
    worker.binding.simulation = false;
    worker.binding.account_binding_id = Some("selected-account".into());
    worker.binding.account_generation = Some(1);
    worker.binding.policy_revision = 1;
    worker.binding.workspace_id = Some("workspace".into());
    worker.binding.workspace_generation = Some(1);
    worker
        .evidence
        .iter_mut()
        .for_each(|event| event.simulation = false);
    let mut missing = fixture();
    missing.binding = worker.binding.clone();
    missing
        .evidence
        .iter_mut()
        .for_each(|event| event.simulation = false);
    assert!(compile(missing, &options()).is_err()); // missing authoritative assignment
    worker
        .authority
        .assignments
        .push(codeswitch_orchestrator::Assignment {
            id: "assignment".into(),
            title: "Build task".into(),
            scope: vec!["src".into()],
            acceptance_checks: vec!["Run approved check".into()],
            depends_on: vec![],
            worker_id: "worker".into(),
        });
    assert!(compile(worker, &options()).is_ok());

    let mut legacy = serde_json::to_value(fixture().binding).unwrap();
    legacy.as_object_mut().unwrap().remove("phase");
    let restored: ContextBinding = serde_json::from_value(legacy).unwrap();
    assert_eq!(restored.phase, ContextPhase::Legacy);
    let mut input = fixture();
    input.binding = restored;
    assert!(compile(input, &options()).is_err());
}
