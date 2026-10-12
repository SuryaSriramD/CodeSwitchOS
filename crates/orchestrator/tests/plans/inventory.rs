//! Real encrypted Store records. No project repository or provider resource is
//! opened; ownership covers only the exact plan SQL records committed here.
use super::*;
use codeswitch_storage::{
    InventoryDisposition, InventoryRecordKind, NewEvent, ProjectDeletionInventory, ProjectionGuard,
    ProjectionUpdate,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

fn inventory(f: &Fixture, project: Uuid) -> ProjectDeletionInventory {
    f.store
        .project_deletion_inventory(&project.to_string())
        .unwrap()
}
fn owned(inv: &ProjectDeletionInventory, kind: InventoryRecordKind, id: &str, project: Uuid) {
    let row = inv
        .records
        .iter()
        .find(|r| r.kind == kind && r.id == id)
        .unwrap();
    assert_eq!(row.disposition, InventoryDisposition::ProjectExclusive);
    let owner = row.ownership.as_ref().unwrap();
    assert_eq!(owner.projects, vec![project.to_string()]);
    assert!(!owner.application);
}
fn command_owned(f: &Fixture, command: &PlanCommand, project: Uuid) {
    let inv = inventory(f, project);
    let e = f
        .store
        .load_command_evidence(&projection_key(command.team_id), &command.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(e.events.len(), 1);
    owned(
        &inv,
        InventoryRecordKind::Projection,
        &projection_key(command.team_id),
        project,
    );
    owned(
        &inv,
        InventoryRecordKind::Command,
        &command.command_id,
        project,
    );
    owned(
        &inv,
        InventoryRecordKind::Event,
        &e.events[0].sequence.to_string(),
        project,
    );
    assert_eq!(e.events[0].project_id, project.to_string());
    assert_eq!(e.events[0].payload["teamId"], json!(command.team_id));
    assert_eq!(e.events[0].payload["commandId"], command.command_id);
    assert!(inv.resources.is_empty());
    assert!(!inv.confirmation_available && !inv.domain_coverage_complete && !inv.live_work_settled);
}
fn apply(f: &Fixture, operation: PlanOperation) -> PlanCommand {
    let command = f.command(
        f.registry()
            .snapshot(f.team)
            .unwrap()
            .map_or(0, |s| s.revision),
        operation,
    );
    f.registry().execute(&f.session, &command).unwrap();
    command_owned(f, &command, f.project);
    command
}
fn approve(f: &Fixture) -> PlanCommand {
    let draft = f
        .registry()
        .snapshot(f.team)
        .unwrap()
        .unwrap()
        .draft
        .unwrap();
    apply(
        f,
        PlanOperation::Approve {
            draft_revision: draft.revision,
            content_hash: draft.content_hash,
        },
    )
}
fn old_register_value(f: &Fixture, command: &PlanCommand) -> (Value, NewEvent) {
    let PlanOperation::Register { objective, .. } = &command.operation else {
        panic!("register fixture")
    };
    let provenance = PlanProvenance {
        actor: RecordedPlanActor::User,
        core_instance: f.session.instance(),
        core_generation: f.session.generation(),
        redacted: false,
    };
    let snapshot = TeamPlanSnapshot {
        revision: 1,
        team_id: f.team,
        project_id: f.project,
        conversation_id: f.conversation,
        supervisor_id: f.supervisor,
        supervisor_provider: ProviderKind::Claude,
        supervisor_generation: 1,
        objective_revision: 1,
        objective: objective.clone(),
        draft_revision: 0,
        status: TeamPlanStatus::Empty,
        draft: None,
        approved: None,
        assignment_history: BTreeMap::new(),
        last_change: provenance.clone(),
    };
    let digest = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&(f.session.instance(), f.session.generation(), command)).unwrap()
        )
    );
    let event = NewEvent::new(
        f.project.to_string(),
        "teamPlanChanged",
        json!({
            "teamId":f.team,"conversationId":f.conversation,"revision":1,"commandId":command.command_id,
            "operation":"register","status":"empty","supervisorId":f.supervisor,"supervisorGeneration":1,
            "objectiveRevision":1,"draftRevision":0,"draftHash":null,"approvedPlanRevision":null,"assignmentGenerations":null,
            "provenance":provenance,"evidenceKind":"observed","assignmentEvidenceKind":"declared","simulation":false,"executionEligible":false
        }),
    );
    (json!({"snapshot":snapshot,"commandDigest":digest}), event)
}
fn legacy_register(f: &Fixture) -> PlanCommand {
    let command = f.register_command();
    let (value, event) = old_register_value(f, &command);
    f.store
        .commit_guarded(
            &projection_key(f.team),
            0,
            &command.command_id,
            &value,
            &[event],
            &[ProjectionGuard {
                key: "execution.authority.v1".into(),
                expected_revision: 1,
            }],
        )
        .unwrap();
    command
}
fn overwrite_as_companion(f: &Fixture, expected: u64, value: Value) {
    // A different domain's ordinary commit can rewrite a projection, but cannot
    // thereby become the original plan command/evidence for the plan namespace.
    f.store
        .commit_with_updates(
            "inventory-corruption-fixture",
            0,
            "foreign-companion-write",
            &json!({}),
            &[],
            &[ProjectionUpdate {
                key: projection_key(f.team),
                expected_revision: expected,
                value,
            }],
            &[],
        )
        .unwrap();
}

#[test]
fn new_registration_maps_exact_plan_projection_command_and_original_event_without_resources() {
    let f = Fixture::new();
    let command = f.register_command();
    let (old_value, old_event) = old_register_value(&f, &command);
    let receipt = f.registry().execute(&f.session, &command).unwrap();
    assert!(!receipt.duplicate);
    let e = f
        .store
        .load_command_evidence(&projection_key(f.team), &command.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(e.projection, old_value);
    assert_eq!(e.events[0].payload, old_event.payload);
    assert_eq!(e.events[0].kind, old_event.kind);
    command_owned(&f, &command, f.project);
}
#[test]
fn every_fresh_plan_transition_keeps_exact_project_ownership_and_historical_commands() {
    let f = Fixture::new();
    let register = f.register_command();
    f.registry().execute(&f.session, &register).unwrap();
    let mut commands = vec![register];
    commands.push(apply(
        &f,
        PlanOperation::Propose {
            expected_draft_revision: 0,
            assignments: pair(),
        },
    ));
    commands.push(approve(&f));
    let mut revised = pair();
    revised[0].title = "Revised consumer metadata".into();
    commands.push(apply(
        &f,
        PlanOperation::Propose {
            expected_draft_revision: 1,
            assignments: revised,
        },
    ));
    commands.push(approve(&f));
    commands.push(apply(
        &f,
        PlanOperation::UpdateObjective {
            objective: "Updated exact objective".into(),
        },
    ));
    commands.push(apply(
        &f,
        PlanOperation::ReplaceSupervisor {
            supervisor_id: Uuid::new_v4(),
            provider: ProviderKind::Codex,
        },
    ));
    commands.push(apply(&f, PlanOperation::Stop));
    let inv = inventory(&f, f.project);
    assert_eq!(
        inv.records
            .iter()
            .filter(|r| r.disposition == InventoryDisposition::ProjectExclusive)
            .count(),
        commands.len() * 2 + 1
    );
    for c in commands {
        command_owned(&f, &c, f.project);
    }
}
#[test]
fn supervisor_proposal_maps_the_authenticated_team_project_and_foreign_actor_adds_nothing() {
    let f = Fixture::new();
    f.register();
    let mut command = f.command(
        1,
        PlanOperation::Propose {
            expected_draft_revision: 0,
            assignments: pair(),
        },
    );
    command.actor = PlanActor::Supervisor {
        supervisor_id: f.supervisor,
        generation: 1,
    };
    f.registry().execute(&f.session, &command).unwrap();
    command_owned(&f, &command, f.project);
    let before = inventory(&f, f.project);
    let mut foreign = f.command(2, PlanOperation::Stop);
    foreign.actor = PlanActor::Supervisor {
        supervisor_id: Uuid::new_v4(),
        generation: 1,
    };
    assert!(f.registry().execute(&f.session, &foreign).is_err());
    assert_eq!(inventory(&f, f.project), before);
}
#[test]
fn multiple_teams_and_projects_remain_disjoint_and_no_plan_text_becomes_a_resource() {
    let f = Fixture::new();
    let a = f.register_command();
    f.registry().execute(&f.session, &a).unwrap();
    let mut b = f.register_command();
    b.team_id = Uuid::new_v4();
    f.registry().execute(&f.session, &b).unwrap();
    command_owned(&f, &b, f.project);
    let other = Uuid::new_v4();
    let mut c = f.register_command();
    c.team_id = Uuid::new_v4();
    if let PlanOperation::Register {
        project_id,
        objective,
        ..
    } = &mut c.operation
    {
        *project_id = other;
        *objective = "/original/repo ~/.codex blob://not-a-reference".into();
    }
    f.registry().execute(&f.session, &c).unwrap();
    command_owned(&f, &c, other);
    let inv = inventory(&f, other);
    for previous in [&a, &b] {
        let row = inv
            .records
            .iter()
            .find(|r| r.kind == InventoryRecordKind::Command && r.id == previous.command_id)
            .unwrap();
        assert_eq!(row.disposition, InventoryDisposition::OtherProject);
    }
    assert!(inv.resources.is_empty());
}
#[test]
fn stale_guard_before_commit_leaves_no_inventory_and_exact_command_can_later_commit() {
    let f = Fixture::new();
    let command = f.register_command();
    let before = inventory(&f, f.project);
    assert!(matches!(
        f.registry().execute_with_guards(
            &f.session,
            &command,
            &[ProjectionGuard {
                key: "absent-broker-selection".into(),
                expected_revision: 1
            }]
        ),
        Err(Error::StaleRevision { .. })
    ));
    assert_eq!(inventory(&f, f.project), before);
    assert!(f
        .store
        .load_command_evidence(&projection_key(f.team), &command.command_id)
        .unwrap()
        .is_none());
    f.registry().execute(&f.session, &command).unwrap();
    command_owned(&f, &command, f.project);
}
#[test]
fn ignored_reply_and_actual_store_reopen_recover_one_original_receipt_and_inventory() {
    let f = Fixture::new();
    let command = f.register_command();
    let _discarded_reply = f.registry().execute(&f.session, &command).unwrap();
    let saved = f
        .store
        .load_command_evidence(&projection_key(f.team), &command.command_id)
        .unwrap()
        .unwrap();
    let before = inventory(&f, f.project);
    let Fixture {
        directory,
        store,
        session,
        team,
        project,
        conversation,
        supervisor,
    } = f;
    drop(store);
    let store = Store::open(directory.path().join("plans.db"), &KEY).unwrap();
    let f = Fixture {
        directory,
        store,
        session,
        team,
        project,
        conversation,
        supervisor,
    };
    let receipt = f.registry().execute(&f.session, &command).unwrap();
    assert!(receipt.duplicate);
    assert_eq!(json!(receipt.snapshot), saved.projection["snapshot"]);
    assert_eq!(inventory(&f, f.project), before);
    assert_eq!(
        f.store
            .load_command_evidence(&projection_key(f.team), &command.command_id)
            .unwrap()
            .unwrap(),
        saved
    );
    let mut changed = command;
    changed.operation = PlanOperation::Stop;
    assert!(f.registry().execute(&f.session, &changed).is_err());
    assert_eq!(inventory(&f, f.project), before);
}
#[test]
fn legacy_exact_retry_is_unchanged_unmapped_then_only_new_mutation_gets_ownership() {
    let f = Fixture::new();
    let initial_inventory_commits = inventory(&f, f.project).inventory_commit_records;
    let old = legacy_register(&f);
    let saved = f
        .store
        .load_command_evidence(&projection_key(f.team), &old.command_id)
        .unwrap()
        .unwrap();
    let before = inventory(&f, f.project);
    // This unowned original still adds its two application-owned continuity
    // records (footprint and receipt). It adds no plan ownership receipt.
    assert_eq!(
        before.inventory_commit_records,
        initial_inventory_commits + 2
    );
    let receipt = f.registry().execute(&f.session, &old).unwrap();
    assert!(receipt.duplicate);
    assert_eq!(inventory(&f, f.project), before);
    assert_eq!(json!(receipt.snapshot), saved.projection["snapshot"]);
    let new = apply(
        &f,
        PlanOperation::UpdateObjective {
            objective: "New mapped mutation".into(),
        },
    );
    let inv = inventory(&f, f.project);
    command_owned(&f, &new, f.project);
    for (kind, id) in [
        (InventoryRecordKind::Command, old.command_id.clone()),
        (
            InventoryRecordKind::Event,
            saved.events[0].sequence.to_string(),
        ),
    ] {
        assert_eq!(
            inv.records
                .iter()
                .find(|r| r.kind == kind && r.id == id)
                .unwrap()
                .disposition,
            InventoryDisposition::Unmapped
        );
    }
    assert_eq!(
        f.store
            .load_command_evidence(&projection_key(f.team), &old.command_id)
            .unwrap()
            .unwrap(),
        saved
    );
    assert!(f.registry().execute(&f.session, &old).unwrap().duplicate);
    assert_eq!(inventory(&f, f.project), inv);
}
#[test]
fn valid_shaped_relabel_and_rollback_cannot_become_new_owned_plan_history() {
    for rollback in [false, true] {
        let f = Fixture::new();
        let first = f.register_command();
        f.registry().execute(&f.session, &first).unwrap();
        let original = f
            .store
            .load_projection(&projection_key(f.team))
            .unwrap()
            .unwrap();
        apply(
            &f,
            PlanOperation::UpdateObjective {
                objective: "Current objective".into(),
            },
        );
        let mut value = if rollback {
            original.value
        } else {
            f.store
                .load_projection(&projection_key(f.team))
                .unwrap()
                .unwrap()
                .value
        };
        value["snapshot"]["revision"] = json!(3);
        if !rollback {
            value["snapshot"]["projectId"] = json!(Uuid::new_v4());
        }
        overwrite_as_companion(&f, 2, value);
        let before = inventory(&f, f.project);
        // An ordinary, unindexed Store write clears prior projection attribution.
        // Its new bytes are unmapped; they still cannot mint a fresh plan source.
        let row = before
            .records
            .iter()
            .find(|r| r.kind == InventoryRecordKind::Projection && r.id == projection_key(f.team))
            .unwrap();
        assert_eq!(row.disposition, InventoryDisposition::Unmapped);
        assert!(row.ownership.is_none());
        assert!(f
            .registry()
            .execute(&f.session, &f.command(3, PlanOperation::Stop))
            .is_err());
        assert_eq!(inventory(&f, f.project), before);
    }
}
#[test]
fn missing_original_plan_receipt_and_mismatched_event_project_are_not_blessed() {
    for missing in [true, false] {
        let f = Fixture::new();
        let initial_inventory_commits = inventory(&f, f.project).inventory_commit_records;
        let old = f.register_command();
        let (value, mut event) = old_register_value(&f, &old);
        if missing {
            overwrite_as_companion(&f, 0, value);
        } else {
            event.project_id = Uuid::new_v4().to_string();
            f.store
                .commit(
                    &projection_key(f.team),
                    0,
                    &old.command_id,
                    &value,
                    &[event],
                )
                .unwrap();
        }
        let before = inventory(&f, f.project);
        assert!(f
            .registry()
            .execute(&f.session, &f.command(1, PlanOperation::Stop))
            .is_err());
        assert_eq!(inventory(&f, f.project), before);
        assert_eq!(
            before.inventory_commit_records,
            initial_inventory_commits + 2
        );
    }
}
#[test]
fn simultaneous_duplicate_registration_has_one_ownership_commit_and_immutable_event() {
    let f = Fixture::new();
    let initial_inventory_commits = inventory(&f, f.project).inventory_commit_records;
    let command = f.register_command();
    let barrier = Arc::new(Barrier::new(3));
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let path = f.directory.path().join("plans.db");
            let command = command.clone();
            let session = f.session.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let store = Store::open(path, &KEY).unwrap();
                barrier.wait();
                PlanRegistry::new(&store)
                    .execute(&session, &command)
                    .unwrap()
            })
        })
        .collect();
    barrier.wait();
    let receipts: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(receipts[0].snapshot, receipts[1].snapshot);
    assert_eq!(receipts.iter().filter(|r| r.duplicate).count(), 1);
    // One original plan inventory commit plus its exact protected footprint
    // and continuity receipt. The racing duplicate must add no record at all.
    assert_eq!(
        inventory(&f, f.project).inventory_commit_records,
        initial_inventory_commits + 3
    );
    assert_eq!(
        f.store.replay(&f.project.to_string(), 0, 10).unwrap().len(),
        1
    );
    command_owned(&f, &command, f.project);
}
