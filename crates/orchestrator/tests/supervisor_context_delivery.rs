use codeswitch_orchestrator::{context::*, context_delivery::*, execution::*, EvidenceKind};
use codeswitch_providers::ProviderKind;
use codeswitch_storage::Store;
use std::{
    collections::BTreeSet,
    sync::{Arc, Barrier},
};
use uuid::Uuid;

const KEY: [u8; 32] = [69; 32];
struct Fixture {
    directory: tempfile::TempDir,
    store: Store,
    session: CoreSession,
    run: SupervisorExecutionRun,
    action: Uuid,
}
impl Fixture {
    fn new(phase: SupervisorRunPhase) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("context.db"), &KEY).unwrap();
        let authority = ExecutionAuthority::new(&store);
        let session = authority.begin_core("boot", 0).unwrap().session;
        let run_id = Uuid::new_v4();
        let bindings = SupervisorRunBindings {
            project_id: Uuid::new_v4(),
            conversation_id: Uuid::new_v4(),
            supervisor_id: Uuid::new_v4(),
            team_id: Uuid::new_v4(),
            supervisor_generation: 3,
            phase,
            connection: ConnectionBinding {
                id: Uuid::new_v4(),
                generation: 2,
                provider: ProviderKind::Codex,
                account_fingerprint: "a".repeat(64),
                runtime_version: "fixture-1".into(),
                configuration_digest: "b".repeat(64),
            },
            policy_revision: 4,
            runner_instance: Uuid::new_v4(),
        };
        let state = authority
            .execute(
                &session,
                &execution_command(
                    1,
                    ExecutionOperation::RegisterSupervisor { run_id, bindings },
                ),
            )
            .unwrap()
            .snapshot;
        let generation = state.supervisor_runs[&run_id].generation;
        let action = Uuid::new_v4();
        let state = authority
            .execute(
                &session,
                &execution_command(
                    2,
                    ExecutionOperation::PrepareSupervisorAction {
                        run_id,
                        generation,
                        action_id: action,
                        kind: ActionKind::ModelAttempt,
                    },
                ),
            )
            .unwrap()
            .snapshot;
        Self {
            directory,
            store,
            session,
            run: state.supervisor_runs[&run_id].clone(),
            action,
        }
    }
    fn database(&self) -> std::path::PathBuf {
        self.directory.path().join("context.db")
    }
    fn planning() -> Self {
        Self::new(SupervisorRunPhase::Planning {
            objective_revision: 5,
            draft_revision: 0,
        })
    }
    fn input(&self) -> ContextInput {
        input_for(&self.run)
    }
    fn queue_command(&self, capability: AcknowledgmentCapability) -> QueueSupervisorContextCommand {
        QueueSupervisorContextCommand {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: 0,
            run_id: self.run.id,
            action_id: self.action,
            run_generation: self.run.generation,
            phase: self.run.bindings.phase.clone(),
            acknowledgment_capability: capability,
        }
    }
    fn queue(&self, capability: AcknowledgmentCapability) -> SupervisorContextDeliveryRecord {
        ContextDeliveryService::new(&self.store)
            .compile_and_queue_supervisor(
                &self.session,
                &self.queue_command(capability),
                self.input(),
                &options(),
            )
            .unwrap()
            .record
    }
    fn dispatch(
        &self,
        record: &SupervisorContextDeliveryRecord,
    ) -> SupervisorContextDeliveryTarget {
        let authority = ExecutionAuthority::new(&self.store);
        let dispatch_id = Uuid::new_v4();
        authority
            .execute(
                &self.session,
                &execution_command(
                    authority.snapshot().unwrap().revision,
                    ExecutionOperation::MarkSupervisorDispatched {
                        run_id: self.run.id,
                        generation: self.run.generation,
                        action_id: self.action,
                        dispatch_id,
                    },
                ),
            )
            .unwrap();
        SupervisorContextDeliveryTarget {
            run_id: self.run.id,
            action_id: self.action,
            dispatch_id,
            runner_instance: self.run.bindings.runner_instance,
            run_generation: self.run.generation,
            recipient_id: record.package.manifest.binding.recipient_id.clone(),
            manifest_hash: record.package.manifest.content_hash.clone(),
        }
    }
    fn observe(
        &self,
        revision: u64,
        observation: SupervisorContextDeliveryObservation,
    ) -> SupervisorContextDeliveryRecord {
        ContextDeliveryService::new(&self.store)
            .observe_supervisor(&self.session, &observe_command(revision, observation))
            .unwrap()
            .record
    }
}
fn execution_command(expected_revision: u64, operation: ExecutionOperation) -> ExecutionCommand {
    ExecutionCommand {
        command_id: Uuid::new_v4().to_string(),
        expected_revision,
        operation,
    }
}
fn observe_command(
    expected_revision: u64,
    observation: SupervisorContextDeliveryObservation,
) -> ObserveSupervisorContextCommand {
    ObserveSupervisorContextCommand {
        command_id: Uuid::new_v4().to_string(),
        expected_revision,
        observation,
    }
}
fn options() -> ContextOptions {
    ContextOptions {
        max_bytes: 16384,
        excluded_event_ids: BTreeSet::new(),
    }
}
fn input_for(run: &SupervisorExecutionRun) -> ContextInput {
    let binding = &run.bindings;
    let (phase, approved_plan_revision) = match binding.phase {
        SupervisorRunPhase::Planning { draft_revision, .. } => {
            (ContextPhase::DraftPlanning { draft_revision }, 0)
        }
        SupervisorRunPhase::Review {
            approved_plan_revision,
        } => (ContextPhase::ApprovedExecution, approved_plan_revision),
    };
    ContextInput {
        binding: ContextBinding {
            phase,
            project_id: binding.project_id.to_string(),
            conversation_id: binding.conversation_id.to_string(),
            team_id: binding.team_id.to_string(),
            recipient_id: binding.supervisor_id.to_string(),
            assignment_id: None,
            assignment_generation: None,
            supervisor_generation: binding.supervisor_generation,
            workspace_id: None,
            workspace_generation: None,
            account_binding_id: Some(binding.connection.id.to_string()),
            account_generation: Some(binding.connection.generation),
            policy_revision: binding.policy_revision,
            approved_plan_revision,
            source_revision: 1,
            evidence_watermark: 1,
            simulation: false,
        },
        authority: ContextAuthority {
            objective: "Plan two assignments from approved project evidence".into(),
            scope: vec!["Coordinate approved work".into()],
            constraints: vec![],
            denials: vec!["No shell or project writes".into()],
            skill_pins: vec![],
            artifact_pins: vec![],
            assignments: vec![],
        },
        roster: vec![ContextParticipant {
            agent_id: binding.supervisor_id.to_string(),
            parent_agent_id: None,
            assignment_id: None,
            generation: binding.supervisor_generation,
            status: "planning".into(),
            declared_task: "Propose work".into(),
            last_received_watermark: 0,
            observation_coverage: "unavailable".into(),
        }],
        authorized_conversation_ids: BTreeSet::from([binding.conversation_id.to_string()]),
        authorized_event_ids: BTreeSet::from(["event-1".into()]),
        evidence: vec![ContextEvidence {
            event_id: "event-1".into(),
            project_id: binding.project_id.to_string(),
            conversation_id: binding.conversation_id.to_string(),
            actor_id: "user".into(),
            sequence: 1,
            source_revision: 1,
            kind: EvidenceKind::Declared,
            title: "Objective".into(),
            detail: "Implement the selected objective".into(),
            simulation: false,
            required: true,
            priority: 0,
        }],
    }
}

#[test]
fn initial_planning_and_review_queue_without_a_worker_or_physical_workspace() {
    for phase in [
        SupervisorRunPhase::Planning {
            objective_revision: 5,
            draft_revision: 0,
        },
        SupervisorRunPhase::Review {
            approved_plan_revision: 7,
        },
    ] {
        let fixture = Fixture::new(phase.clone());
        let before = ExecutionAuthority::new(&fixture.store).snapshot().unwrap();
        let preview = compile(fixture.input(), &options()).unwrap();
        let record = fixture.queue(AcknowledgmentCapability::Unavailable);
        assert_eq!(record.binding.execution.phase, phase);
        assert_eq!(record.package.provider_input, preview.provider_input);
        assert_eq!(record.state, ContextDeliveryState::Queued);
        assert_eq!(record.package.manifest.delivery_status, "notDelivered");
        assert_eq!(
            serde_json::to_value(&record.binding)
                .unwrap()
                .get("physicalWorkspace"),
            None
        );
        assert_eq!(
            serde_json::to_value(&record.binding)
                .unwrap()
                .get("writerGeneration"),
            None
        );
        assert!(record.package.manifest.binding.assignment_id.is_none());
        assert!(record.package.manifest.binding.workspace_id.is_none());
        let reopened = Store::open(fixture.database(), &KEY).unwrap();
        let snapshot = ContextDeliveryService::new(&reopened)
            .supervisor_snapshot(fixture.run.id, fixture.action)
            .unwrap()
            .unwrap();
        assert!(!snapshot.recovery_required);
        assert_eq!(
            serde_json::to_value(snapshot.record).unwrap(),
            serde_json::to_value(record).unwrap()
        );
        assert_eq!(
            before,
            ExecutionAuthority::new(&fixture.store).snapshot().unwrap()
        );
        assert!(before.runs.is_empty());
        assert!(ContextDeliveryService::new(&fixture.store)
            .snapshot(fixture.run.id, fixture.action)
            .unwrap()
            .is_none());
    }
}

#[test]
fn exact_logical_identity_phase_and_root_roster_cannot_be_replaced() {
    for phase in [
        SupervisorRunPhase::Planning {
            objective_revision: 5,
            draft_revision: 0,
        },
        SupervisorRunPhase::Review {
            approved_plan_revision: 7,
        },
    ] {
        let fixture = Fixture::new(phase);
        let service = ContextDeliveryService::new(&fixture.store);
        for case in 0..18 {
            let mut input = fixture.input();
            let mut command = fixture.queue_command(AcknowledgmentCapability::Unavailable);
            match case {
                0 => {
                    input.binding.project_id = Uuid::new_v4().to_string();
                    input.evidence[0].project_id = input.binding.project_id.clone();
                }
                1 => {
                    input.binding.conversation_id = Uuid::new_v4().to_string();
                    input
                        .authorized_conversation_ids
                        .insert(input.binding.conversation_id.clone());
                }
                2 => {
                    input.binding.recipient_id = Uuid::new_v4().to_string();
                    input.roster[0].agent_id = input.binding.recipient_id.clone();
                }
                3 => input.binding.team_id = Uuid::new_v4().to_string(),
                4 => {
                    input.binding.supervisor_generation += 1;
                    input.roster[0].generation += 1;
                }
                5 => input.binding.account_binding_id = Some(Uuid::new_v4().to_string()),
                6 => input.binding.account_generation = Some(99),
                7 => input.binding.policy_revision += 1,
                8 => input.binding.assignment_id = Some(Uuid::new_v4().to_string()),
                9 => input.binding.assignment_generation = Some(1),
                10 => input.binding.workspace_id = Some(Uuid::new_v4().to_string()),
                11 => input.binding.workspace_generation = Some(1),
                12 => input.binding.approved_plan_revision += 1,
                13 => {
                    input.binding.phase = ContextPhase::Simulation;
                    input.binding.simulation = true;
                }
                14 => input.roster[0].generation += 1,
                15 => input.roster[0].parent_agent_id = Some(Uuid::new_v4().to_string()),
                16 => command.run_generation += 1,
                _ => {
                    command.phase = SupervisorRunPhase::Planning {
                        objective_revision: 999,
                        draft_revision: 0,
                    }
                }
            }
            assert!(
                service
                    .compile_and_queue_supervisor(&fixture.session, &command, input, &options())
                    .is_err(),
                "case {case}"
            );
        }
        assert!(service
            .supervisor_snapshot(fixture.run.id, fixture.action)
            .unwrap()
            .is_none());
    }
}

#[test]
fn supervisor_observations_require_exact_bytes_and_qualified_receipts() {
    let fixture = Fixture::planning();
    let record = fixture.queue(AcknowledgmentCapability::ExactManifest);
    let target = fixture.dispatch(&record);
    let service = ContextDeliveryService::new(&fixture.store);
    let early = SupervisorContextDeliveryObservation::provider_accepted(
        &fixture.session,
        target.clone(),
        "turn-1".into(),
        Uuid::new_v4(),
        1,
    );
    assert!(service
        .observe_supervisor(&fixture.session, &observe_command(1, early))
        .is_err());
    let wrong = SupervisorContextDeliveryObservation::included(
        &fixture.session,
        target.clone(),
        "wrong bytes",
        Uuid::new_v4(),
        1,
    );
    assert!(service
        .observe_supervisor(&fixture.session, &observe_command(1, wrong))
        .is_err());
    let included = fixture.observe(
        1,
        SupervisorContextDeliveryObservation::included(
            &fixture.session,
            target.clone(),
            &record.package.provider_input,
            Uuid::new_v4(),
            1,
        ),
    );
    assert_eq!(included.state, ContextDeliveryState::Included);
    let accepted = fixture.observe(
        2,
        SupervisorContextDeliveryObservation::provider_accepted(
            &fixture.session,
            target.clone(),
            "turn-1".into(),
            Uuid::new_v4(),
            2,
        ),
    );
    assert_eq!(accepted.state, ContextDeliveryState::ProviderAccepted);
    assert!(!accepted.whole_manifest_acknowledged);
    let acknowledged = fixture.observe(
        3,
        SupervisorContextDeliveryObservation::acknowledged_manifest(
            &fixture.session,
            target,
            Uuid::new_v4(),
            3,
        ),
    );
    assert_eq!(acknowledged.state, ContextDeliveryState::Acknowledged);
    assert_eq!(
        acknowledged.acknowledged_event_ids,
        BTreeSet::from(["event-1".into()])
    );
    assert_eq!(
        serde_json::to_value(acknowledged.package).unwrap(),
        serde_json::to_value(record.package).unwrap()
    );
}

#[test]
fn supervisor_acceptance_after_manifest_acknowledgment_is_separate_and_not_repeatable() {
    let fixture = Fixture::planning();
    let queued = fixture.queue(AcknowledgmentCapability::ExactManifest);
    let target = fixture.dispatch(&queued);
    fixture.observe(
        1,
        SupervisorContextDeliveryObservation::included(
            &fixture.session,
            target.clone(),
            &queued.package.provider_input,
            Uuid::new_v4(),
            1,
        ),
    );
    let acknowledged = fixture.observe(
        2,
        SupervisorContextDeliveryObservation::acknowledged_manifest(
            &fixture.session,
            target.clone(),
            Uuid::new_v4(),
            2,
        ),
    );
    assert_eq!(acknowledged.state, ContextDeliveryState::Acknowledged);
    assert!(!acknowledged
        .evidence
        .iter()
        .any(|e| matches!(e.kind, DeliveryEvidenceKind::ProviderAccepted { .. })));
    let accepted = fixture.observe(
        3,
        SupervisorContextDeliveryObservation::provider_accepted(
            &fixture.session,
            target.clone(),
            "late-acceptance".into(),
            Uuid::new_v4(),
            3,
        ),
    );
    assert_eq!(accepted.state, ContextDeliveryState::Acknowledged);
    assert!(accepted.whole_manifest_acknowledged);
    let service = ContextDeliveryService::new(&fixture.store);
    assert!(service
        .observe_supervisor(
            &fixture.session,
            &observe_command(
                4,
                SupervisorContextDeliveryObservation::provider_accepted(
                    &fixture.session,
                    target,
                    "late-acceptance".into(),
                    Uuid::new_v4(),
                    4
                )
            )
        )
        .is_err());
    let saved = service
        .supervisor_snapshot(fixture.run.id, fixture.action)
        .unwrap()
        .unwrap();
    assert_eq!(saved.record.revision, 4);
    assert_eq!(saved.record.evidence.len(), 3);
}

#[test]
fn supervisor_dispatch_and_observation_bindings_are_exact_and_receipts_are_historical() {
    let fixture = Fixture::planning();
    let service = ContextDeliveryService::new(&fixture.store);
    let command = fixture.queue_command(AcknowledgmentCapability::Unavailable);
    let queued = service
        .compile_and_queue_supervisor(&fixture.session, &command, fixture.input(), &options())
        .unwrap();
    let target = fixture.dispatch(&queued.record);
    for case in 0..7 {
        let mut wrong = target.clone();
        match case {
            0 => wrong.dispatch_id = Uuid::new_v4(),
            1 => wrong.runner_instance = Uuid::new_v4(),
            2 => wrong.run_generation += 1,
            3 => wrong.recipient_id = Uuid::new_v4().to_string(),
            4 => wrong.manifest_hash = "c".repeat(64),
            5 => wrong.action_id = Uuid::new_v4(),
            _ => wrong.run_id = Uuid::new_v4(),
        }
        assert!(service
            .observe_supervisor(
                &fixture.session,
                &observe_command(
                    1,
                    SupervisorContextDeliveryObservation::included(
                        &fixture.session,
                        wrong,
                        &queued.record.package.provider_input,
                        Uuid::new_v4(),
                        1
                    )
                )
            )
            .is_err());
    }
    let request = observe_command(
        1,
        SupervisorContextDeliveryObservation::included(
            &fixture.session,
            target,
            &queued.record.package.provider_input,
            Uuid::new_v4(),
            1,
        ),
    );
    let included = service
        .observe_supervisor(&fixture.session, &request)
        .unwrap();
    assert!(
        service
            .observe_supervisor(&fixture.session, &request)
            .unwrap()
            .duplicate
    );
    let old = service
        .compile_and_queue_supervisor(&fixture.session, &command, fixture.input(), &options())
        .unwrap();
    assert!(old.duplicate);
    assert_eq!(old.record.state, ContextDeliveryState::Queued);
    assert_eq!(included.record.state, ContextDeliveryState::Included);
    let mut changed = fixture.input();
    changed.authority.objective.push_str(" Changed");
    assert!(service
        .compile_and_queue_supervisor(&fixture.session, &command, changed, &options())
        .is_err());
    assert!(service
        .compile_and_queue_supervisor(
            &fixture.session,
            &fixture.queue_command(AcknowledgmentCapability::Unavailable),
            fixture.input(),
            &options()
        )
        .is_err());
}

#[test]
fn dispatch_before_queue_and_unavailable_acknowledgment_remain_explicit() {
    let fixture = Fixture::planning();
    let service = ContextDeliveryService::new(&fixture.store);
    let record = fixture.queue(AcknowledgmentCapability::Unavailable);
    let target = fixture.dispatch(&record);
    fixture.observe(
        1,
        SupervisorContextDeliveryObservation::included(
            &fixture.session,
            target.clone(),
            &record.package.provider_input,
            Uuid::new_v4(),
            1,
        ),
    );
    for observation in [
        SupervisorContextDeliveryObservation::acknowledged_events(
            &fixture.session,
            target.clone(),
            BTreeSet::from(["event-1".into()]),
            Uuid::new_v4(),
            2,
        ),
        SupervisorContextDeliveryObservation::acknowledged_manifest(
            &fixture.session,
            target,
            Uuid::new_v4(),
            2,
        ),
    ] {
        assert!(service
            .observe_supervisor(&fixture.session, &observe_command(2, observation))
            .is_err());
    }
    let fresh = Fixture::planning();
    let authority = ExecutionAuthority::new(&fresh.store);
    authority
        .execute(
            &fresh.session,
            &execution_command(
                authority.snapshot().unwrap().revision,
                ExecutionOperation::MarkSupervisorDispatched {
                    run_id: fresh.run.id,
                    generation: fresh.run.generation,
                    action_id: fresh.action,
                    dispatch_id: Uuid::new_v4(),
                },
            ),
        )
        .unwrap();
    assert!(ContextDeliveryService::new(&fresh.store)
        .compile_and_queue_supervisor(
            &fresh.session,
            &fresh.queue_command(AcknowledgmentCapability::Unavailable),
            fresh.input(),
            &options()
        )
        .is_err());
}

#[test]
fn restart_fences_delivery_and_reconciliation_preserves_exact_history() {
    let fixture = Fixture::planning();
    let record = fixture.queue(AcknowledgmentCapability::ExactManifest);
    let target = fixture.dispatch(&record);
    let included = fixture.observe(
        1,
        SupervisorContextDeliveryObservation::included(
            &fixture.session,
            target.clone(),
            &record.package.provider_input,
            Uuid::new_v4(),
            1,
        ),
    );
    let authority = ExecutionAuthority::new(&fixture.store);
    let second = authority
        .begin_core("restart", authority.snapshot().unwrap().revision)
        .unwrap()
        .session;
    let service = ContextDeliveryService::new(&fixture.store);
    assert!(
        service
            .supervisor_snapshot(fixture.run.id, fixture.action)
            .unwrap()
            .unwrap()
            .recovery_required
    );
    for session in [&fixture.session, &second] {
        let obs = SupervisorContextDeliveryObservation::acknowledged_manifest(
            session,
            target.clone(),
            Uuid::new_v4(),
            2,
        );
        assert!(service
            .observe_supervisor(session, &observe_command(2, obs))
            .is_err());
    }
    let command = RecoverSupervisorContextCommand {
        command_id: "recover".into(),
        expected_revision: 2,
        run_id: fixture.run.id,
        action_id: fixture.action,
    };
    assert!(service
        .record_supervisor_recovery(&fixture.session, &command)
        .is_err());
    let recovered = service
        .record_supervisor_recovery(&second, &command)
        .unwrap()
        .record;
    assert_eq!(
        recovered.recovery,
        Some(ContextRecoveryReason::CoreRestarted)
    );
    assert_eq!(recovered.state, ContextDeliveryState::Included);
    assert_eq!(recovered.evidence.len(), 1);
    assert_eq!(
        serde_json::to_value(&recovered.package).unwrap(),
        serde_json::to_value(&included.package).unwrap()
    );
    assert!(
        service
            .record_supervisor_recovery(&second, &command)
            .unwrap()
            .duplicate
    );
    let action_target = SupervisorActionTarget {
        run_id: target.run_id,
        generation: target.run_generation,
        runner_instance: target.runner_instance,
        action_id: target.action_id,
        dispatch_id: Some(target.dispatch_id),
    };
    authority
        .execute(
            &second,
            &execution_command(
                authority.snapshot().unwrap().revision,
                ExecutionOperation::RecordSupervisorResult {
                    proof: SupervisorActionResultProof::observed(
                        &second,
                        action_target,
                        ObservedOutcome::Succeeded,
                        Uuid::new_v4(),
                    ),
                },
            ),
        )
        .unwrap();
    assert!(
        service
            .supervisor_snapshot(fixture.run.id, fixture.action)
            .unwrap()
            .unwrap()
            .recovery_required
    );
    authority
        .execute(
            &second,
            &execution_command(
                authority.snapshot().unwrap().revision,
                ExecutionOperation::ReconcileSupervisor {
                    proof: SupervisorReconciliationProof::observed(
                        &second,
                        fixture.run.id,
                        fixture.run.generation,
                        fixture.run.bindings.runner_instance,
                        Uuid::new_v4(),
                        Uuid::new_v4(),
                    ),
                },
            ),
        )
        .unwrap();
    authority
        .begin_core("another-restart", authority.snapshot().unwrap().revision)
        .unwrap();
    let final_state = service
        .supervisor_snapshot(fixture.run.id, fixture.action)
        .unwrap()
        .unwrap();
    assert!(!final_state.recovery_required);
    assert_eq!(
        serde_json::to_value(final_state.record).unwrap(),
        serde_json::to_value(recovered).unwrap()
    );
}

#[test]
fn unknown_supervisor_outcome_does_not_turn_historical_inclusion_into_acceptance() {
    let fixture = Fixture::planning();
    let record = fixture.queue(AcknowledgmentCapability::Unavailable);
    let target = fixture.dispatch(&record);
    fixture.observe(
        1,
        SupervisorContextDeliveryObservation::included(
            &fixture.session,
            target.clone(),
            &record.package.provider_input,
            Uuid::new_v4(),
            1,
        ),
    );
    let authority = ExecutionAuthority::new(&fixture.store);
    authority
        .execute(
            &fixture.session,
            &execution_command(
                authority.snapshot().unwrap().revision,
                ExecutionOperation::MarkSupervisorUnknown {
                    target: SupervisorActionTarget {
                        run_id: target.run_id,
                        generation: target.run_generation,
                        runner_instance: target.runner_instance,
                        action_id: target.action_id,
                        dispatch_id: Some(target.dispatch_id),
                    },
                },
            ),
        )
        .unwrap();
    let service = ContextDeliveryService::new(&fixture.store);
    let observation = SupervisorContextDeliveryObservation::provider_accepted(
        &fixture.session,
        target,
        "turn-1".into(),
        Uuid::new_v4(),
        2,
    );
    assert!(service
        .observe_supervisor(&fixture.session, &observe_command(2, observation))
        .is_err());
    let recovered = service
        .record_supervisor_recovery(
            &fixture.session,
            &RecoverSupervisorContextCommand {
                command_id: "recover".into(),
                expected_revision: 2,
                run_id: fixture.run.id,
                action_id: fixture.action,
            },
        )
        .unwrap()
        .record;
    assert_eq!(
        recovered.recovery,
        Some(ContextRecoveryReason::ExecutionRequiresReconciliation)
    );
    assert_eq!(recovered.state, ContextDeliveryState::Included);
    assert_eq!(recovered.evidence.len(), 1);
}

#[test]
fn separate_store_duplicate_supervisor_queue_race_has_one_package_and_original_receipts() {
    let fixture = Fixture::planning();
    let request = fixture.queue_command(AcknowledgmentCapability::Unavailable);
    let barrier = Arc::new(Barrier::new(4));
    let handles = (0..3)
        .map(|_| {
            let store = Store::open(fixture.database(), &KEY).unwrap();
            let session = fixture.session.clone();
            let run = fixture.run.clone();
            let request = request.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                ContextDeliveryService::new(&store)
                    .compile_and_queue_supervisor(&session, &request, input_for(&run), &options())
                    .unwrap()
            })
        })
        .collect::<Vec<_>>();
    barrier.wait();
    let receipts = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        receipts.iter().filter(|receipt| !receipt.duplicate).count(),
        1
    );
    for receipt in &receipts {
        assert_eq!(
            serde_json::to_value(&receipt.record).unwrap(),
            serde_json::to_value(&receipts[0].record).unwrap()
        );
    }
    assert_eq!(
        fixture
            .store
            .replay("application:context-delivery", 0, 100)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn concurrent_restart_guards_supervisor_queue_commit() {
    for _ in 0..8 {
        let fixture = Fixture::planning();
        let barrier = Arc::new(Barrier::new(3));
        let store = Store::open(fixture.database(), &KEY).unwrap();
        let queue_barrier = barrier.clone();
        let command = fixture.queue_command(AcknowledgmentCapability::Unavailable);
        let session = fixture.session.clone();
        let run = fixture.run.clone();
        let queue = std::thread::spawn(move || {
            queue_barrier.wait();
            ContextDeliveryService::new(&store).compile_and_queue_supervisor(
                &session,
                &command,
                input_for(&run),
                &options(),
            )
        });
        let store = Store::open(fixture.database(), &KEY).unwrap();
        let restart_barrier = barrier.clone();
        let restart = std::thread::spawn(move || {
            restart_barrier.wait();
            ExecutionAuthority::new(&store)
                .begin_core("restart", 3)
                .unwrap()
        });
        barrier.wait();
        let _queue_result = queue.join().unwrap();
        restart.join().unwrap();
        let restart_sequence = fixture
            .store
            .replay("application:execution", 0, 100)
            .unwrap()
            .last()
            .unwrap()
            .sequence;
        for event in fixture
            .store
            .replay("application:context-delivery", 0, 100)
            .unwrap()
        {
            assert!(event.sequence < restart_sequence);
        }
        if let Some(snapshot) = ContextDeliveryService::new(&fixture.store)
            .supervisor_snapshot(fixture.run.id, fixture.action)
            .unwrap()
        {
            assert!(snapshot.recovery_required);
            assert_eq!(snapshot.record.state, ContextDeliveryState::Queued);
        }
    }
}
