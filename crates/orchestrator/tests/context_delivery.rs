use codeswitch_orchestrator::{context::*, context_delivery::*, execution::*, Error, EvidenceKind};
use codeswitch_providers::ProviderKind;
use codeswitch_storage::Store;
use std::{
    collections::BTreeSet,
    sync::{Arc, Barrier},
};
use uuid::Uuid;

const KEY: [u8; 32] = [68; 32];
const PROJECT: &str = "ab598c64-7d8b-4b14-aeee-30e100c70a10";

struct Fixture {
    _directory: tempfile::TempDir,
    database: std::path::PathBuf,
    store: Store,
    session: CoreSession,
    run: ExecutionRun,
    action: Uuid,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("delivery.db");
        let store = Store::open(&database, &KEY).unwrap();
        let authority = ExecutionAuthority::new(&store);
        let session = authority.begin_core("boot", 0).unwrap().session;
        let run_id = Uuid::new_v4();
        let root = directory.path().join("worker");
        std::fs::create_dir(&root).unwrap();
        let bindings = RunBindings {
            assignment_id: Uuid::new_v4(),
            assignment_generation: 2,
            connection: ConnectionBinding {
                id: Uuid::new_v4(),
                generation: 3,
                provider: ProviderKind::Codex,
                account_fingerprint: "a".repeat(64),
                runtime_version: "fixture-1".into(),
                configuration_digest: "b".repeat(64),
            },
            supervisor: Some(SupervisorBinding {
                team_id: Uuid::new_v4(),
                generation: 4,
                approved_plan_revision: 5,
            }),
            policy_revision: 6,
            runner_instance: Uuid::new_v4(),
        };
        let reserved = authority
            .execute(
                &session,
                &execution_command(
                    1,
                    ExecutionOperation::ReserveWriter {
                        run_id,
                        root,
                        bindings,
                    },
                ),
            )
            .unwrap()
            .snapshot;
        let action = Uuid::new_v4();
        let prepared = authority
            .execute(
                &session,
                &execution_command(
                    2,
                    ExecutionOperation::PrepareAction {
                        run_id,
                        writer_generation: reserved.runs[&run_id].lease.generation,
                        action_id: action,
                        kind: ActionKind::ModelAttempt,
                    },
                ),
            )
            .unwrap()
            .snapshot;
        let run = prepared.runs[&run_id].clone();
        Self {
            _directory: directory,
            database,
            store,
            session,
            run,
            action,
        }
    }

    fn input(&self) -> ContextInput {
        input_for(&self.run)
    }

    fn queue_command(&self, capability: AcknowledgmentCapability) -> QueueContextCommand {
        QueueContextCommand {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: 0,
            run_id: self.run.id,
            action_id: self.action,
            writer_generation: self.run.lease.generation,
            acknowledgment_capability: capability,
        }
    }

    fn queue(&self, capability: AcknowledgmentCapability) -> ContextDeliveryRecord {
        ContextDeliveryService::new(&self.store)
            .compile_and_queue(
                &self.session,
                &self.queue_command(capability),
                self.input(),
                &options(),
            )
            .unwrap()
            .record
    }

    fn dispatch(&self, record: &ContextDeliveryRecord) -> ContextDeliveryTarget {
        let authority = ExecutionAuthority::new(&self.store);
        let dispatch_id = Uuid::new_v4();
        authority
            .execute(
                &self.session,
                &execution_command(
                    authority.snapshot().unwrap().revision,
                    ExecutionOperation::MarkDispatched {
                        run_id: self.run.id,
                        writer_generation: self.run.lease.generation,
                        action_id: self.action,
                        dispatch_id,
                    },
                ),
            )
            .unwrap();
        ContextDeliveryTarget {
            run_id: self.run.id,
            action_id: self.action,
            dispatch_id,
            runner_instance: self.run.bindings.runner_instance,
            writer_generation: self.run.lease.generation,
            recipient_id: record.package.manifest.binding.recipient_id.clone(),
            manifest_hash: record.package.manifest.content_hash.clone(),
        }
    }

    fn observe(
        &self,
        revision: u64,
        observation: ContextDeliveryObservation,
    ) -> ContextDeliveryRecord {
        ContextDeliveryService::new(&self.store)
            .observe(&self.session, &observe_command(revision, observation))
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
    observation: ContextDeliveryObservation,
) -> ObserveContextCommand {
    ObserveContextCommand {
        command_id: Uuid::new_v4().to_string(),
        expected_revision,
        observation,
    }
}
fn options() -> ContextOptions {
    ContextOptions {
        max_bytes: 16_384,
        excluded_event_ids: BTreeSet::from(["event-3".into()]),
    }
}
fn input_for(run: &ExecutionRun) -> ContextInput {
    let supervisor = run.bindings.supervisor.as_ref().unwrap();
    let evidence = (1..=3)
        .map(|sequence| ContextEvidence {
            event_id: format!("event-{sequence}"),
            project_id: PROJECT.into(),
            conversation_id: "conversation".into(),
            actor_id: "peer".into(),
            sequence,
            source_revision: sequence,
            kind: EvidenceKind::Declared,
            title: "Synthetic progress".into(),
            detail: format!("fixture evidence {sequence}"),
            simulation: true,
            required: sequence == 1,
            priority: 0,
        })
        .collect::<Vec<_>>();
    ContextInput {
        binding: ContextBinding {
            phase: ContextPhase::Simulation,
            project_id: PROJECT.into(),
            conversation_id: "conversation".into(),
            team_id: supervisor.team_id.to_string(),
            recipient_id: "worker-A".into(),
            assignment_id: Some(run.bindings.assignment_id.to_string()),
            supervisor_generation: supervisor.generation,
            assignment_generation: Some(run.bindings.assignment_generation),
            account_binding_id: Some(run.bindings.connection.id.to_string()),
            account_generation: Some(run.bindings.connection.generation),
            workspace_id: Some("logical-workspace".into()),
            workspace_generation: Some(run.lease.generation),
            policy_revision: run.bindings.policy_revision,
            approved_plan_revision: supervisor.approved_plan_revision,
            source_revision: 3,
            evidence_watermark: 3,
            simulation: true,
        },
        authority: ContextAuthority {
            objective: "Synthetic approved task".into(),
            scope: vec!["src".into()],
            constraints: vec![],
            denials: vec!["No publishing".into()],
            skill_pins: vec![],
            artifact_pins: vec![],
            assignments: vec![],
        },
        roster: vec![ContextParticipant {
            agent_id: "worker-A".into(),
            parent_agent_id: Some("supervisor".into()),
            assignment_id: Some(run.bindings.assignment_id.to_string()),
            generation: run.bindings.assignment_generation,
            status: "ready".into(),
            declared_task: "Synthetic task".into(),
            last_received_watermark: 0,
            observation_coverage: "fixture".into(),
        }],
        authorized_conversation_ids: BTreeSet::from(["conversation".into()]),
        authorized_event_ids: evidence.iter().map(|e| e.event_id.clone()).collect(),
        evidence,
    }
}

#[test]
fn preview_does_not_persist_and_queued_package_survives_encrypted_reopen_unchanged() {
    let fixture = Fixture::new();
    let service = ContextDeliveryService::new(&fixture.store);
    let preview = compile(fixture.input(), &options()).unwrap();
    assert!(service
        .snapshot(fixture.run.id, fixture.action)
        .unwrap()
        .is_none());
    assert!(fixture
        .store
        .replay("application:context-delivery", 0, 100)
        .unwrap()
        .is_empty());
    let record = fixture.queue(AcknowledgmentCapability::Unavailable);
    assert_eq!(record.state, ContextDeliveryState::Queued);
    assert!(record.evidence.is_empty());
    assert!(record.acknowledged_event_ids.is_empty());
    assert_eq!(record.package.provider_input, preview.provider_input);
    assert_eq!(record.package.manifest.delivery_status, "notDelivered");
    assert_eq!(record.package.manifest.omissions[0].event_id, "event-3");
    assert_eq!(record.binding.physical_workspace, fixture.run.lease.scope);
    let reopened = Store::open(&fixture.database, &KEY).unwrap();
    let snapshot = ContextDeliveryService::new(&reopened)
        .snapshot(fixture.run.id, fixture.action)
        .unwrap()
        .unwrap();
    assert!(!snapshot.recovery_required);
    assert_eq!(
        serde_json::to_value(&snapshot.record).unwrap(),
        serde_json::to_value(&record).unwrap()
    );
    assert!(Store::open(&fixture.database, &[1; 32]).is_err());
    assert!(fixture.store.replay(PROJECT, 0, 100).unwrap().is_empty());
    assert_eq!(
        fixture
            .store
            .replay("application:context-delivery", 0, 100)
            .unwrap()[0]
            .payload["simulation"],
        true
    );
}

#[test]
fn exact_dispatch_input_and_separate_acceptance_and_acknowledgment_are_required() {
    let fixture = Fixture::new();
    let original = fixture.queue(AcknowledgmentCapability::ExactManifest);
    let target = fixture.dispatch(&original);
    let service = ContextDeliveryService::new(&fixture.store);
    let accepted_early = ContextDeliveryObservation::provider_accepted(
        &fixture.session,
        target.clone(),
        "turn-1".into(),
        Uuid::new_v4(),
        1,
    );
    assert!(service
        .observe(&fixture.session, &observe_command(1, accepted_early))
        .is_err());
    let wrong_bytes = ContextDeliveryObservation::included(
        &fixture.session,
        target.clone(),
        "different bytes",
        Uuid::new_v4(),
        1,
    );
    assert!(service
        .observe(&fixture.session, &observe_command(1, wrong_bytes))
        .is_err());
    let included = fixture.observe(
        1,
        ContextDeliveryObservation::included(
            &fixture.session,
            target.clone(),
            &original.package.provider_input,
            Uuid::new_v4(),
            1,
        ),
    );
    assert_eq!(included.state, ContextDeliveryState::Included);
    assert!(!included.whole_manifest_acknowledged);
    assert!(included.acknowledged_event_ids.is_empty());
    assert_eq!(included.package.manifest.delivery_status, "notDelivered");
    let accepted = fixture.observe(
        2,
        ContextDeliveryObservation::provider_accepted(
            &fixture.session,
            target.clone(),
            "provider-turn-1".into(),
            Uuid::new_v4(),
            2,
        ),
    );
    assert_eq!(accepted.state, ContextDeliveryState::ProviderAccepted);
    assert!(!accepted.whole_manifest_acknowledged);
    assert!(accepted.acknowledged_event_ids.is_empty());
    let acknowledged = fixture.observe(
        3,
        ContextDeliveryObservation::acknowledged_manifest(
            &fixture.session,
            target,
            Uuid::new_v4(),
            3,
        ),
    );
    assert_eq!(acknowledged.state, ContextDeliveryState::Acknowledged);
    assert!(acknowledged.whole_manifest_acknowledged);
    assert_eq!(
        acknowledged.acknowledged_event_ids,
        BTreeSet::from(["event-1".into(), "event-2".into()])
    );
    assert_eq!(
        serde_json::to_value(&acknowledged.package).unwrap(),
        serde_json::to_value(&original.package).unwrap()
    );
    assert_eq!(
        fixture
            .store
            .replay("application:context-delivery", 0, 100)
            .unwrap()
            .len(),
        4
    );
    assert_eq!(
        ExecutionAuthority::new(&fixture.store)
            .snapshot()
            .unwrap()
            .runs[&fixture.run.id]
            .actions[&fixture.action]
            .state,
        ExecutionActionState::Dispatched
    );
}

#[test]
fn unsupported_and_partial_acknowledgment_never_advance_whole_manifest_status() {
    for capability in [
        AcknowledgmentCapability::Unavailable,
        AcknowledgmentCapability::ExactEventIds,
    ] {
        let fixture = Fixture::new();
        let record = fixture.queue(capability);
        let target = fixture.dispatch(&record);
        fixture.observe(
            1,
            ContextDeliveryObservation::included(
                &fixture.session,
                target.clone(),
                &record.package.provider_input,
                Uuid::new_v4(),
                1,
            ),
        );
        fixture.observe(
            2,
            ContextDeliveryObservation::provider_accepted(
                &fixture.session,
                target.clone(),
                "turn-1".into(),
                Uuid::new_v4(),
                2,
            ),
        );
        let service = ContextDeliveryService::new(&fixture.store);
        let whole = ContextDeliveryObservation::acknowledged_manifest(
            &fixture.session,
            target.clone(),
            Uuid::new_v4(),
            3,
        );
        assert!(service
            .observe(&fixture.session, &observe_command(3, whole))
            .is_err());
        let omitted = ContextDeliveryObservation::acknowledged_events(
            &fixture.session,
            target.clone(),
            BTreeSet::from(["event-3".into()]),
            Uuid::new_v4(),
            3,
        );
        assert!(service
            .observe(&fixture.session, &observe_command(3, omitted))
            .is_err());
        let events = ContextDeliveryObservation::acknowledged_events(
            &fixture.session,
            target.clone(),
            BTreeSet::from(["event-1".into()]),
            Uuid::new_v4(),
            3,
        );
        let result = service.observe(&fixture.session, &observe_command(3, events));
        if capability == AcknowledgmentCapability::Unavailable {
            assert!(result.is_err());
        } else {
            let partial = result.unwrap().record;
            assert_eq!(
                partial.acknowledged_event_ids,
                BTreeSet::from(["event-1".into()])
            );
            assert!(!partial.whole_manifest_acknowledged);
            assert_eq!(partial.state, ContextDeliveryState::ProviderAccepted);
            let extra = ContextDeliveryObservation::acknowledged_events(
                &fixture.session,
                target,
                BTreeSet::from(["event-2".into()]),
                Uuid::new_v4(),
                4,
            );
            let all_events = service
                .observe(&fixture.session, &observe_command(4, extra))
                .unwrap()
                .record;
            assert_eq!(all_events.acknowledged_event_ids.len(), 2);
            assert!(!all_events.whole_manifest_acknowledged);
        }
        let snapshot = service
            .snapshot(fixture.run.id, fixture.action)
            .unwrap()
            .unwrap();
        assert!(!snapshot.record.whole_manifest_acknowledged);
        assert_eq!(
            snapshot.record.state,
            ContextDeliveryState::ProviderAccepted
        );
    }
}

#[test]
fn changed_requests_backward_transitions_and_stale_targets_do_not_commit() {
    let fixture = Fixture::new();
    let service = ContextDeliveryService::new(&fixture.store);
    let command = fixture.queue_command(AcknowledgmentCapability::ExactManifest);
    let queued = service
        .compile_and_queue(&fixture.session, &command, fixture.input(), &options())
        .unwrap();
    let duplicate = service
        .compile_and_queue(&fixture.session, &command, fixture.input(), &options())
        .unwrap();
    assert!(duplicate.duplicate);
    assert_eq!(
        serde_json::to_value(&duplicate.record).unwrap(),
        serde_json::to_value(&queued.record).unwrap()
    );
    let mut changed = fixture.input();
    changed.authority.objective = "Different task".into();
    assert!(service
        .compile_and_queue(&fixture.session, &command, changed, &options())
        .is_err());
    let mut replace = fixture.queue_command(AcknowledgmentCapability::Unavailable);
    replace.expected_revision = 1;
    assert!(service
        .compile_and_queue(&fixture.session, &replace, fixture.input(), &options())
        .is_err());
    let target = fixture.dispatch(&queued.record);
    for case in 0..6 {
        let mut wrong = target.clone();
        match case {
            0 => wrong.dispatch_id = Uuid::new_v4(),
            1 => wrong.runner_instance = Uuid::new_v4(),
            2 => wrong.writer_generation += 1,
            3 => wrong.recipient_id = "worker-B".into(),
            4 => wrong.manifest_hash = "c".repeat(64),
            _ => wrong.action_id = Uuid::new_v4(),
        }
        let observation = ContextDeliveryObservation::included(
            &fixture.session,
            wrong,
            &queued.record.package.provider_input,
            Uuid::new_v4(),
            1,
        );
        assert!(service
            .observe(&fixture.session, &observe_command(1, observation))
            .is_err());
    }
    let first_evidence = Uuid::new_v4();
    let request = observe_command(
        1,
        ContextDeliveryObservation::included(
            &fixture.session,
            target.clone(),
            &queued.record.package.provider_input,
            first_evidence,
            5,
        ),
    );
    let included = service.observe(&fixture.session, &request).unwrap();
    assert!(
        service
            .observe(&fixture.session, &request)
            .unwrap()
            .duplicate
    );
    let mut changed = request.clone();
    changed.observation = ContextDeliveryObservation::included(
        &fixture.session,
        target.clone(),
        &queued.record.package.provider_input,
        first_evidence,
        6,
    );
    assert!(service.observe(&fixture.session, &changed).is_err());
    for (revision, sequence, evidence) in [
        (1, 6, Uuid::new_v4()),
        (2, 5, Uuid::new_v4()),
        (2, 6, first_evidence),
    ] {
        let obs = ContextDeliveryObservation::provider_accepted(
            &fixture.session,
            target.clone(),
            "turn-1".into(),
            evidence,
            sequence,
        );
        assert!(service
            .observe(&fixture.session, &observe_command(revision, obs))
            .is_err());
    }
    let backward = ContextDeliveryObservation::included(
        &fixture.session,
        target,
        &queued.record.package.provider_input,
        Uuid::new_v4(),
        6,
    );
    assert!(service
        .observe(&fixture.session, &observe_command(2, backward))
        .is_err());
    assert_eq!(
        serde_json::to_value(
            service
                .snapshot(fixture.run.id, fixture.action)
                .unwrap()
                .unwrap()
                .record
        )
        .unwrap(),
        serde_json::to_value(included.record).unwrap()
    );
}

#[test]
fn run_bindings_and_pre_dispatch_order_cannot_be_bypassed_even_by_simulation_input() {
    let fixture = Fixture::new();
    let service = ContextDeliveryService::new(&fixture.store);
    for case in 0..9 {
        let mut input = fixture.input();
        match case {
            0 => input.binding.assignment_id = Some(Uuid::new_v4().to_string()),
            1 => input.binding.assignment_generation = Some(99),
            2 => input.binding.account_binding_id = Some(Uuid::new_v4().to_string()),
            3 => input.binding.account_generation = Some(99),
            4 => input.binding.policy_revision += 1,
            5 => input.binding.workspace_generation = Some(99),
            6 => input.binding.team_id = Uuid::new_v4().to_string(),
            7 => input.binding.supervisor_generation += 1,
            _ => input.binding.approved_plan_revision += 1,
        }
        assert!(service
            .compile_and_queue(
                &fixture.session,
                &fixture.queue_command(AcknowledgmentCapability::Unavailable),
                input,
                &options()
            )
            .is_err());
    }
    assert!(service
        .snapshot(fixture.run.id, fixture.action)
        .unwrap()
        .is_none());
    // No context was persisted; the execution ledger can still be advanced by trusted code.
    // Delivery service must reject startup persistence after that immutable dispatch boundary.
    let authority = ExecutionAuthority::new(&fixture.store);
    authority
        .execute(
            &fixture.session,
            &execution_command(
                authority.snapshot().unwrap().revision,
                ExecutionOperation::MarkDispatched {
                    run_id: fixture.run.id,
                    writer_generation: fixture.run.lease.generation,
                    action_id: fixture.action,
                    dispatch_id: Uuid::new_v4(),
                },
            ),
        )
        .unwrap();
    assert!(service
        .compile_and_queue(
            &fixture.session,
            &fixture.queue_command(AcknowledgmentCapability::Unavailable),
            fixture.input(),
            &options()
        )
        .is_err());
    assert!(fixture
        .store
        .replay("application:context-delivery", 0, 100)
        .unwrap()
        .is_empty());
}

#[test]
fn restarted_core_fences_old_observations_and_persists_uncertainty_without_inferred_delivery() {
    let fixture = Fixture::new();
    let record = fixture.queue(AcknowledgmentCapability::ExactManifest);
    let target = fixture.dispatch(&record);
    let old = observe_command(
        1,
        ContextDeliveryObservation::included(
            &fixture.session,
            target.clone(),
            &record.package.provider_input,
            Uuid::new_v4(),
            1,
        ),
    );
    let store = Store::open(&fixture.database, &KEY).unwrap();
    let authority = ExecutionAuthority::new(&store);
    let second = authority
        .begin_core("restart", authority.snapshot().unwrap().revision)
        .unwrap()
        .session;
    let service = ContextDeliveryService::new(&store);
    let snapshot = service
        .snapshot(fixture.run.id, fixture.action)
        .unwrap()
        .unwrap();
    assert!(snapshot.recovery_required);
    assert_eq!(snapshot.record.state, ContextDeliveryState::Queued);
    assert!(matches!(
        service.observe(&fixture.session, &old),
        Err(Error::Permission(_))
    ));
    assert!(service.observe(&second, &old).is_err());
    let current_but_old_target = ContextDeliveryObservation::included(
        &second,
        target,
        &record.package.provider_input,
        Uuid::new_v4(),
        1,
    );
    assert!(service
        .observe(&second, &observe_command(1, current_but_old_target))
        .is_err());
    let recover = RecoverContextCommand {
        command_id: "recover-context".into(),
        expected_revision: 1,
        run_id: fixture.run.id,
        action_id: fixture.action,
    };
    let recovered = service.record_recovery(&second, &recover).unwrap();
    assert_eq!(
        recovered.record.recovery,
        Some(ContextRecoveryReason::CoreRestarted)
    );
    assert_eq!(recovered.record.state, ContextDeliveryState::Queued);
    assert!(recovered.record.evidence.is_empty());
    assert!(
        service
            .record_recovery(&second, &recover)
            .unwrap()
            .duplicate
    );
    let reopened = Store::open(&fixture.database, &KEY).unwrap();
    assert!(
        ContextDeliveryService::new(&reopened)
            .snapshot(fixture.run.id, fixture.action)
            .unwrap()
            .unwrap()
            .recovery_required
    );
    assert_eq!(
        fixture
            .store
            .replay("application:context-delivery", 0, 100)
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn unknown_execution_retains_late_exact_facts_without_clearing_recovery() {
    let fixture = Fixture::new();
    let record = fixture.queue(AcknowledgmentCapability::Unavailable);
    let target = fixture.dispatch(&record);
    fixture.observe(
        1,
        ContextDeliveryObservation::included(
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
                ExecutionOperation::MarkUnknown {
                    target: ActionTarget {
                        run_id: target.run_id,
                        action_id: target.action_id,
                        writer_generation: target.writer_generation,
                        runner_instance: target.runner_instance,
                        dispatch_id: Some(target.dispatch_id),
                    },
                },
            ),
        )
        .unwrap();
    let service = ContextDeliveryService::new(&fixture.store);
    assert!(
        service
            .snapshot(fixture.run.id, fixture.action)
            .unwrap()
            .unwrap()
            .recovery_required
    );
    let accepted = ContextDeliveryObservation::provider_accepted(
        &fixture.session,
        target,
        "turn-1".into(),
        Uuid::new_v4(),
        2,
    );
    let accepted = service
        .observe(&fixture.session, &observe_command(2, accepted))
        .unwrap();
    assert_eq!(
        accepted.record.state,
        ContextDeliveryState::ProviderAccepted
    );
    assert!(
        service
            .snapshot(fixture.run.id, fixture.action)
            .unwrap()
            .unwrap()
            .recovery_required
    );
    let recovered = service
        .record_recovery(
            &fixture.session,
            &RecoverContextCommand {
                command_id: "unknown".into(),
                expected_revision: 3,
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
    assert_eq!(recovered.state, ContextDeliveryState::ProviderAccepted);
    assert!(!recovered.whole_manifest_acknowledged);
}

#[test]
fn separate_store_duplicate_queue_and_observation_races_keep_original_receipts() {
    let fixture = Fixture::new();
    let request = fixture.queue_command(AcknowledgmentCapability::Unavailable);
    let barrier = Arc::new(Barrier::new(5));
    let handles = (0..4)
        .map(|_| {
            let store = Store::open(&fixture.database, &KEY).unwrap();
            let session = fixture.session.clone();
            let run = fixture.run.clone();
            let request = request.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                ContextDeliveryService::new(&store)
                    .compile_and_queue(&session, &request, input_for(&run), &options())
                    .unwrap()
            })
        })
        .collect::<Vec<_>>();
    barrier.wait();
    let receipts = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(receipts.iter().filter(|r| !r.duplicate).count(), 1);
    for receipt in &receipts {
        assert_eq!(
            serde_json::to_value(&receipt.record).unwrap(),
            serde_json::to_value(&receipts[0].record).unwrap()
        );
    }
    let queued = &receipts[0].record;
    let target = fixture.dispatch(queued);
    let request = observe_command(
        1,
        ContextDeliveryObservation::included(
            &fixture.session,
            target,
            &queued.package.provider_input,
            Uuid::new_v4(),
            1,
        ),
    );
    let barrier = Arc::new(Barrier::new(5));
    let handles = (0..4)
        .map(|_| {
            let store = Store::open(&fixture.database, &KEY).unwrap();
            let session = fixture.session.clone();
            let request = request.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                ContextDeliveryService::new(&store)
                    .observe(&session, &request)
                    .unwrap()
            })
        })
        .collect::<Vec<_>>();
    barrier.wait();
    let receipts = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(receipts.iter().filter(|r| !r.duplicate).count(), 1);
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
        2
    );
}

#[test]
fn separate_store_different_observations_compete_without_double_advancing() {
    let fixture = Fixture::new();
    let record = fixture.queue(AcknowledgmentCapability::Unavailable);
    let target = fixture.dispatch(&record);
    let barrier = Arc::new(Barrier::new(3));
    let handles = (0..2)
        .map(|_| {
            let store = Store::open(&fixture.database, &KEY).unwrap();
            let session = fixture.session.clone();
            let barrier = barrier.clone();
            let request = observe_command(
                1,
                ContextDeliveryObservation::included(
                    &session,
                    target.clone(),
                    &record.package.provider_input,
                    Uuid::new_v4(),
                    1,
                ),
            );
            std::thread::spawn(move || {
                barrier.wait();
                ContextDeliveryService::new(&store).observe(&session, &request)
            })
        })
        .collect::<Vec<_>>();
    barrier.wait();
    let receipts = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(receipts.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        fixture
            .store
            .replay("application:context-delivery", 0, 100)
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn profiles_without_separate_acceptance_report_only_the_acknowledgment_they_observed() {
    let fixture = Fixture::new();
    let original = fixture.queue(AcknowledgmentCapability::ExactEventIds);
    let target = fixture.dispatch(&original);
    fixture.observe(
        1,
        ContextDeliveryObservation::included(
            &fixture.session,
            target.clone(),
            &original.package.provider_input,
            Uuid::new_v4(),
            1,
        ),
    );
    let partial = fixture.observe(
        2,
        ContextDeliveryObservation::acknowledged_events(
            &fixture.session,
            target.clone(),
            BTreeSet::from(["event-1".into()]),
            Uuid::new_v4(),
            2,
        ),
    );
    assert_eq!(partial.state, ContextDeliveryState::Included);
    assert_eq!(partial.acknowledged_event_ids.len(), 1);
    assert!(!partial.whole_manifest_acknowledged);
    let repeated_id = ContextDeliveryObservation::acknowledged_events(
        &fixture.session,
        target.clone(),
        BTreeSet::from(["event-1".into(), "event-2".into()]),
        Uuid::new_v4(),
        3,
    );
    assert!(ContextDeliveryService::new(&fixture.store)
        .observe(&fixture.session, &observe_command(3, repeated_id))
        .is_err());
    let accepted = fixture.observe(
        3,
        ContextDeliveryObservation::provider_accepted(
            &fixture.session,
            target,
            "later-explicit-receipt".into(),
            Uuid::new_v4(),
            3,
        ),
    );
    assert_eq!(accepted.state, ContextDeliveryState::ProviderAccepted);
    assert_eq!(accepted.acknowledged_event_ids.len(), 1);

    let fixture = Fixture::new();
    let original = fixture.queue(AcknowledgmentCapability::ExactManifest);
    let target = fixture.dispatch(&original);
    fixture.observe(
        1,
        ContextDeliveryObservation::included(
            &fixture.session,
            target.clone(),
            &original.package.provider_input,
            Uuid::new_v4(),
            1,
        ),
    );
    let record = fixture.observe(
        2,
        ContextDeliveryObservation::acknowledged_manifest(
            &fixture.session,
            target,
            Uuid::new_v4(),
            2,
        ),
    );
    assert_eq!(record.state, ContextDeliveryState::Acknowledged);
    assert!(record.whole_manifest_acknowledged);
    assert!(!record
        .evidence
        .iter()
        .any(|e| matches!(e.kind, DeliveryEvidenceKind::ProviderAccepted { .. })));
}

#[test]
fn observation_bound_fails_without_losing_prior_incremental_receipts() {
    let fixture = Fixture::new();
    let mut input = fixture.input();
    let prototype = input.evidence[0].clone();
    input.evidence = (1..=70)
        .map(|sequence| ContextEvidence {
            event_id: format!("event-{sequence}"),
            sequence,
            source_revision: sequence,
            ..prototype.clone()
        })
        .collect();
    input.authorized_event_ids = input.evidence.iter().map(|e| e.event_id.clone()).collect();
    input.binding.evidence_watermark = 70;
    input.binding.source_revision = 70;
    let options = ContextOptions {
        max_bytes: 131_072,
        excluded_event_ids: BTreeSet::new(),
    };
    let service = ContextDeliveryService::new(&fixture.store);
    let original = service
        .compile_and_queue(
            &fixture.session,
            &fixture.queue_command(AcknowledgmentCapability::ExactEventIds),
            input,
            &options,
        )
        .unwrap()
        .record;
    let target = fixture.dispatch(&original);
    fixture.observe(
        1,
        ContextDeliveryObservation::included(
            &fixture.session,
            target.clone(),
            &original.package.provider_input,
            Uuid::new_v4(),
            1,
        ),
    );
    for sequence in 2..=64 {
        fixture.observe(
            sequence,
            ContextDeliveryObservation::acknowledged_events(
                &fixture.session,
                target.clone(),
                BTreeSet::from([format!("event-{}", sequence - 1)]),
                Uuid::new_v4(),
                sequence,
            ),
        );
    }
    let too_many = ContextDeliveryObservation::acknowledged_events(
        &fixture.session,
        target,
        BTreeSet::from(["event-64".into()]),
        Uuid::new_v4(),
        65,
    );
    assert!(service
        .observe(&fixture.session, &observe_command(65, too_many))
        .is_err());
    let snapshot = service
        .snapshot(fixture.run.id, fixture.action)
        .unwrap()
        .unwrap();
    assert_eq!(snapshot.record.revision, 65);
    assert_eq!(snapshot.record.evidence.len(), 64);
    assert_eq!(snapshot.record.acknowledged_event_ids.len(), 63);
    assert!(!snapshot.record.whole_manifest_acknowledged);
}

#[test]
fn recovery_history_stays_immutable_after_execution_is_reconciled_and_released() {
    let fixture = Fixture::new();
    let original = fixture.queue(AcknowledgmentCapability::Unavailable);
    let target = fixture.dispatch(&original);
    let authority = ExecutionAuthority::new(&fixture.store);
    let second = authority
        .begin_core("restart", authority.snapshot().unwrap().revision)
        .unwrap()
        .session;
    let service = ContextDeliveryService::new(&fixture.store);
    let recovered = service
        .record_recovery(
            &second,
            &RecoverContextCommand {
                command_id: "record-recovery".into(),
                expected_revision: 1,
                run_id: fixture.run.id,
                action_id: fixture.action,
            },
        )
        .unwrap()
        .record;
    authority
        .execute(
            &second,
            &execution_command(
                authority.snapshot().unwrap().revision,
                ExecutionOperation::RecordResult {
                    proof: ActionResultProof::observed(
                        &second,
                        ActionTarget {
                            run_id: target.run_id,
                            action_id: target.action_id,
                            writer_generation: target.writer_generation,
                            runner_instance: target.runner_instance,
                            dispatch_id: Some(target.dispatch_id),
                        },
                        ObservedOutcome::NotExecuted,
                        Uuid::new_v4(),
                    ),
                },
            ),
        )
        .unwrap();
    let proof = ReconciliationProof::observed(
        &second,
        fixture.run.id,
        fixture.run.lease.generation,
        fixture.run.bindings.runner_instance,
        &fixture.run.lease.scope.canonical_path,
        Uuid::new_v4(),
        Uuid::new_v4(),
    )
    .unwrap();
    authority
        .execute(
            &second,
            &execution_command(
                authority.snapshot().unwrap().revision,
                ExecutionOperation::ReconcileAndRelease { proof },
            ),
        )
        .unwrap();
    authority
        .begin_core("another-restart", authority.snapshot().unwrap().revision)
        .unwrap();
    let snapshot = service
        .snapshot(fixture.run.id, fixture.action)
        .unwrap()
        .unwrap();
    assert!(!snapshot.recovery_required);
    assert_eq!(
        serde_json::to_value(snapshot.record).unwrap(),
        serde_json::to_value(recovered).unwrap()
    );
}

#[test]
fn execution_phase_is_enforced_and_live_context_cannot_import_simulation_evidence() {
    let fixture = Fixture::new();
    let service = ContextDeliveryService::new(&fixture.store);
    let command = fixture.queue_command(AcknowledgmentCapability::Unavailable);
    let mut draft = fixture.input();
    draft.binding.phase = ContextPhase::DraftPlanning { draft_revision: 1 };
    draft.binding.simulation = false;
    draft.binding.approved_plan_revision = 0;
    draft.binding.assignment_id = None;
    draft.binding.assignment_generation = None;
    draft.binding.workspace_id = None;
    draft.binding.workspace_generation = None;
    draft.roster[0].assignment_id = None;
    draft.roster[0].parent_agent_id = None;
    for event in &mut draft.evidence {
        event.simulation = false;
    }
    assert!(service
        .compile_and_queue(&fixture.session, &command, draft, &options())
        .is_err());
    let mut live = fixture.input();
    live.binding.phase = ContextPhase::ApprovedExecution;
    live.binding.simulation = false;
    live.authority
        .assignments
        .push(codeswitch_orchestrator::Assignment {
            id: fixture.run.bindings.assignment_id.to_string(),
            title: "Test approved assignment".into(),
            scope: vec!["src".into()],
            acceptance_checks: vec!["Check exact input".into()],
            depends_on: vec![],
            worker_id: "worker-A".into(),
        });
    assert!(service
        .compile_and_queue(&fixture.session, &command, live, &options())
        .is_err());
    assert!(service
        .snapshot(fixture.run.id, fixture.action)
        .unwrap()
        .is_none());
}

#[test]
fn racing_core_restart_cannot_commit_context_after_its_fence() {
    for _ in 0..12 {
        let fixture = Fixture::new();
        let barrier = Arc::new(Barrier::new(3));
        let store = Store::open(&fixture.database, &KEY).unwrap();
        let queue_barrier = barrier.clone();
        let command = fixture.queue_command(AcknowledgmentCapability::Unavailable);
        let session = fixture.session.clone();
        let run = fixture.run.clone();
        let queue = std::thread::spawn(move || {
            queue_barrier.wait();
            ContextDeliveryService::new(&store).compile_and_queue(
                &session,
                &command,
                input_for(&run),
                &options(),
            )
        });
        let store = Store::open(&fixture.database, &KEY).unwrap();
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
        let execution_events = fixture
            .store
            .replay("application:execution", 0, 100)
            .unwrap();
        let restart_sequence = execution_events.last().unwrap().sequence;
        let delivery_events = fixture
            .store
            .replay("application:context-delivery", 0, 100)
            .unwrap();
        for event in delivery_events {
            assert!(event.sequence < restart_sequence);
        }
        if let Some(snapshot) = ContextDeliveryService::new(&fixture.store)
            .snapshot(fixture.run.id, fixture.action)
            .unwrap()
        {
            assert!(snapshot.recovery_required);
            assert_eq!(snapshot.record.state, ContextDeliveryState::Queued);
        }
    }
}

#[test]
fn existing_worker_records_and_receipts_remain_separate_from_supervisor_context() {
    let fixture = Fixture::new();
    let service = ContextDeliveryService::new(&fixture.store);
    let request = fixture.queue_command(AcknowledgmentCapability::Unavailable);
    let original = service
        .compile_and_queue(&fixture.session, &request, fixture.input(), &options())
        .unwrap();
    let key = format!("context.startup.v1:{}:{}", fixture.run.id, fixture.action);
    let stored = fixture.store.load_projection(&key).unwrap().unwrap().value;
    let binding = &stored["record"]["binding"];
    assert!(binding.get("physicalWorkspace").is_some());
    assert!(binding.get("writerGeneration").is_some());
    assert!(binding.get("runGeneration").is_none());
    assert!(service
        .supervisor_snapshot(fixture.run.id, fixture.action)
        .unwrap()
        .is_none());
    let replayed = service
        .compile_and_queue(&fixture.session, &request, fixture.input(), &options())
        .unwrap();
    assert!(replayed.duplicate);
    assert_eq!(
        serde_json::to_value(&replayed.record).unwrap(),
        serde_json::to_value(&original.record).unwrap()
    );
    assert_eq!(
        fixture.store.load_projection(&key).unwrap().unwrap().value,
        stored
    );
}

#[test]
fn legacy_context_retry_preserves_original_guarded_receipt_without_inventory_retrofit() {
    use sha2::{Digest, Sha256};
    let fixture = Fixture::new();
    let request = fixture.queue_command(AcknowledgmentCapability::Unavailable);
    let package = compile(fixture.input(), &options()).unwrap();
    let digest = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&(
                fixture.session.instance(),
                fixture.session.generation(),
                &request,
                &package,
            ))
            .unwrap(),
        )
    );
    let record = ContextDeliveryRecord {
        revision: 1,
        binding: StartupContextBinding {
            run_id: request.run_id,
            action_id: request.action_id,
            writer_generation: request.writer_generation,
            core_instance: fixture.session.instance(),
            core_generation: fixture.session.generation(),
            execution: fixture.run.bindings.clone(),
            physical_workspace: fixture.run.lease.scope.clone(),
        },
        package,
        acknowledgment_capability: request.acknowledgment_capability,
        state: ContextDeliveryState::Queued,
        dispatch_id: None,
        evidence: vec![],
        acknowledged_event_ids: BTreeSet::new(),
        whole_manifest_acknowledged: false,
        recovery: None,
        native_reconciliation: None,
    };
    let key = format!(
        "context.startup.v1:{}:{}",
        request.run_id, request.action_id
    );
    let value = serde_json::json!({"record":record,"command_digest":digest,"command_id":request.command_id});
    let event = codeswitch_storage::NewEvent::new(
        "application:context-delivery",
        "contextDeliveryChanged",
        serde_json::json!({"type":"queued", "runId":record.binding.run_id,"actionId":record.binding.action_id,
        "manifestHash":record.package.manifest.content_hash,"recipientId":record.package.manifest.binding.recipient_id,
        "simulation":record.package.manifest.binding.simulation,"state":record.state,"recovery":record.recovery,
        "revision":record.revision,"coreGeneration":fixture.session.generation(),"sourceCoreGeneration":record.binding.core_generation,
        "latestEvidenceId":serde_json::Value::Null}),
    );
    let guards = [codeswitch_storage::ProjectionGuard {
        key: "execution.authority.v1".into(),
        expected_revision: 3,
    }];
    fixture
        .store
        .commit_guarded(
            &key,
            0,
            &request.command_id,
            &value,
            std::slice::from_ref(&event),
            &guards,
        )
        .unwrap();
    let original = fixture
        .store
        .load_command_evidence(&key, &request.command_id)
        .unwrap()
        .unwrap();
    let events = fixture
        .store
        .replay("application:context-delivery", 0, 100)
        .unwrap();
    let retry = ContextDeliveryService::new(&fixture.store)
        .compile_and_queue(&fixture.session, &request, fixture.input(), &options())
        .unwrap();
    assert!(retry.duplicate);
    assert_eq!(
        serde_json::to_value(retry.record).unwrap(),
        serde_json::to_value(record).unwrap()
    );
    assert_eq!(
        fixture
            .store
            .load_command_evidence(&key, &request.command_id)
            .unwrap()
            .unwrap(),
        original
    );
    assert_eq!(
        fixture
            .store
            .replay("application:context-delivery", 0, 100)
            .unwrap(),
        events
    );
    assert!(matches!(
        fixture
            .store
            .authenticated_command_projection(&key, &request.command_id),
        Err(codeswitch_storage::Error::IntegrityFailed)
    ));
    let gate = fixture.store.dispatch_guard().unwrap();
    let _original_witness = fixture
        .store
        .observe_guarded_commit_with_dispatch(
            &gate,
            &key,
            0,
            &request.command_id,
            &value,
            &[event],
            &guards,
        )
        .unwrap();
}
