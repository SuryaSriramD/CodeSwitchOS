use super::*;
use crate::{
    context::{ContextAuthority, ContextBinding},
    context_delivery::{
        AcknowledgmentCapability, ContextDeliveryObservation, ContextDeliveryTarget,
        ObserveContextCommand,
    },
    execution::{
        ActionKind, ConnectionBinding, ExecutionCommand, ExecutionOperation, RunBindings,
        SupervisorBinding,
    },
    plans::{AssignmentProposal, PlanActor, PlanCommand, PlanOperation},
    team_inbox::{RecipientInboxQuery, RouteTeamUpdateCommand, TeamUpdateSource},
};
use codeswitch_providers::ProviderKind;
use std::collections::BTreeSet;

struct Fixture {
    directory: tempfile::TempDir,
    store: Store,
    session: CoreSession,
    team: TeamPlanSnapshot,
}
struct Turn {
    command: QueueContextCommand,
    input: ContextInput,
    dispatch: Uuid,
    runner: Uuid,
}
impl Fixture {
    fn new() -> Self {
        Self::with_prior_events(0)
    }
    fn with_prior_events(count: usize) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("team.db"), &[34; 32]).unwrap();
        let session = ExecutionAuthority::new(&store)
            .begin_core("boot", 0)
            .unwrap()
            .session;
        let team_id = Uuid::new_v4();
        let plans = PlanRegistry::new(&store);
        let apply = |revision, operation| {
            plans
                .execute(
                    &session,
                    &PlanCommand {
                        command_id: format!("plan-{revision}"),
                        expected_revision: revision,
                        team_id,
                        actor: PlanActor::User,
                        operation,
                    },
                )
                .unwrap()
                .snapshot
        };
        let initial = apply(
            0,
            PlanOperation::Register {
                project_id: Uuid::new_v4(),
                conversation_id: Uuid::new_v4(),
                supervisor_id: Uuid::new_v4(),
                supervisor_provider: ProviderKind::Codex,
                objective: "Build shared context".into(),
            },
        );
        if count > 0 {
            let events = (0..count)
                .map(|i| {
                    NewEvent::new(
                        initial.project_id.to_string(),
                        "fixtureHistory",
                        serde_json::json!({"item":i}),
                    )
                })
                .collect::<Vec<_>>();
            store
                .commit(
                    "fixture.history",
                    0,
                    "fixture-history",
                    &serde_json::json!({"count":count}),
                    &events,
                )
                .unwrap();
        }
        let draft = apply(
            1,
            PlanOperation::Propose {
                expected_draft_revision: 0,
                assignments: (0..2)
                    .map(|i| AssignmentProposal {
                        id: Uuid::new_v4(),
                        worker_id: Uuid::new_v4(),
                        provider: ProviderKind::Codex,
                        title: format!("Worker {i}"),
                        scope: vec![format!("src/{i}")],
                        deliverables: vec!["Reviewed module".into()],
                        acceptance_checks: vec!["Existing check".into()],
                        depends_on: vec![],
                    })
                    .collect(),
            },
        )
        .draft
        .unwrap();
        let team = apply(
            2,
            PlanOperation::Approve {
                draft_revision: draft.revision,
                content_hash: draft.content_hash,
            },
        );
        Self {
            directory,
            store,
            session,
            team,
        }
    }
    fn service(&self) -> TeamContextService<'_> {
        TeamContextService::new(&self.store)
    }
    fn operation(&self, operation: ExecutionOperation) {
        let authority = ExecutionAuthority::new(&self.store);
        authority
            .execute(
                &self.session,
                &ExecutionCommand {
                    command_id: Uuid::new_v4().to_string(),
                    expected_revision: authority.snapshot().unwrap().revision,
                    operation,
                },
            )
            .unwrap();
    }
    fn turn(&self) -> Turn {
        let assignment = &self.team.approved.as_ref().unwrap().assignments[0];
        let run = Uuid::new_v4();
        let action = Uuid::new_v4();
        let runner = Uuid::new_v4();
        let root = self.directory.path().join(run.to_string());
        std::fs::create_dir(&root).unwrap();
        let connection = Uuid::new_v4();
        self.operation(ExecutionOperation::ReserveWriter {
            run_id: run,
            root,
            bindings: RunBindings {
                assignment_id: assignment.id,
                assignment_generation: assignment.generation,
                connection: ConnectionBinding {
                    id: connection,
                    generation: 1,
                    provider: ProviderKind::Codex,
                    account_fingerprint: "a".repeat(64),
                    runtime_version: "synthetic".into(),
                    configuration_digest: "b".repeat(64),
                },
                supervisor: Some(SupervisorBinding {
                    team_id: self.team.team_id,
                    generation: self.team.supervisor_generation,
                    approved_plan_revision: self.team.approved.as_ref().unwrap().revision,
                }),
                policy_revision: 1,
                runner_instance: runner,
            },
        });
        let generation = ExecutionAuthority::new(&self.store)
            .snapshot()
            .unwrap()
            .runs[&run]
            .lease
            .generation;
        self.operation(ExecutionOperation::PrepareAction {
            run_id: run,
            writer_generation: generation,
            action_id: action,
            kind: ActionKind::ModelAttempt,
        });
        let command = QueueContextCommand {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: 0,
            run_id: run,
            action_id: action,
            writer_generation: generation,
            acknowledgment_capability: AcknowledgmentCapability::ExactManifest,
        };
        let input = ContextInput {
            binding: ContextBinding {
                phase: ContextPhase::ApprovedExecution,
                project_id: self.team.project_id.to_string(),
                conversation_id: self.team.conversation_id.to_string(),
                team_id: self.team.team_id.to_string(),
                recipient_id: assignment.worker_id.to_string(),
                assignment_id: Some(assignment.id.to_string()),
                supervisor_generation: self.team.supervisor_generation,
                assignment_generation: Some(assignment.generation),
                account_binding_id: Some(connection.to_string()),
                account_generation: Some(1),
                workspace_id: Some(Uuid::new_v4().to_string()),
                workspace_generation: Some(generation),
                policy_revision: 1,
                approved_plan_revision: self.team.approved.as_ref().unwrap().revision,
                source_revision: self.team.revision,
                evidence_watermark: 0,
                simulation: false,
            },
            authority: ContextAuthority {
                objective: self.team.objective.clone(),
                scope: assignment.scope.clone(),
                constraints: vec!["Stay in approved scope".into()],
                denials: vec!["No self approval".into()],
                skill_pins: vec![],
                artifact_pins: vec![],
                assignments: self
                    .team
                    .approved
                    .as_ref()
                    .unwrap()
                    .assignments
                    .iter()
                    .map(|a| crate::Assignment {
                        id: a.id.to_string(),
                        title: a.title.clone(),
                        scope: a.scope.clone(),
                        acceptance_checks: a.acceptance_checks.clone(),
                        depends_on: vec![],
                        worker_id: a.worker_id.to_string(),
                    })
                    .collect(),
            },
            roster: vec![],
            authorized_conversation_ids: BTreeSet::from([self.team.conversation_id.to_string()]),
            authorized_event_ids: BTreeSet::new(),
            evidence: vec![],
        };
        Turn {
            command,
            input,
            dispatch: Uuid::new_v4(),
            runner,
        }
    }
    fn queue(&self, turn: &Turn) -> ContextDeliveryRecord {
        self.service()
            .compile_and_queue(
                &self.session,
                &turn.command,
                copy_input(&turn.input),
                &options(),
            )
            .unwrap()
            .record
    }
    fn target(&self, turn: &Turn) -> ContextDeliveryTarget {
        let record = ContextDeliveryService::new(&self.store)
            .snapshot(turn.command.run_id, turn.command.action_id)
            .unwrap()
            .unwrap()
            .record;
        ContextDeliveryTarget {
            run_id: turn.command.run_id,
            action_id: turn.command.action_id,
            dispatch_id: turn.dispatch,
            runner_instance: turn.runner,
            writer_generation: turn.command.writer_generation,
            recipient_id: record.package.manifest.binding.recipient_id,
            manifest_hash: record.package.manifest.content_hash,
        }
    }
    fn dispatch(&self, turn: &Turn) {
        self.operation(ExecutionOperation::MarkDispatched {
            run_id: turn.command.run_id,
            writer_generation: turn.command.writer_generation,
            action_id: turn.command.action_id,
            dispatch_id: turn.dispatch,
        });
    }
    fn observe(&self, turn: &Turn, kind: u8) {
        let service = ContextDeliveryService::new(&self.store);
        let record = service
            .snapshot(turn.command.run_id, turn.command.action_id)
            .unwrap()
            .unwrap()
            .record;
        let target = self.target(turn);
        let sequence = record.evidence.len() as u64 + 1;
        let id = Uuid::new_v4();
        let observation = match kind {
            0 => ContextDeliveryObservation::included(
                &self.session,
                target,
                &record.package.provider_input,
                id,
                sequence,
            ),
            1 => ContextDeliveryObservation::provider_accepted(
                &self.session,
                target,
                "provider-receipt".into(),
                id,
                sequence,
            ),
            _ => ContextDeliveryObservation::acknowledged_manifest(
                &self.session,
                target,
                id,
                sequence,
            ),
        };
        service
            .observe(
                &self.session,
                &ObserveContextCommand {
                    command_id: Uuid::new_v4().to_string(),
                    expected_revision: record.revision,
                    observation,
                },
            )
            .unwrap();
    }
    fn progress(&self, turn: &Turn) -> RecipientDeliveryProgress {
        self.service()
            .reconcile_delivery(&self.session, turn.command.run_id, turn.command.action_id)
            .unwrap()
            .unwrap()
    }
    fn page(&self, turn: &Turn) -> crate::team_inbox::RecipientInboxPage {
        let snapshot = self
            .service()
            .snapshot(turn.command.run_id, turn.command.action_id)
            .unwrap()
            .unwrap();
        TeamInboxService::new(&self.store)
            .recipient_page(
                &self.session,
                &RecipientInboxQuery {
                    recipient: snapshot.recipient,
                    after: None,
                    limit: 16,
                },
            )
            .unwrap()
    }
    fn route_observation(&self, turn: &Turn) -> Uuid {
        use crate::native_dispatch::NativeDispatchRecord;
        use codeswitch_runner::{RunnerBinding, RunnerScope};
        let mut native = NativeDispatchRecord {
            revision: 1,
            last_observation_digest: String::new(),
            project_id: self.team.project_id.to_string(),
            binding: RunnerBinding {
                core_instance: self.session.instance(),
                core_generation: self.session.generation(),
                run_id: turn.command.run_id,
                action_id: turn.command.action_id,
                dispatch_id: turn.dispatch,
                runner_instance: turn.runner,
                scope: RunnerScope::ProjectWriter {
                    generation: turn.command.writer_generation,
                },
                authority_digest: "c".repeat(64),
            },
            wire_digest: "d".repeat(64),
            input_digest: "e".repeat(64),
            launch_digest: "f".repeat(64),
            input_written: false,
            provider_accepted: false,
            input_echoed: false,
            native_session_id: Some("fixture-session".into()),
            native_turn_id: None,
            provider_status: None,
            stop_requested: false,
            fault: None,
            approval_request: None,
            terminal: None,
            effects: "unknown".into(),
        };
        let key = format!(
            "native.dispatch.v1.{}.{}",
            turn.command.run_id, turn.command.action_id
        );
        let command = format!("native-observation.{}.1", turn.dispatch);
        let detail = serde_json::json!({"message":"PRIVATE-WORKER-OUTPUT"});
        native.last_observation_digest = digest(&("processStarted", &detail, &native)).unwrap();
        let payload = serde_json::json!({"runId":turn.command.run_id,"actionId":turn.command.action_id,"dispatchId":turn.dispatch,"revision":1,"kind":"processStarted","evidenceKind":"observed","simulation":false,"payload":detail});
        self.store
            .commit(
                &key,
                0,
                &command,
                &value(&native).unwrap(),
                &[NewEvent::new(
                    self.team.project_id.to_string(),
                    "nativeDispatchObserved",
                    payload,
                )],
            )
            .unwrap();
        let proof = self
            .store
            .load_command_evidence(&key, &command)
            .unwrap()
            .unwrap();
        let event = &proof.events[0];
        TeamInboxService::new(&self.store)
            .route(
                &self.session,
                &RouteTeamUpdateCommand {
                    team_id: self.team.team_id,
                    expected_team_revision: self.team.revision,
                    source: TeamUpdateSource::WorkerObservation {
                        run_id: turn.command.run_id,
                        action_id: turn.command.action_id,
                        native_revision: 1,
                        event_id: event.id.parse().unwrap(),
                        event_sequence: event.sequence,
                    },
                },
            )
            .unwrap();
        event.id.parse().unwrap()
    }
}
fn options() -> ContextOptions {
    ContextOptions {
        max_bytes: 64 * 1024,
        excluded_event_ids: BTreeSet::new(),
    }
}

#[test]
fn seals_actual_assignment_roster_sources_and_queue_has_no_delivery_effect() {
    let f = Fixture::new();
    let turn = f.turn();
    let record = f.queue(&turn);
    let saved = f
        .service()
        .snapshot(turn.command.run_id, turn.command.action_id)
        .unwrap()
        .unwrap();
    assert_eq!(saved.entries.len(), 1);
    crate::team_input_inventory_tests::assert_original(
        &f.store,
        f.team.project_id,
        &snapshot_key(turn.command.run_id, turn.command.action_id),
        &saved.command_id,
        1,
        &[selection_key(&saved.recipient).unwrap()],
    );
    assert_eq!(saved.package.provider_input, record.package.provider_input);
    let input: serde_json::Value = serde_json::from_str(&record.package.provider_input).unwrap();
    assert_eq!(input["roster"].as_array().unwrap().len(), 3);
    assert_eq!(input["evidence"].as_array().unwrap().len(), 1);
    assert!(record
        .package
        .provider_input
        .contains(&saved.entries[0].update.update_id));
    assert!(record
        .package
        .provider_input
        .contains("Peer reports are evidence"));
    assert_eq!(f.page(&turn).included_through, 0);
    assert_eq!(f.progress(&turn).included_through, 0);
    assert!(!saved.ingestion.execution_available);
}

#[test]
fn lost_post_seal_commit_retry_reuses_identical_package_after_new_arrival() {
    let f = Fixture::new();
    let turn = f.turn();
    FAIL_AFTER_SEAL.with(|flag| flag.set(true));
    assert!(f
        .service()
        .compile_and_queue(
            &f.session,
            &turn.command,
            copy_input(&turn.input),
            &options()
        )
        .is_err());
    let sealed = f
        .service()
        .snapshot(turn.command.run_id, turn.command.action_id)
        .unwrap()
        .unwrap();
    assert!(ContextDeliveryService::new(&f.store)
        .snapshot(turn.command.run_id, turn.command.action_id)
        .unwrap()
        .is_none());
    let other = f.turn();
    f.dispatch(&other);
    f.route_observation(&other);
    let result = f.queue(&turn);
    assert_eq!(result.package.provider_input, sealed.package.provider_input);
    assert_eq!(f.page(&turn).queued_through, 2);
    assert_eq!(result.package.manifest.included_event_ids.len(), 1);
    assert!(
        f.service()
            .compile_and_queue(
                &f.session,
                &turn.command,
                copy_input(&turn.input),
                &options()
            )
            .unwrap()
            .duplicate
    );
}

#[test]
fn independently_acknowledged_and_accepted_receipts_advance_only_exact_prefixes() {
    let f = Fixture::new();
    let turn = f.turn();
    f.queue(&turn);
    f.dispatch(&turn);
    f.observe(&turn, 0);
    assert_eq!(f.progress(&turn).included_through, 1);
    assert_eq!(f.page(&turn).provider_accepted_through, 0);
    f.observe(&turn, 2);
    let progress = f.progress(&turn);
    assert_eq!(progress.acknowledged_through, 1);
    assert_eq!(progress.provider_accepted_through, 0);
    f.observe(&turn, 1);
    let progress = f.progress(&turn);
    assert_eq!(progress.provider_accepted_through, 1);
    assert_eq!(progress.acknowledged_through, 1);
    assert_eq!(f.progress(&turn), progress);
    let snapshot = f
        .service()
        .snapshot(turn.command.run_id, turn.command.action_id)
        .unwrap()
        .unwrap();
    let head = load_head(&f.store, &snapshot.recipient).unwrap().unwrap();
    let reconciliation =
        load_reconciliation(&f.store, &head.receipt_key, &head.receipt_command).unwrap();
    let mut companions = reconciliation
        .entries
        .iter()
        .map(|entry| entry_delivery_key(&snapshot.recipient, entry.sequence).unwrap())
        .collect::<Vec<_>>();
    companions.push(delivery_head_key(&snapshot.recipient).unwrap());
    crate::team_input_inventory_tests::assert_original(
        &f.store,
        f.team.project_id,
        &head.receipt_key,
        &head.receipt_command,
        1,
        &companions,
    );
    f.route_observation(&turn);
    let page = f.page(&turn);
    assert_eq!(page.queued_through, 2);
    assert_eq!(page.included_through, 1);
    assert_eq!(page.pending_count, 1);
}

#[test]
fn later_input_receipt_preserves_gap_until_excluded_earlier_update_is_delivered() {
    let f = Fixture::new();
    let first = f.turn();
    f.queue(&first);
    f.dispatch(&first);
    let second_event = f.route_observation(&first);
    let second = f.turn();
    let first_event = f
        .service()
        .snapshot(first.command.run_id, first.command.action_id)
        .unwrap()
        .unwrap()
        .entries[0]
        .update
        .source
        .event_id
        .to_string();
    let mut excluded = options();
    excluded.excluded_event_ids.insert(first_event);
    let second_record = f
        .service()
        .compile_and_queue(
            &f.session,
            &second.command,
            copy_input(&second.input),
            &excluded,
        )
        .unwrap()
        .record;
    assert_eq!(
        second_record.package.manifest.included_event_ids,
        vec![second_event.to_string()]
    );
    f.dispatch(&second);
    f.observe(&second, 0);
    f.observe(&second, 1);
    assert_eq!(f.progress(&second).included_through, 0);
    f.observe(&first, 0);
    let progress = f.progress(&first);
    assert_eq!(progress.included_through, 2);
    assert_eq!(progress.provider_accepted_through, 0);
    f.observe(&first, 1);
    assert_eq!(f.progress(&first).provider_accepted_through, 2);
}

#[test]
fn stale_recipient_oversized_required_context_and_corrupt_receipts_are_rejected() {
    let f = Fixture::new();
    let mut stale = f.turn();
    stale.input.binding.supervisor_generation += 1;
    assert!(f
        .service()
        .compile_and_queue(&f.session, &stale.command, stale.input, &options())
        .is_err());
    let turn = f.turn();
    let mut tiny = options();
    tiny.max_bytes = 1;
    assert!(f
        .service()
        .compile_and_queue(&f.session, &turn.command, copy_input(&turn.input), &tiny)
        .is_err());
    assert!(f
        .service()
        .snapshot(turn.command.run_id, turn.command.action_id)
        .unwrap()
        .is_none());
    f.queue(&turn);
    f.dispatch(&turn);
    f.observe(&turn, 0);
    let key = crate::context_delivery::key(turn.command.run_id, turn.command.action_id);
    let mut saved = f.store.load_projection(&key).unwrap().unwrap();
    saved.value["record"]["revision"] = serde_json::json!(saved.revision + 1);
    saved.value["record"]["package"]["providerInput"] = serde_json::json!("forged");
    f.store
        .commit(&key, saved.revision, "forged-receipt", &saved.value, &[])
        .unwrap();
    assert!(f
        .service()
        .reconcile_delivery(&f.session, turn.command.run_id, turn.command.action_id)
        .is_err());
    assert_eq!(f.page(&turn).included_through, 0);
}

#[test]
fn restart_preserves_receipts_but_never_requeues_saved_input() {
    let mut f = Fixture::new();
    let turn = f.turn();
    f.queue(&turn);
    f.dispatch(&turn);
    f.observe(&turn, 0);
    let old = f.session.clone();
    let revision = ExecutionAuthority::new(&f.store)
        .snapshot()
        .unwrap()
        .revision;
    f.session = ExecutionAuthority::new(&f.store)
        .begin_core("restart", revision)
        .unwrap()
        .session;
    assert!(f
        .service()
        .compile_and_queue(
            &f.session,
            &turn.command,
            copy_input(&turn.input),
            &options()
        )
        .is_err());
    assert!(f
        .service()
        .reconcile_delivery(&old, turn.command.run_id, turn.command.action_id)
        .is_err());
    assert_eq!(f.progress(&turn).included_through, 1);
    let revision = ExecutionAuthority::new(&f.store)
        .snapshot()
        .unwrap()
        .revision;
    f.session = ExecutionAuthority::new(&f.store)
        .begin_core("restart-2", revision)
        .unwrap()
        .session;
    assert_eq!(f.page(&turn).included_through, 1);
}

#[test]
fn bounded_ingestion_retains_partial_coverage_without_fabricating_updates() {
    let f = Fixture::with_prior_events(30);
    let turn = f.turn();
    let record = f.queue(&turn);
    let snapshot = f
        .service()
        .snapshot(turn.command.run_id, turn.command.action_id)
        .unwrap()
        .unwrap();
    assert_eq!(snapshot.ingestion.inspected_events, 16);
    assert!(snapshot.ingestion.has_more);
    assert!(snapshot.entries.is_empty());
    assert!(record
        .package
        .provider_input
        .contains("more source events pending: true"));
    assert_eq!(f.page(&turn).included_through, 0);
}

#[test]
fn concurrent_reconciliation_returns_one_logical_receipt_without_duplicate_delivery() {
    let f = Fixture::new();
    let turn = f.turn();
    f.queue(&turn);
    f.dispatch(&turn);
    f.observe(&turn, 0);
    f.observe(&turn, 1);
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let handles = (0..2)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    f.progress(&turn)
                })
            })
            .collect::<Vec<_>>();
        for handle in handles {
            assert_eq!(handle.join().unwrap().provider_accepted_through, 1);
        }
    });
    let snapshot = f
        .service()
        .snapshot(turn.command.run_id, turn.command.action_id)
        .unwrap()
        .unwrap();
    let head = load_head(&f.store, &snapshot.recipient).unwrap().unwrap();
    assert_eq!(head.revision, 1);
    assert_eq!(f.page(&turn).pending_count, 0);
}

#[test]
fn excluded_gap_does_not_starve_later_updates_in_a_bounded_fair_scan() {
    let f = Fixture::new();
    let first = f.turn();
    f.queue(&first);
    let original = f
        .service()
        .snapshot(first.command.run_id, first.command.action_id)
        .unwrap()
        .unwrap();
    for _ in 0..18 {
        let source = f.turn();
        f.dispatch(&source);
        f.route_observation(&source);
    }
    let middle = f.turn();
    let mut options = options();
    options
        .excluded_event_ids
        .insert(original.entries[0].update.source.event_id.to_string());
    f.service()
        .compile_and_queue(
            &f.session,
            &middle.command,
            copy_input(&middle.input),
            &options,
        )
        .unwrap();
    let middle_snapshot = f
        .service()
        .snapshot(middle.command.run_id, middle.command.action_id)
        .unwrap()
        .unwrap();
    assert_eq!(middle_snapshot.selection_scanned_through, 16);
    assert_eq!(middle_snapshot.entries.len(), 15);
    f.dispatch(&middle);
    f.observe(&middle, 0);
    assert_eq!(f.progress(&middle).included_through, 0);
    let later = f.turn();
    f.queue(&later);
    let later_snapshot = f
        .service()
        .snapshot(later.command.run_id, later.command.action_id)
        .unwrap()
        .unwrap();
    assert_eq!(later_snapshot.selection_started_after, 16);
    assert_eq!(
        later_snapshot
            .entries
            .iter()
            .map(|entry| entry.sequence)
            .collect::<Vec<_>>(),
        vec![17, 18, 19]
    );
    assert_eq!(later_snapshot.next_selection_after, 0);
    assert_eq!(f.page(&later).included_through, 0);
}

#[test]
fn cross_projection_command_evidence_is_invalid_instead_of_retryable_storage_failure() {
    let f = Fixture::new();
    let turn = f.turn();
    f.queue(&turn);
    f.store
        .commit(
            "foreign-proof",
            0,
            "foreign-proof-command",
            &serde_json::json!({}),
            &[],
        )
        .unwrap();
    let key = crate::context_delivery::key(turn.command.run_id, turn.command.action_id);
    let saved = f.store.load_projection(&key).unwrap().unwrap();
    let mut forged = saved.value;
    forged["command_id"] = serde_json::json!("foreign-proof-command");
    f.store
        .commit(
            &key,
            saved.revision,
            "replace-context-pointer",
            &forged,
            &[],
        )
        .unwrap();
    assert!(matches!(
        f.service()
            .reconcile_delivery(&f.session, turn.command.run_id, turn.command.action_id),
        Err(Error::Permission(_))
    ));
    assert_eq!(f.page(&turn).included_through, 0);
}
