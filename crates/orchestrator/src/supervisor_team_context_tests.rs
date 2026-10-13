use super::*;
use crate::{
    context::{ContextAuthority, ContextBinding},
    context_delivery::{
        AcknowledgmentCapability, ContextDeliveryObservation, ContextDeliveryTarget,
        ObserveContextCommand, ObserveSupervisorContextCommand,
        SupervisorContextDeliveryObservation, SupervisorContextDeliveryTarget,
    },
    execution::{
        ActionKind, ActionResultProof, ActionTarget, ConnectionBinding, ExecutionCommand,
        ExecutionOperation, ObservedOutcome, ReconciliationProof, RunBindings,
        SupervisorActionResultProof, SupervisorActionTarget, SupervisorBinding,
        SupervisorReconciliationProof, SupervisorRunBindings,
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

struct SupervisorTurn {
    command: QueueSupervisorContextCommand,
    input: ContextInput,
    runner: Uuid,
    dispatch: Uuid,
}
impl Fixture {
    fn empty() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("team.db"), &[34; 32]).unwrap();
        let session = ExecutionAuthority::new(&store)
            .begin_core("boot", 0)
            .unwrap()
            .session;
        let team = PlanRegistry::new(&store)
            .execute(
                &session,
                &PlanCommand {
                    command_id: "register".into(),
                    expected_revision: 0,
                    team_id: Uuid::new_v4(),
                    actor: PlanActor::User,
                    operation: PlanOperation::Register {
                        project_id: Uuid::new_v4(),
                        conversation_id: Uuid::new_v4(),
                        supervisor_id: Uuid::new_v4(),
                        supervisor_provider: ProviderKind::Codex,
                        objective: "Plan the product before assigning workers".into(),
                    },
                },
            )
            .unwrap()
            .snapshot;
        Self {
            directory,
            store,
            session,
            team,
        }
    }
    fn supervisor_turn(&self) -> SupervisorTurn {
        let phase = self.team.approved.as_ref().map_or(
            SupervisorRunPhase::Planning {
                objective_revision: self.team.objective_revision,
                draft_revision: self.team.draft_revision,
            },
            |plan| SupervisorRunPhase::Review {
                approved_plan_revision: plan.revision,
            },
        );
        let run = Uuid::new_v4();
        let action = Uuid::new_v4();
        let runner = Uuid::new_v4();
        let connection = Uuid::new_v4();
        self.operation(ExecutionOperation::RegisterSupervisor {
            run_id: run,
            bindings: SupervisorRunBindings {
                project_id: self.team.project_id,
                conversation_id: self.team.conversation_id,
                supervisor_id: self.team.supervisor_id,
                team_id: self.team.team_id,
                supervisor_generation: self.team.supervisor_generation,
                phase: phase.clone(),
                connection: ConnectionBinding {
                    id: connection,
                    generation: 1,
                    provider: ProviderKind::Codex,
                    account_fingerprint: "a".repeat(64),
                    runtime_version: "synthetic".into(),
                    configuration_digest: "b".repeat(64),
                },
                policy_revision: 1,
                runner_instance: runner,
            },
        });
        let generation = ExecutionAuthority::new(&self.store)
            .snapshot()
            .unwrap()
            .supervisor_runs[&run]
            .generation;
        self.operation(ExecutionOperation::PrepareSupervisorAction {
            run_id: run,
            generation,
            action_id: action,
            kind: ActionKind::ModelAttempt,
        });
        SupervisorTurn {
            command: QueueSupervisorContextCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                run_id: run,
                action_id: action,
                run_generation: generation,
                phase: phase.clone(),
                acknowledgment_capability: AcknowledgmentCapability::ExactManifest,
            },
            runner,
            dispatch: Uuid::new_v4(),
            input: ContextInput {
                binding: ContextBinding {
                    phase: match phase {
                        SupervisorRunPhase::Planning { draft_revision, .. } => {
                            ContextPhase::DraftPlanning { draft_revision }
                        }
                        SupervisorRunPhase::Review { .. } => ContextPhase::ApprovedExecution,
                    },
                    project_id: self.team.project_id.to_string(),
                    conversation_id: self.team.conversation_id.to_string(),
                    team_id: self.team.team_id.to_string(),
                    recipient_id: self.team.supervisor_id.to_string(),
                    assignment_id: None,
                    supervisor_generation: self.team.supervisor_generation,
                    assignment_generation: None,
                    account_binding_id: Some(connection.to_string()),
                    account_generation: Some(1),
                    workspace_id: None,
                    workspace_generation: None,
                    policy_revision: 1,
                    approved_plan_revision: self.team.approved.as_ref().map_or(0, |p| p.revision),
                    source_revision: self.team.revision,
                    evidence_watermark: 0,
                    simulation: false,
                },
                authority: ContextAuthority {
                    objective: self.team.objective.clone(),
                    scope: vec![],
                    constraints: vec![
                        "Selected project policy prohibits shell and repository writes".into(),
                    ],
                    denials: vec![],
                    skill_pins: vec![],
                    artifact_pins: vec![],
                    assignments: vec![],
                },
                roster: vec![],
                authorized_conversation_ids: BTreeSet::from([self
                    .team
                    .conversation_id
                    .to_string()]),
                authorized_event_ids: BTreeSet::new(),
                evidence: vec![],
            },
        }
    }
    fn queue_supervisor(&self, turn: &SupervisorTurn) -> SupervisorContextDeliveryRecord {
        self.service()
            .compile_and_queue_supervisor(
                &self.session,
                &turn.command,
                copy_input(&turn.input),
                &options(),
            )
            .unwrap()
            .record
    }
    fn dispatch_supervisor(&self, turn: &SupervisorTurn) {
        self.operation(ExecutionOperation::MarkSupervisorDispatched {
            run_id: turn.command.run_id,
            generation: turn.command.run_generation,
            action_id: turn.command.action_id,
            dispatch_id: turn.dispatch,
        });
    }
    fn observe_supervisor(&self, turn: &SupervisorTurn, kind: u8) {
        let delivery = ContextDeliveryService::new(&self.store);
        let record = delivery
            .supervisor_snapshot(turn.command.run_id, turn.command.action_id)
            .unwrap()
            .unwrap()
            .record;
        let target = SupervisorContextDeliveryTarget {
            run_id: turn.command.run_id,
            action_id: turn.command.action_id,
            dispatch_id: turn.dispatch,
            runner_instance: turn.runner,
            run_generation: turn.command.run_generation,
            recipient_id: self.team.supervisor_id.to_string(),
            manifest_hash: record.package.manifest.content_hash.clone(),
        };
        let sequence = record.evidence.len() as u64 + 1;
        let observation = match kind {
            0 => SupervisorContextDeliveryObservation::included(
                &self.session,
                target,
                &record.package.provider_input,
                Uuid::new_v4(),
                sequence,
            ),
            1 => SupervisorContextDeliveryObservation::provider_accepted(
                &self.session,
                target,
                "correlated-receipt".into(),
                Uuid::new_v4(),
                sequence,
            ),
            _ => SupervisorContextDeliveryObservation::acknowledged_manifest(
                &self.session,
                target,
                Uuid::new_v4(),
                sequence,
            ),
        };
        delivery
            .observe_supervisor(
                &self.session,
                &ObserveSupervisorContextCommand {
                    command_id: Uuid::new_v4().to_string(),
                    expected_revision: record.revision,
                    observation,
                },
            )
            .unwrap();
    }
    fn finish_supervisor_without_input(&self, turn: &SupervisorTurn) {
        self.operation(ExecutionOperation::RecordSupervisorResult {
            proof: SupervisorActionResultProof::observed(
                &self.session,
                SupervisorActionTarget {
                    run_id: turn.command.run_id,
                    generation: turn.command.run_generation,
                    runner_instance: turn.runner,
                    action_id: turn.command.action_id,
                    dispatch_id: None,
                },
                ObservedOutcome::NotExecuted,
                Uuid::new_v4(),
            ),
        });
        self.operation(ExecutionOperation::ReconcileSupervisor {
            proof: SupervisorReconciliationProof::observed(
                &self.session,
                turn.command.run_id,
                turn.command.run_generation,
                turn.runner,
                Uuid::new_v4(),
                Uuid::new_v4(),
            ),
        });
    }
    fn reconcile_supervisor(&self, turn: &SupervisorTurn) -> Option<RecipientDeliveryProgress> {
        self.service()
            .reconcile_delivery(&self.session, turn.command.run_id, turn.command.action_id)
            .unwrap()
    }
    fn release_worker(&self, turn: &Turn) {
        self.operation(ExecutionOperation::RecordResult {
            proof: ActionResultProof::observed(
                &self.session,
                ActionTarget {
                    run_id: turn.command.run_id,
                    action_id: turn.command.action_id,
                    writer_generation: turn.command.writer_generation,
                    runner_instance: turn.runner,
                    dispatch_id: Some(turn.dispatch),
                },
                ObservedOutcome::Succeeded,
                Uuid::new_v4(),
            ),
        });
        let root = ExecutionAuthority::new(&self.store)
            .snapshot()
            .unwrap()
            .runs[&turn.command.run_id]
            .lease
            .scope
            .canonical_path
            .clone();
        self.operation(ExecutionOperation::ReconcileAndRelease {
            proof: ReconciliationProof::observed(
                &self.session,
                turn.command.run_id,
                turn.command.writer_generation,
                turn.runner,
                &root,
                Uuid::new_v4(),
                Uuid::new_v4(),
            )
            .unwrap(),
        });
    }
    fn next_worker(&self, previous: &Turn) -> Turn {
        let state = ExecutionAuthority::new(&self.store).snapshot().unwrap();
        let prior = &state.runs[&previous.command.run_id];
        let run = Uuid::new_v4();
        let action = Uuid::new_v4();
        let runner = Uuid::new_v4();
        let mut bindings = prior.bindings.clone();
        bindings.runner_instance = runner;
        self.operation(ExecutionOperation::ReserveWriter {
            run_id: run,
            root: prior.lease.scope.canonical_path.clone(),
            bindings,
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
        let mut input = copy_input(&previous.input);
        input.binding.workspace_generation = Some(generation);
        Turn {
            command: QueueContextCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                run_id: run,
                action_id: action,
                writer_generation: generation,
                acknowledgment_capability: AcknowledgmentCapability::ExactManifest,
            },
            input,
            dispatch: Uuid::new_v4(),
            runner,
        }
    }
}

fn assert_native_input_bytes(
    package: &ContextPackage,
    directory: &std::path::Path,
    run: Uuid,
    action: Uuid,
    core: &CoreSession,
) {
    use codeswitch_providers::session::{
        CodexSession, SessionAccess, SessionProfile, TurnBinding, TurnIntent,
    };
    let profile = SessionProfile::new(
        ProviderKind::Codex,
        "0.153.4".into(),
        "c".repeat(64),
        directory.canonicalize().unwrap(),
        "fixture-model".into(),
        SessionAccess::ReadOnly,
    )
    .unwrap();
    let mut session = CodexSession::new(profile.clone()).unwrap();
    let initialize = session.initialize("fixture").unwrap();
    let initial: serde_json::Value = serde_json::from_slice(initialize.bytes()).unwrap();
    session
        .receive(
            &serde_json::to_vec(
                &serde_json::json!({"id":initial["id"],"result":{"userAgent":"fixture"}}),
            )
            .unwrap(),
        )
        .unwrap();
    session.initialized_notification().unwrap();
    let open = session.open_session(None).unwrap();
    let open: serde_json::Value = serde_json::from_slice(open.bytes()).unwrap();
    session.receive(&serde_json::to_vec(&serde_json::json!({"id":open["id"],"result":{"thread":{"id":"11111111-1111-4111-8111-111111111111"},"cwd":directory.canonicalize().unwrap(),"model":"fixture-model","modelProvider":"openai","approvalPolicy":"untrusted","approvalsReviewer":"user","sandbox":{"type":"readOnly","networkAccess":false}}})).unwrap()).unwrap();
    let frame = session
        .start_turn(
            TurnIntent::new(
                TurnBinding {
                    core_instance: core.instance().to_string(),
                    core_generation: core.generation(),
                    run_id: run.to_string(),
                    action_id: action.to_string(),
                    dispatch_id: Uuid::new_v4().to_string(),
                    authority_digest: "d".repeat(64),
                },
                &profile,
                package.provider_input.clone(),
                Uuid::new_v4().to_string(),
            )
            .unwrap(),
        )
        .unwrap();
    assert_eq!(
        frame.input_digest(),
        Some(hash(package.provider_input.as_bytes()).as_str())
    );
    let wire: serde_json::Value = serde_json::from_slice(frame.bytes()).unwrap();
    assert_eq!(wire["params"]["input"][0]["text"], package.provider_input);
}

#[test]
fn initial_planning_seals_real_objective_without_assignments_writer_or_inference() {
    let f = Fixture::empty();
    let turn = f.supervisor_turn();
    let before = ExecutionAuthority::new(&f.store).snapshot().unwrap();
    let record = f.queue_supervisor(&turn);
    let snapshot = f
        .service()
        .supervisor_snapshot(turn.command.run_id, turn.command.action_id)
        .unwrap()
        .unwrap();
    crate::team_input_inventory_tests::assert_original(
        &f.store,
        f.team.project_id,
        &supervisor_snapshot_key(turn.command.run_id, turn.command.action_id),
        &snapshot.command_id,
        1,
        &[],
    );
    let envelope: serde_json::Value = serde_json::from_str(&record.package.provider_input).unwrap();
    assert!(
        snapshot.recipient.is_none() && snapshot.ingestion.is_none() && snapshot.entries.is_empty()
    );
    assert_eq!(record.package.manifest.binding.approved_plan_revision, 0);
    assert!(record.package.manifest.binding.workspace_id.is_none());
    assert_eq!(envelope["roster"].as_array().unwrap().len(), 1);
    assert!(envelope["authority"]["assignments"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(envelope["authority"]["objective"], f.team.objective);
    assert_eq!(
        before,
        ExecutionAuthority::new(&f.store).snapshot().unwrap()
    );
    assert!(before.runs.is_empty());
    assert_eq!(
        record.package.provider_input,
        snapshot.package.provider_input
    );
    assert_native_input_bytes(
        &record.package,
        f.directory.path(),
        turn.command.run_id,
        turn.command.action_id,
        &f.session,
    );
    f.dispatch_supervisor(&turn);
    f.observe_supervisor(&turn, 0);
    f.observe_supervisor(&turn, 1);
    assert!(f.reconcile_supervisor(&turn).is_none());
    assert_eq!(
        ContextDeliveryService::new(&f.store)
            .supervisor_snapshot(turn.command.run_id, turn.command.action_id)
            .unwrap()
            .unwrap()
            .record
            .state,
        crate::context_delivery::ContextDeliveryState::ProviderAccepted
    );
}

#[test]
fn planning_draft_metadata_is_unapproved_and_changed_objective_fences_exact_retry() {
    let mut f = Fixture::empty();
    f.team = PlanRegistry::new(&f.store)
        .execute(
            &f.session,
            &PlanCommand {
                command_id: "proposal".into(),
                expected_revision: f.team.revision,
                team_id: f.team.team_id,
                actor: PlanActor::User,
                operation: PlanOperation::Propose {
                    expected_draft_revision: 0,
                    assignments: vec![AssignmentProposal {
                        id: Uuid::new_v4(),
                        worker_id: Uuid::new_v4(),
                        provider: ProviderKind::Codex,
                        title: "Proposed API worker".into(),
                        scope: vec!["src/api".into()],
                        deliverables: vec!["API".into()],
                        acceptance_checks: vec!["tests".into()],
                        depends_on: vec![],
                    }],
                },
            },
        )
        .unwrap()
        .snapshot;
    let turn = f.supervisor_turn();
    let record = f.queue_supervisor(&turn);
    assert!(record
        .package
        .provider_input
        .contains("Proposed API worker"));
    let envelope: serde_json::Value = serde_json::from_str(&record.package.provider_input).unwrap();
    assert_eq!(envelope["roster"].as_array().unwrap().len(), 1);
    assert!(envelope["authority"]["assignments"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(envelope["roster"][0]["declaredTask"]
        .as_str()
        .unwrap()
        .contains("Proposed API worker"));
    assert!(!envelope["authority"]
        .to_string()
        .contains("Proposed API worker"));
    assert!(
        f.service()
            .compile_and_queue_supervisor(
                &f.session,
                &turn.command,
                copy_input(&turn.input),
                &options()
            )
            .unwrap()
            .duplicate
    );
    PlanRegistry::new(&f.store)
        .execute(
            &f.session,
            &PlanCommand {
                command_id: "changed-objective".into(),
                expected_revision: f.team.revision,
                team_id: f.team.team_id,
                actor: PlanActor::User,
                operation: PlanOperation::UpdateObjective {
                    objective: "A different objective".into(),
                },
            },
        )
        .unwrap();
    assert!(f
        .service()
        .compile_and_queue_supervisor(
            &f.session,
            &turn.command,
            copy_input(&turn.input),
            &options()
        )
        .is_err());
    assert_eq!(
        f.service()
            .supervisor_snapshot(turn.command.run_id, turn.command.action_id)
            .unwrap()
            .unwrap()
            .package
            .provider_input,
        record.package.provider_input
    );
}

#[test]
fn review_input_contains_worker_roster_and_routed_sources_without_supervisor_writer() {
    let f = Fixture::new();
    let worker = f.turn();
    f.queue(&worker);
    f.dispatch(&worker);
    f.observe(&worker, 0);
    f.observe(&worker, 1);
    assert_eq!(f.progress(&worker).included_through, 1);
    assert_eq!(f.page(&worker).included_through, 1);
    let source = f.route_observation(&worker);
    let turn = f.supervisor_turn();
    let before = ExecutionAuthority::new(&f.store).snapshot().unwrap();
    let record = f.queue_supervisor(&turn);
    let snapshot = f
        .service()
        .supervisor_snapshot(turn.command.run_id, turn.command.action_id)
        .unwrap()
        .unwrap();
    assert_eq!(snapshot.entries.len(), 2);
    crate::team_input_inventory_tests::assert_original(
        &f.store,
        f.team.project_id,
        &supervisor_snapshot_key(turn.command.run_id, turn.command.action_id),
        &snapshot.command_id,
        1,
        &[selection_key(snapshot.recipient.as_ref().unwrap()).unwrap()],
    );
    assert!(record
        .package
        .manifest
        .included_event_ids
        .contains(&source.to_string()));
    assert!(record.package.manifest.binding.workspace_id.is_none());
    assert!(record.package.manifest.binding.assignment_id.is_none());
    assert_eq!(
        before,
        ExecutionAuthority::new(&f.store).snapshot().unwrap()
    );
    assert_eq!(before.runs.len(), 1);
    assert_eq!(f.reconcile_supervisor(&turn).unwrap().included_through, 0);
    assert_native_input_bytes(
        &record.package,
        f.directory.path(),
        turn.command.run_id,
        turn.command.action_id,
        &f.session,
    );
}

#[test]
fn review_receipts_ack_before_acceptance_survive_two_restarts_without_authority() {
    let mut f = Fixture::new();
    let turn = f.supervisor_turn();
    f.queue_supervisor(&turn);
    f.dispatch_supervisor(&turn);
    f.observe_supervisor(&turn, 0);
    assert_eq!(f.reconcile_supervisor(&turn).unwrap().included_through, 1);
    f.observe_supervisor(&turn, 2);
    let ack = f.reconcile_supervisor(&turn).unwrap();
    assert_eq!(ack.acknowledged_through, 1);
    assert_eq!(ack.provider_accepted_through, 0);
    f.observe_supervisor(&turn, 1);
    assert_eq!(
        f.reconcile_supervisor(&turn)
            .unwrap()
            .provider_accepted_through,
        1
    );
    let saved = f
        .service()
        .supervisor_snapshot(turn.command.run_id, turn.command.action_id)
        .unwrap()
        .unwrap();
    for index in 0..2 {
        let authority = ExecutionAuthority::new(&f.store);
        f.session = authority
            .begin_core(
                &format!("restart-{index}"),
                authority.snapshot().unwrap().revision,
            )
            .unwrap()
            .session;
        let execution = authority.snapshot().unwrap();
        let progress = f.reconcile_supervisor(&turn).unwrap();
        assert_eq!(progress.included_through, 1);
        assert_eq!(progress.provider_accepted_through, 1);
        assert_eq!(progress.acknowledged_through, 1);
        assert_eq!(execution, authority.snapshot().unwrap());
        assert!(f
            .service()
            .compile_and_queue_supervisor(
                &f.session,
                &turn.command,
                copy_input(&turn.input),
                &options()
            )
            .is_err());
        assert_eq!(
            f.service()
                .supervisor_snapshot(turn.command.run_id, turn.command.action_id)
                .unwrap()
                .unwrap()
                .package
                .provider_input,
            saved.package.provider_input
        );
        assert!(
            ContextDeliveryService::new(&f.store)
                .supervisor_snapshot(turn.command.run_id, turn.command.action_id)
                .unwrap()
                .unwrap()
                .recovery_required
        );
    }
}

#[test]
fn sealed_supervisor_retry_keeps_original_input_when_more_evidence_arrives() {
    let f = Fixture::new();
    let worker = f.turn();
    f.queue(&worker);
    f.dispatch(&worker);
    let turn = f.supervisor_turn();
    fixture_fail_next_after_seal();
    assert!(f
        .service()
        .compile_and_queue_supervisor(
            &f.session,
            &turn.command,
            copy_input(&turn.input),
            &options()
        )
        .is_err());
    let saved = f
        .service()
        .supervisor_snapshot(turn.command.run_id, turn.command.action_id)
        .unwrap()
        .unwrap();
    assert!(ContextDeliveryService::new(&f.store)
        .supervisor_snapshot(turn.command.run_id, turn.command.action_id)
        .unwrap()
        .is_none());
    let later = f.route_observation(&worker);
    let record = f.queue_supervisor(&turn);
    assert_eq!(record.package.provider_input, saved.package.provider_input);
    assert!(!record
        .package
        .manifest
        .included_event_ids
        .contains(&later.to_string()));
    assert_eq!(
        f.service()
            .supervisor_snapshot(turn.command.run_id, turn.command.action_id)
            .unwrap()
            .unwrap()
            .selection_revision,
        1
    );
}

#[test]
fn stale_or_worker_shaped_supervisor_inputs_are_rejected_before_sealing() {
    let f = Fixture::new();
    let turn = f.supervisor_turn();
    for case in 0..6 {
        let mut input = copy_input(&turn.input);
        match case {
            0 => input.binding.account_generation = Some(99),
            1 => input.binding.workspace_id = Some(Uuid::new_v4().to_string()),
            2 => input.binding.assignment_id = Some(Uuid::new_v4().to_string()),
            3 => input.binding.supervisor_generation += 1,
            4 => input.binding.approved_plan_revision += 1,
            _ => input.binding.phase = ContextPhase::DraftPlanning { draft_revision: 0 },
        }
        assert!(f
            .service()
            .compile_and_queue_supervisor(&f.session, &turn.command, input, &options())
            .is_err());
        assert!(f
            .service()
            .supervisor_snapshot(turn.command.run_id, turn.command.action_id)
            .unwrap()
            .is_none());
    }
}

#[test]
fn excluded_review_evidence_is_revisited_by_a_new_supervisor_run() {
    let f = Fixture::new();
    TeamInboxService::new(&f.store)
        .reconcile(
            &f.session,
            &ReconcileTeamInboxRequest {
                team_id: f.team.team_id,
                max_events: 16,
            },
        )
        .unwrap();
    let first = f.supervisor_turn();
    let recipient = TeamInboxService::new(&f.store)
        .recipients(&f.session, f.team.team_id)
        .unwrap()
        .recipients
        .into_iter()
        .find(|r| r.role == InboxRole::Supervisor)
        .unwrap();
    let source = TeamInboxService::new(&f.store)
        .context_entry(&recipient, 1)
        .unwrap()
        .update
        .source
        .event_id
        .to_string();
    let excluded = ContextOptions {
        max_bytes: 64 * 1024,
        excluded_event_ids: BTreeSet::from([source.clone()]),
    };
    let record = f
        .service()
        .compile_and_queue_supervisor(
            &f.session,
            &first.command,
            copy_input(&first.input),
            &excluded,
        )
        .unwrap()
        .record;
    assert!(record.package.manifest.included_event_ids.is_empty());
    assert_eq!(record.package.manifest.omissions.len(), 1);
    f.finish_supervisor_without_input(&first);
    let next = f.supervisor_turn();
    let record = f.queue_supervisor(&next);
    assert!(record.package.manifest.included_event_ids.contains(&source));
    assert_eq!(
        f.service()
            .supervisor_snapshot(next.command.run_id, next.command.action_id)
            .unwrap()
            .unwrap()
            .selection_revision,
        2
    );
    assert!(f.reconcile_supervisor(&next).unwrap().included_through == 0);
}

#[test]
fn tampered_supervisor_receipts_cannot_advance_review_inbox() {
    let f = Fixture::new();
    let turn = f.supervisor_turn();
    f.queue_supervisor(&turn);
    f.dispatch_supervisor(&turn);
    f.observe_supervisor(&turn, 0);
    let key = crate::context_delivery::supervisor_key(turn.command.run_id, turn.command.action_id);
    let saved = f.store.load_projection(&key).unwrap().unwrap();
    let mut changed = saved.value;
    changed["record"]["revision"] = (saved.revision + 1).into();
    changed["record"]["package"]["providerInput"] = "forged input".into();
    f.store
        .commit(
            &key,
            saved.revision,
            "replace-supervisor-record",
            &changed,
            &[],
        )
        .unwrap();
    assert!(f
        .service()
        .reconcile_delivery(&f.session, turn.command.run_id, turn.command.action_id)
        .is_err());
    let recipient = f
        .service()
        .supervisor_snapshot(turn.command.run_id, turn.command.action_id)
        .unwrap()
        .unwrap()
        .recipient
        .unwrap();
    assert_eq!(
        delivery_progress(&f.store, &recipient)
            .unwrap()
            .included_through,
        0
    );
}

#[test]
fn later_worker_input_uses_new_run_action_and_generation_after_exact_release() {
    let f = Fixture::new();
    let previous = f.turn();
    let old = f.queue(&previous);
    f.dispatch(&previous);
    f.observe(&previous, 0);
    f.observe(&previous, 1);
    f.progress(&previous);
    let source = f.route_observation(&previous);
    f.release_worker(&previous);
    let next = f.next_worker(&previous);
    let before = ExecutionAuthority::new(&f.store).snapshot().unwrap();
    let record = f
        .service()
        .compile_followup_and_queue(
            &f.session,
            previous.command.run_id,
            previous.command.action_id,
            &next.command,
            copy_input(&next.input),
            &options(),
        )
        .unwrap()
        .record;
    assert_eq!(
        before,
        ExecutionAuthority::new(&f.store).snapshot().unwrap()
    );
    let saved = f
        .service()
        .snapshot(next.command.run_id, next.command.action_id)
        .unwrap()
        .unwrap();
    let continuation = saved.continuation_of.unwrap();
    assert_eq!(continuation.run_id, previous.command.run_id);
    assert_eq!(continuation.action_id, previous.command.action_id);
    assert_eq!(continuation.context_hash, old.package.manifest.content_hash);
    assert!(record
        .package
        .manifest
        .included_event_ids
        .contains(&source.to_string()));
    assert!(!record
        .package
        .manifest
        .included_event_ids
        .contains(&old.package.manifest.included_event_ids[0]));
    assert_ne!(next.command.run_id, previous.command.run_id);
    assert_ne!(next.command.action_id, previous.command.action_id);
    assert!(next.command.writer_generation > previous.command.writer_generation);
    assert_native_input_bytes(
        &record.package,
        f.directory.path(),
        next.command.run_id,
        next.command.action_id,
        &f.session,
    );
    assert!(
        f.service()
            .compile_followup_and_queue(
                &f.session,
                previous.command.run_id,
                previous.command.action_id,
                &next.command,
                copy_input(&next.input),
                &options()
            )
            .unwrap()
            .duplicate
    );
    assert!(f
        .service()
        .compile_and_queue(
            &f.session,
            &next.command,
            copy_input(&next.input),
            &options()
        )
        .is_err());
    assert_eq!(
        f.service()
            .snapshot(previous.command.run_id, previous.command.action_id)
            .unwrap()
            .unwrap()
            .package
            .provider_input,
        old.package.provider_input
    );
    let authority = ExecutionAuthority::new(&f.store);
    let restarted = authority
        .begin_core("followup-restart", authority.snapshot().unwrap().revision)
        .unwrap()
        .session;
    assert!(f
        .service()
        .compile_followup_and_queue(
            &restarted,
            previous.command.run_id,
            previous.command.action_id,
            &next.command,
            copy_input(&next.input),
            &options()
        )
        .is_err());
    assert_eq!(
        f.service()
            .snapshot(next.command.run_id, next.command.action_id)
            .unwrap()
            .unwrap()
            .package
            .provider_input,
        record.package.provider_input
    );
}

#[test]
fn followup_rejects_reuse_and_unreleased_or_wrong_predecessor_without_new_seals() {
    let f = Fixture::new();
    let prior = f.turn();
    f.queue(&prior);
    assert!(f
        .service()
        .compile_followup_and_queue(
            &f.session,
            prior.command.run_id,
            prior.command.action_id,
            &prior.command,
            copy_input(&prior.input),
            &options()
        )
        .is_err());
    let wrong_workspace = f.turn();
    assert!(f
        .service()
        .compile_followup_and_queue(
            &f.session,
            prior.command.run_id,
            prior.command.action_id,
            &wrong_workspace.command,
            copy_input(&wrong_workspace.input),
            &options()
        )
        .is_err());
    assert!(f
        .service()
        .snapshot(
            wrong_workspace.command.run_id,
            wrong_workspace.command.action_id
        )
        .unwrap()
        .is_none());
    // Prove physical lineage is independently required after terminal release.
    f.dispatch(&prior);
    f.release_worker(&prior);
    assert!(f
        .service()
        .compile_followup_and_queue(
            &f.session,
            prior.command.run_id,
            prior.command.action_id,
            &wrong_workspace.command,
            copy_input(&wrong_workspace.input),
            &options()
        )
        .is_err());
    assert!(f
        .service()
        .snapshot(
            wrong_workspace.command.run_id,
            wrong_workspace.command.action_id
        )
        .unwrap()
        .is_none());
    let next = f.next_worker(&prior);
    for case in 0..4 {
        let mut input = copy_input(&next.input);
        match case {
            0 => input.binding.workspace_id = Some("other-logical-workspace".into()),
            1 => input.binding.account_generation = Some(99),
            2 => input.binding.workspace_generation = Some(prior.command.writer_generation),
            _ => input.binding.policy_revision += 1,
        }
        assert!(f
            .service()
            .compile_followup_and_queue(
                &f.session,
                prior.command.run_id,
                prior.command.action_id,
                &next.command,
                input,
                &options()
            )
            .is_err());
        assert!(f
            .service()
            .snapshot(next.command.run_id, next.command.action_id)
            .unwrap()
            .is_none());
    }
}

#[test]
fn followup_cannot_skip_a_released_intervening_attempt_on_the_same_workspace() {
    let f = Fixture::new();
    let first = f.turn();
    f.queue(&first);
    f.dispatch(&first);
    f.release_worker(&first);
    let _unrelated_workspace = f.turn(); // A global generation gap alone is allowed.
    let middle = f.next_worker(&first);
    f.service()
        .compile_followup_and_queue(
            &f.session,
            first.command.run_id,
            first.command.action_id,
            &middle.command,
            copy_input(&middle.input),
            &options(),
        )
        .unwrap();
    f.dispatch(&middle);
    f.release_worker(&middle);
    let current = f.next_worker(&middle);
    assert!(f
        .service()
        .compile_followup_and_queue(
            &f.session,
            first.command.run_id,
            first.command.action_id,
            &current.command,
            copy_input(&current.input),
            &options()
        )
        .is_err());
    assert!(f
        .service()
        .snapshot(current.command.run_id, current.command.action_id)
        .unwrap()
        .is_none());
    let receipt = f
        .service()
        .compile_followup_and_queue(
            &f.session,
            middle.command.run_id,
            middle.command.action_id,
            &current.command,
            copy_input(&current.input),
            &options(),
        )
        .unwrap();
    assert_eq!(receipt.record.binding.run_id, current.command.run_id);
}

#[test]
fn intervening_writer_reservation_without_model_action_fences_continuity() {
    for nested_scope in [false, true] {
        let f = Fixture::new();
        let first = f.turn();
        f.queue(&first);
        f.dispatch(&first);
        f.release_worker(&first);
        let state = ExecutionAuthority::new(&f.store).snapshot().unwrap();
        let prior = &state.runs[&first.command.run_id];
        let reserved = Uuid::new_v4();
        let runner = Uuid::new_v4();
        let mut bindings = prior.bindings.clone();
        bindings.runner_instance = runner;
        let reserved_root = if nested_scope {
            let child = prior.lease.scope.canonical_path.join("nested");
            std::fs::create_dir(&child).unwrap();
            child
        } else {
            prior.lease.scope.canonical_path.clone()
        };
        f.operation(ExecutionOperation::ReserveWriter {
            run_id: reserved,
            root: reserved_root.clone(),
            bindings,
        });
        let generation = ExecutionAuthority::new(&f.store).snapshot().unwrap().runs[&reserved]
            .lease
            .generation;
        f.operation(ExecutionOperation::ReconcileAndRelease {
            proof: ReconciliationProof::observed(
                &f.session,
                reserved,
                generation,
                runner,
                &reserved_root,
                Uuid::new_v4(),
                Uuid::new_v4(),
            )
            .unwrap(),
        });
        let current = f.next_worker(&first);
        assert!(f
            .service()
            .compile_followup_and_queue(
                &f.session,
                first.command.run_id,
                first.command.action_id,
                &current.command,
                copy_input(&current.input),
                &options()
            )
            .is_err());
        assert!(f
            .service()
            .snapshot(current.command.run_id, current.command.action_id)
            .unwrap()
            .is_none());
    }
}

#[test]
fn continuation_preflight_revision_cannot_be_replaced_before_sealing() {
    let f = Fixture::new();
    let prior = f.turn();
    let old = f.queue(&prior);
    f.dispatch(&prior);
    f.release_worker(&prior);
    let next = f.next_worker(&prior);
    let validated_revision = ExecutionAuthority::new(&f.store)
        .snapshot()
        .unwrap()
        .revision;
    let _concurrent_run = f.turn();
    let continuation = WorkerContextContinuation {
        run_id: prior.command.run_id,
        action_id: prior.command.action_id,
        context_hash: old.package.manifest.content_hash,
    };
    assert!(f
        .service()
        .compile_worker(
            &f.session,
            &next.command,
            copy_input(&next.input),
            &options(),
            Some((continuation, validated_revision))
        )
        .is_err());
    assert!(f
        .service()
        .snapshot(next.command.run_id, next.command.action_id)
        .unwrap()
        .is_none());
}
