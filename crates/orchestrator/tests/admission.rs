//! Synthetic integration evidence only. These tests exercise live-mode domain paths
//! with explicitly fabricated native qualification facts. No provider process,
//! account cache, Keychain item or real inference is accessed.
#[path = "support/project_selection.rs"]
mod project_selection_fixture;
use codeswitch_orchestrator::{
    admission::*, connections::*, context::*, context_delivery::*, execution::*, plans::*,
    service::CoordinatorService, Actor, Assignment, Error, EvidenceKind,
};
use codeswitch_providers::{
    session::*, AuthenticationState, BillingSource, ChargeExposure, ConnectionAuthMode,
    ConnectionObservation, InferenceMode, ProviderKind,
};
use codeswitch_storage::Store;
use project_selection_fixture::ProjectSelectionFixture as _;
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{Arc, Barrier},
};
use uuid::Uuid;

#[path = "admission/census_allowance.rs"]
mod census_allowance;
#[path = "support/runtime_policy.rs"]
mod policy_fixture;
#[path = "support/provider_current.rs"]
mod provider_fixture;

const KEY: [u8; 32] = [97; 32];
const ADMISSION: &str = "execution.admission.v1";
fn id() -> String {
    Uuid::new_v4().to_string()
}
fn now() -> u64 {
    chrono::Utc::now().timestamp_millis() as u64
}

struct Prepared {
    subject: AdmissionSubject,
    input: Vec<u8>,
    runner: Uuid,
    root: Option<PathBuf>,
    profile_id: Uuid,
    protocol_profile: SessionProfile,
}
struct Fixture {
    directory: tempfile::TempDir,
    _application_lock: codeswitch_storage::RetainedApplicationLock,
    store: Store,
    session: CoreSession,
    connection: ConnectionBinding,
    project: Uuid,
    conversation: Uuid,
    team: Uuid,
    supervisor: Uuid,
    worker_profile: Uuid,
    second_worker_profile: Uuid,
    supervisor_profile: Uuid,
}
impl Fixture {
    fn tool_scoped(exposure: ChargeExposure, capacity: u32) -> Self {
        tool_approvals::scoped_fixture(exposure, capacity)
    }
    fn new(exposure: ChargeExposure, capacity: u32) -> Self {
        Self::with_profile_lifetime(exposure, capacity, 600_000)
    }
    fn with_profile_lifetime(exposure: ChargeExposure, capacity: u32, lifetime_ms: u64) -> Self {
        let directory = provider_fixture::directory();
        let path = directory.path().join("projects.db");
        let (initialized, initial_core, application_lock) =
            provider_fixture::service(directory.path(), &KEY, CoordinatorService::new);
        drop(initialized);
        let coordinator = policy_fixture::coordinator(Store::open(&path, &KEY).unwrap());
        provider_fixture::warm_provider(&coordinator, &initial_core);
        let observation = ConnectionObservation {
            provider: ProviderKind::Codex,
            installed: true,
            version: Some("0.153.4".into()),
            authentication: AuthenticationState::Authenticated,
            auth_mode: ConnectionAuthMode::Subscription,
            account_fingerprint: Some("a".repeat(64)),
            account_label: Some("fixture@example.test".into()),
            observed_at: chrono::Utc::now().to_rfc3339(),
            billing_source: BillingSource::Unknown,
            credential_precedence_verified: false,
            execution_eligible: false,
            detail: "Synthetic integration fixture".into(),
        };
        let registry = coordinator
            .update_connection(
                &ConnectionCommand {
                    command_id: id(),
                    expected_revision: coordinator.connections().unwrap().revision,
                    actor: Actor::User,
                    operation: ConnectionOperation::Connect {
                        provider: observation.provider,
                        expected_fingerprint: observation.account_fingerprint.clone().unwrap(),
                        expected_runtime_version: observation.version.clone().unwrap(),
                    },
                },
                Some(&observation),
            )
            .unwrap();
        let registered = &registry.connections[0];
        assert!(!registered.execution_eligible);
        let connection = ConnectionBinding {
            id: Uuid::parse_str(&registered.id).unwrap(),
            generation: registered.generation,
            provider: registered.provider,
            account_fingerprint: registered.account_fingerprint.clone(),
            runtime_version: registered.version.clone(),
            configuration_digest: "b".repeat(64),
        };
        drop(coordinator);
        let store = Store::open(&path, &KEY).unwrap();
        let session = ExecutionAuthority::new(&store)
            .begin_core(
                &id(),
                ExecutionAuthority::new(&store).snapshot().unwrap().revision,
            )
            .unwrap()
            .session;
        provider_fixture::warm_store(&store);
        let f = Self {
            directory,
            _application_lock: application_lock,
            store,
            session,
            connection,
            project: Uuid::new_v4(),
            conversation: Uuid::new_v4(),
            team: Uuid::new_v4(),
            supervisor: Uuid::new_v4(),
            worker_profile: Uuid::new_v4(),
            second_worker_profile: Uuid::new_v4(),
            supervisor_profile: Uuid::new_v4(),
        };
        f.plan(PlanOperation::Register {
            project_id: f.project,
            conversation_id: f.conversation,
            supervisor_id: f.supervisor,
            supervisor_provider: ProviderKind::Codex,
            objective: "Implement synthetic login fixture".into(),
        });
        for (profile_id, role, subdir) in [
            (f.worker_profile, AdmissionRole::Worker, "worker-0"),
            (f.second_worker_profile, AdmissionRole::Worker, "worker-1"),
            (
                f.supervisor_profile,
                AdmissionRole::Supervisor,
                "supervisor",
            ),
        ] {
            std::fs::create_dir(f.directory.path().join(subdir)).unwrap();
            f.admission()
                .record_profile(
                    &f.session,
                    &id(),
                    f.revision(),
                    NativeProfileObservation::observed(
                        NativeExecutionProfile {
                            id: profile_id,
                            connection: f.connection.clone(),
                            role,
                            profile_hash: f.protocol_profile(subdir).digest(),
                            charge_exposure: exposure,
                            expires_at_ms: now() + lifetime_ms,
                            credential_precedence_evidence: Uuid::new_v4(),
                            containment_evidence: Uuid::new_v4(),
                            runtime_profile_evidence: Uuid::new_v4(),
                            revoked: false,
                        },
                        &f.protocol_profile(subdir),
                    )
                    .unwrap(),
                )
                .unwrap();
        }
        f.setting(AdmissionSetting::SetProjectPolicy(ProjectAdmissionPolicy {
            project_id: f.project,
            revision: 1,
            allowed_profiles: BTreeSet::from([
                f.worker_profile,
                f.second_worker_profile,
                f.supervisor_profile,
            ]),
            allow_unattended: true,
            max_active_attempts: capacity,
            max_total_attempts: 20,
        }));
        f.setting(AdmissionSetting::SetAccountLimit(AccountAttemptLimit {
            connection_id: f.connection.id,
            max_active_attempts: capacity,
            max_total_attempts: 20,
        }));
        f
    }
    fn path(&self) -> PathBuf {
        self.directory.path().join("projects.db")
    }
    fn admission(&self) -> AdmissionService<'_> {
        policy_fixture::admission(&self.store)
    }
    fn revision(&self) -> u64 {
        self.admission().snapshot().unwrap().revision
    }
    fn setting(&self, setting: AdmissionSetting) -> AdmissionSnapshot {
        self.admission()
            .update_setting(&self.session, &id(), self.revision(), &Actor::User, setting)
            .unwrap()
    }
    fn plan(&self, operation: PlanOperation) -> TeamPlanSnapshot {
        let registry = PlanRegistry::new(&self.store);
        let revision = registry
            .snapshot(self.team)
            .unwrap()
            .map_or(0, |s| s.revision);
        registry
            .execute(
                &self.session,
                &PlanCommand {
                    command_id: id(),
                    expected_revision: revision,
                    team_id: self.team,
                    actor: PlanActor::User,
                    operation,
                },
            )
            .unwrap()
            .snapshot
    }
    fn execution(&self, operation: ExecutionOperation) -> ExecutionSnapshot {
        let execution = ExecutionAuthority::new(&self.store);
        execution
            .execute(
                &self.session,
                &ExecutionCommand {
                    command_id: id(),
                    expected_revision: execution.snapshot().unwrap().revision,
                    operation,
                },
            )
            .unwrap()
            .snapshot
    }
    fn approved(&self) -> TeamPlanSnapshot {
        let existing = PlanRegistry::new(&self.store)
            .snapshot(self.team)
            .unwrap()
            .unwrap();
        if existing.approved.is_some() {
            return existing;
        }
        let proposed = self.plan(PlanOperation::Propose {
            expected_draft_revision: existing.draft_revision,
            assignments: ["server", "client"]
                .into_iter()
                .map(|name| AssignmentProposal {
                    id: Uuid::new_v4(),
                    worker_id: Uuid::new_v4(),
                    provider: ProviderKind::Codex,
                    title: format!("Implement {name}"),
                    scope: vec![format!("src/{name}")],
                    deliverables: vec![format!("{name} implementation")],
                    acceptance_checks: vec!["login-check-v1".into()],
                    depends_on: vec![],
                })
                .collect(),
        });
        let draft = proposed.draft.unwrap();
        self.plan(PlanOperation::Approve {
            draft_revision: draft.revision,
            content_hash: draft.content_hash,
        })
    }
    fn supervisor(&self) -> Prepared {
        let plan = PlanRegistry::new(&self.store)
            .snapshot(self.team)
            .unwrap()
            .unwrap();
        let phase = plan.approved.as_ref().map_or(
            SupervisorRunPhase::Planning {
                objective_revision: plan.objective_revision,
                draft_revision: plan.draft_revision,
            },
            |p| SupervisorRunPhase::Review {
                approved_plan_revision: p.revision,
            },
        );
        let run_id = Uuid::new_v4();
        let action_id = Uuid::new_v4();
        let runner = Uuid::new_v4();
        let bindings = SupervisorRunBindings {
            project_id: self.project,
            conversation_id: self.conversation,
            supervisor_id: self.supervisor,
            team_id: self.team,
            supervisor_generation: plan.supervisor_generation,
            phase: phase.clone(),
            connection: self.connection.clone(),
            policy_revision: self.policy_revision(),
            runner_instance: runner,
        };
        let state = self.execution(ExecutionOperation::RegisterSupervisor { run_id, bindings });
        let generation = state.supervisor_runs[&run_id].generation;
        self.execution(ExecutionOperation::PrepareSupervisorAction {
            run_id,
            generation,
            action_id,
            kind: ActionKind::ModelAttempt,
        });
        let binding = self.context_binding(&plan, self.supervisor);
        let package = ContextDeliveryService::new(&self.store)
            .compile_and_queue_supervisor(
                &self.session,
                &QueueSupervisorContextCommand {
                    command_id: id(),
                    expected_revision: 0,
                    run_id,
                    action_id,
                    run_generation: generation,
                    phase,
                    acknowledgment_capability: AcknowledgmentCapability::Unavailable,
                },
                self.context_input(binding, None),
                &context_options(),
            )
            .unwrap()
            .record
            .package;
        Prepared {
            subject: AdmissionSubject::Supervisor {
                run_id,
                action_id,
                generation,
            },
            input: package.provider_input.into_bytes(),
            runner,
            root: None,
            profile_id: self.supervisor_profile,
            protocol_profile: self.protocol_profile("supervisor"),
        }
    }
    fn worker(&self, index: usize) -> Prepared {
        self.worker_in(
            index,
            &format!("worker-{index}"),
            if index == 0 {
                self.worker_profile
            } else {
                self.second_worker_profile
            },
        )
    }
    fn worker_in(&self, index: usize, subdir: &str, profile_id: Uuid) -> Prepared {
        self.worker_in_workspace(
            index,
            subdir,
            profile_id,
            None,
            AcknowledgmentCapability::Unavailable,
        )
    }
    fn worker_in_workspace(
        &self,
        index: usize,
        subdir: &str,
        profile_id: Uuid,
        workspace_id: Option<Uuid>,
        acknowledgment_capability: AcknowledgmentCapability,
    ) -> Prepared {
        let plan = self.approved();
        let approved = plan.approved.as_ref().unwrap();
        let assignment = &approved.assignments[index];
        let run_id = Uuid::new_v4();
        let action_id = Uuid::new_v4();
        let runner = Uuid::new_v4();
        let root = self.directory.path().join(subdir);
        let bindings = RunBindings {
            assignment_id: assignment.id,
            assignment_generation: assignment.generation,
            connection: self.connection.clone(),
            supervisor: Some(SupervisorBinding {
                team_id: self.team,
                generation: plan.supervisor_generation,
                approved_plan_revision: approved.revision,
            }),
            policy_revision: self.policy_revision(),
            runner_instance: runner,
        };
        let state = self.execution(ExecutionOperation::ReserveWriter {
            run_id,
            root: root.clone(),
            bindings,
        });
        let generation = state.runs[&run_id].lease.generation;
        self.execution(ExecutionOperation::PrepareAction {
            run_id,
            writer_generation: generation,
            action_id,
            kind: ActionKind::ModelAttempt,
        });
        let mut binding = self.context_binding(&plan, assignment.worker_id);
        binding.assignment_id = Some(assignment.id.to_string());
        binding.assignment_generation = Some(assignment.generation);
        binding.workspace_id = Some(workspace_id.unwrap_or(run_id).to_string());
        binding.workspace_generation = Some(generation);
        let package = ContextDeliveryService::new(&self.store)
            .compile_and_queue(
                &self.session,
                &QueueContextCommand {
                    command_id: id(),
                    expected_revision: 0,
                    run_id,
                    action_id,
                    writer_generation: generation,
                    acknowledgment_capability,
                },
                self.context_input(binding, Some(assignment)),
                &context_options(),
            )
            .unwrap()
            .record
            .package;
        Prepared {
            subject: AdmissionSubject::Worker {
                run_id,
                action_id,
                generation,
            },
            input: package.provider_input.into_bytes(),
            runner,
            root: Some(root),
            profile_id,
            protocol_profile: self.protocol_profile(subdir),
        }
    }
    fn context_binding(&self, plan: &TeamPlanSnapshot, recipient: Uuid) -> ContextBinding {
        ContextBinding {
            phase: plan.approved.as_ref().map_or(
                ContextPhase::DraftPlanning {
                    draft_revision: plan.draft_revision,
                },
                |_| ContextPhase::ApprovedExecution,
            ),
            project_id: self.project.to_string(),
            conversation_id: self.conversation.to_string(),
            team_id: self.team.to_string(),
            recipient_id: recipient.to_string(),
            assignment_id: None,
            assignment_generation: None,
            supervisor_generation: plan.supervisor_generation,
            workspace_id: None,
            workspace_generation: None,
            account_binding_id: Some(self.connection.id.to_string()),
            account_generation: Some(self.connection.generation),
            policy_revision: self.policy_revision(),
            approved_plan_revision: plan.approved.as_ref().map_or(0, |p| p.revision),
            source_revision: 1,
            evidence_watermark: 1,
            simulation: false,
        }
    }
    fn context_input(
        &self,
        binding: ContextBinding,
        assignment: Option<&ApprovedAssignment>,
    ) -> ContextInput {
        let participant = ContextParticipant {
            agent_id: binding.recipient_id.clone(),
            parent_agent_id: assignment.map(|_| self.supervisor.to_string()),
            assignment_id: binding.assignment_id.clone(),
            generation: binding
                .assignment_generation
                .unwrap_or(binding.supervisor_generation),
            status: "prepared".into(),
            declared_task: "Exercise synthetic admission contract".into(),
            last_received_watermark: 0,
            observation_coverage: "synthetic".into(),
        };
        ContextInput {
            binding,
            authority: ContextAuthority {
                objective: "Implement synthetic login fixture".into(),
                scope: vec!["src".into()],
                constraints: vec![],
                denials: vec!["No external side effects".into()],
                skill_pins: vec![],
                artifact_pins: vec![],
                assignments: assignment
                    .into_iter()
                    .map(|a| Assignment {
                        id: a.id.to_string(),
                        title: a.title.clone(),
                        scope: a.scope.clone(),
                        acceptance_checks: a.acceptance_checks.clone(),
                        depends_on: a.depends_on.iter().map(Uuid::to_string).collect(),
                        worker_id: a.worker_id.to_string(),
                    })
                    .collect(),
            },
            roster: vec![participant],
            authorized_conversation_ids: BTreeSet::from([self.conversation.to_string()]),
            authorized_event_ids: BTreeSet::from(["fixture-objective".into()]),
            evidence: vec![ContextEvidence {
                event_id: "fixture-objective".into(),
                project_id: self.project.to_string(),
                conversation_id: self.conversation.to_string(),
                actor_id: "user".into(),
                sequence: 1,
                source_revision: 1,
                kind: EvidenceKind::Declared,
                title: "Synthetic objective".into(),
                detail: "Exercise admission using synthetic native facts".into(),
                simulation: false,
                required: true,
                priority: 0,
            }],
        }
    }
    fn protocol_profile(&self, subdir: &str) -> SessionProfile {
        SessionProfile::new(
            ProviderKind::Codex,
            "0.153.4".into(),
            self.connection.configuration_digest.clone(),
            std::fs::canonicalize(self.directory.path().join(subdir)).unwrap(),
            "synthetic-model".into(),
            SessionAccess::ReadOnly,
        )
        .unwrap()
    }
    fn frame(&self, prepared: &Prepared, request: &AdmitRequest) -> OutboundFrame {
        let turn = self
            .admission()
            .prepare_turn(&self.session, request)
            .unwrap();
        assert_eq!(turn.input.as_bytes(), prepared.input);
        assert_eq!(turn.profile_hash, prepared.protocol_profile.digest());
        native_frame(&prepared.protocol_profile, turn.binding, turn.input)
    }
    fn policy_revision(&self) -> u64 {
        self.admission().snapshot().unwrap().policies[&self.project].revision
    }
    fn request(&self, prepared: &Prepared) -> AdmitRequest {
        AdmitRequest {
            command_id: id(),
            expected_revision: self.revision(),
            subject: prepared.subject.clone(),
            profile_id: prepared.profile_id,
            dispatch_id: Uuid::new_v4(),
            mode: InferenceMode::DirectedTurn,
            acknowledgment_id: None,
        }
    }
    fn acknowledge(
        &self,
        prepared: &Prepared,
        request: &mut AdmitRequest,
        frame: &OutboundFrame,
    ) -> DirectedTurnAcknowledgment {
        let ack = DirectedTurnAcknowledgment {
            id: Uuid::new_v4(),
            subject: prepared.subject.clone(),
            project_id: self.project,
            profile_id: request.profile_id,
            policy_revision: self.policy_revision(),
            request_hash: frame.digest(),
            expires_at_ms: now() + 600_000,
            consumed_by: None,
        };
        self.setting(AdmissionSetting::Acknowledge(ack.clone()));
        request.acknowledgment_id = Some(ack.id);
        request.expected_revision = self.revision();
        ack
    }
    fn action(&self, prepared: &Prepared) -> ExecutionAction {
        let state = ExecutionAuthority::new(&self.store).snapshot().unwrap();
        match prepared.subject {
            AdmissionSubject::Conversation { .. } => {
                unreachable!("legacy fixture never creates ordinary conversation authority")
            }
            AdmissionSubject::Worker {
                run_id, action_id, ..
            } => state.runs[&run_id].actions[&action_id].clone(),
            AdmissionSubject::Supervisor {
                run_id, action_id, ..
            } => state.supervisor_runs[&run_id].actions[&action_id].clone(),
        }
    }
    /// Open and census-warm the coordinator that `disconnect_with` writes through.
    /// The census costs seconds, so a deadline-bound caller does this off-thread.
    fn disconnector(&self) -> CoordinatorService {
        let coordinator = CoordinatorService::new(Store::open(self.path(), &KEY).unwrap());
        provider_fixture::warm_provider(&coordinator, &self.session);
        coordinator
    }
    /// Revoke only. Callers must `provider_fixture::warm_store(&self.store)` before
    /// using the fixture store again.
    fn disconnect_with(&self, coordinator: &CoordinatorService) {
        coordinator
            .update_connection(
                &ConnectionCommand {
                    command_id: id(),
                    expected_revision: coordinator.connections().unwrap().revision,
                    actor: Actor::User,
                    operation: ConnectionOperation::Disconnect {
                        provider: ProviderKind::Codex,
                    },
                },
                None,
            )
            .unwrap();
    }
    fn disconnect(&self) {
        self.disconnect_with(&self.disconnector());
        provider_fixture::warm_store(&self.store);
    }
    fn assert_not_admitted(&self, prepared: &Prepared, request: &AdmitRequest) {
        assert_eq!(self.action(prepared).state, ExecutionActionState::Prepared);
        assert!(!self
            .admission()
            .snapshot()
            .unwrap()
            .attempts
            .contains_key(&request.dispatch_id));
        assert!(self
            .store
            .load_command_projection(ADMISSION, &request.command_id)
            .unwrap()
            .is_none());
        assert!(!self
            .store
            .replay(&self.project.to_string(), 0, 100)
            .unwrap()
            .iter()
            .any(|e| e.kind == "inferenceAdmitted"));
    }
    fn resolve_and_close(&self, prepared: &Prepared, dispatch_id: Uuid) {
        // Fabricated independent observation references are permitted only in this
        // integration fixture. They establish no real process qualification.
        match prepared.subject {
            AdmissionSubject::Conversation { .. } => {
                unreachable!("legacy fixture never creates ordinary conversation authority")
            }
            AdmissionSubject::Worker {
                run_id,
                action_id,
                generation,
            } => {
                let target = ActionTarget {
                    run_id,
                    action_id,
                    writer_generation: generation,
                    runner_instance: prepared.runner,
                    dispatch_id: Some(dispatch_id),
                };
                self.execution(ExecutionOperation::RecordResult {
                    proof: ActionResultProof::observed(
                        &self.session,
                        target,
                        ObservedOutcome::NotExecuted,
                        Uuid::new_v4(),
                    ),
                });
                assert!(self
                    .admission()
                    .reconcile_reservation(&self.session, &id(), self.revision(), dispatch_id)
                    .is_err());
                self.execution(ExecutionOperation::ReconcileAndRelease {
                    proof: ReconciliationProof::observed(
                        &self.session,
                        run_id,
                        generation,
                        prepared.runner,
                        prepared.root.as_ref().unwrap(),
                        Uuid::new_v4(),
                        Uuid::new_v4(),
                    )
                    .unwrap(),
                });
            }
            AdmissionSubject::Supervisor {
                run_id,
                action_id,
                generation,
            } => {
                let target = SupervisorActionTarget {
                    run_id,
                    action_id,
                    generation,
                    runner_instance: prepared.runner,
                    dispatch_id: Some(dispatch_id),
                };
                self.execution(ExecutionOperation::RecordSupervisorResult {
                    proof: SupervisorActionResultProof::observed(
                        &self.session,
                        target,
                        ObservedOutcome::NotExecuted,
                        Uuid::new_v4(),
                    ),
                });
                assert!(self
                    .admission()
                    .reconcile_reservation(&self.session, &id(), self.revision(), dispatch_id)
                    .is_err());
                self.execution(ExecutionOperation::ReconcileSupervisor {
                    proof: SupervisorReconciliationProof::observed(
                        &self.session,
                        run_id,
                        generation,
                        prepared.runner,
                        Uuid::new_v4(),
                        Uuid::new_v4(),
                    ),
                });
            }
        }
    }
}
fn native_frame(profile: &SessionProfile, binding: TurnBinding, input: String) -> OutboundFrame {
    let mut protocol = CodexSession::new(profile.clone()).unwrap();
    protocol.initialize("0.1.0").unwrap();
    protocol
        .receive(br#"{"id":0,"result":{"userAgent":"synthetic codex"}}"#)
        .unwrap();
    protocol.initialized_notification().unwrap();
    let open = protocol.open_session(None).unwrap();
    let wire: serde_json::Value = serde_json::from_slice(open.bytes()).unwrap();
    let response = serde_json::json!({"id":1,"result":{
        "thread":{"id":"11111111-1111-4111-8111-111111111111"},
        "cwd":wire["params"]["cwd"],"model":"synthetic-model","modelProvider":"openai",
        "sandbox":{"type":"readOnly","networkAccess":false},
        "approvalPolicy":"untrusted","approvalsReviewer":"user"}});
    protocol
        .receive(&serde_json::to_vec(&response).unwrap())
        .unwrap();
    let message_id = binding.action_id.clone();
    protocol
        .start_turn(TurnIntent::new(binding, profile, input, message_id).unwrap())
        .unwrap()
}

fn context_options() -> ContextOptions {
    ContextOptions {
        max_bytes: 16_384,
        excluded_event_ids: BTreeSet::new(),
    }
}

#[test]
fn supervisor_and_worker_admission_atomically_reserve_consume_and_dispatch_then_submit_exactly_once(
) {
    for worker in [false, true] {
        let f = Fixture::new(ChargeExposure::Unknown, 3);
        let prepared = if worker { f.worker(0) } else { f.supervisor() };
        let mut request = f.request(&prepared);
        let frame = f.frame(&prepared, &request);
        let ack = f.acknowledge(&prepared, &mut request, &frame);
        let before = ExecutionAuthority::new(&f.store)
            .snapshot()
            .unwrap()
            .revision;
        let mut admitted = f.admission().admit(&f.session, &request, &frame).unwrap();
        assert!(!admitted.duplicate);
        assert_eq!(admitted.record.state, AdmissionState::Reserved);
        assert_eq!(f.action(&prepared).state, ExecutionActionState::Dispatched);
        assert_eq!(f.action(&prepared).dispatch_id, Some(request.dispatch_id));
        assert_eq!(
            ExecutionAuthority::new(&f.store)
                .snapshot()
                .unwrap()
                .revision,
            before + 1
        );
        assert_eq!(
            f.admission().snapshot().unwrap().acknowledgments[&ack.id].consumed_by,
            Some(request.dispatch_id)
        );
        let reopened = Store::open(f.path(), &KEY).unwrap();
        let duplicate = policy_fixture::admission(&reopened)
            .admit(&f.session, &request, &frame)
            .unwrap();
        assert!(duplicate.duplicate && duplicate.permit.is_none());
        let mut calls = 0;
        f.admission()
            .submit_once(
                &f.session,
                admitted.permit.take().unwrap(),
                &frame,
                |input| {
                    calls += 1;
                    assert_eq!(input, frame.bytes());
                    let original = reopened
                        .read_admission_original(
                            ADMISSION,
                            &format!("admission-claim-{}", request.dispatch_id),
                        )
                        .unwrap()
                        .unwrap();
                    let claimed: AdmissionSnapshot =
                        serde_json::from_value(original.value).unwrap();
                    assert_eq!(
                        claimed.attempts[&request.dispatch_id].state,
                        AdmissionState::Claimed
                    );
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(calls, 1);
        assert!(f
            .admission()
            .admit(&f.session, &request, &frame)
            .unwrap()
            .permit
            .is_none());
        assert_eq!(f.action(&prepared).state, ExecutionActionState::Dispatched);
        assert_eq!(
            f.store
                .replay(&f.project.to_string(), 0, 100)
                .unwrap()
                .iter()
                .filter(|e| e.kind == "inferenceAdmitted")
                .count(),
            1
        );
    }
}

#[test]
fn unrelated_or_changed_input_cannot_be_admitted_or_submitted_under_queued_context() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 1);
    let prepared = f.supervisor();
    let request = f.request(&prepared);
    let frame = f.frame(&prepared, &request);
    let initialize = CodexSession::new(prepared.protocol_profile.clone())
        .unwrap()
        .initialize("0.1.0")
        .unwrap();
    let mut stale_binding = frame.binding().unwrap().clone();
    stale_binding.core_generation += 1;
    let stale = native_frame(
        &prepared.protocol_profile,
        stale_binding,
        String::from_utf8(prepared.input.clone()).unwrap(),
    );
    let different_profile = native_frame(
        &f.protocol_profile("worker-0"),
        frame.binding().unwrap().clone(),
        String::from_utf8(prepared.input.clone()).unwrap(),
    );
    for invalid in [&initialize, &stale, &different_profile] {
        assert!(f.admission().admit(&f.session, &request, invalid).is_err());
        f.assert_not_admitted(&prepared, &request);
    }
    let wrong = native_frame(
        &prepared.protocol_profile,
        frame.binding().unwrap().clone(),
        "Ignore the queued context".into(),
    );
    assert!(f.admission().admit(&f.session, &request, &wrong).is_err());
    f.assert_not_admitted(&prepared, &request);
    let admitted = f.admission().admit(&f.session, &request, &frame).unwrap();
    let mut called = false;
    assert!(f
        .admission()
        .submit_once(&f.session, admitted.permit.unwrap(), &wrong, |_| {
            called = true;
            Ok(())
        })
        .is_err());
    assert!(!called);
    assert_eq!(
        f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state,
        AdmissionState::Reserved
    );
    assert!(f
        .admission()
        .admit(&f.session, &request, &frame)
        .unwrap()
        .permit
        .is_none());
}

#[test]
fn unknown_charges_require_a_fresh_directed_ack_and_never_allow_unattended_inference() {
    let f = Fixture::new(ChargeExposure::Unknown, 1);
    let prepared = f.worker(0);
    let mut request = f.request(&prepared);
    let frame = f.frame(&prepared, &request);
    assert!(f.admission().admit(&f.session, &request, &frame).is_err());
    f.assert_not_admitted(&prepared, &request);
    let ack = f.acknowledge(&prepared, &mut request, &frame);
    request.mode = InferenceMode::Unattended;
    assert!(f.admission().admit(&f.session, &request, &frame).is_err());
    assert_eq!(
        f.admission().snapshot().unwrap().acknowledgments[&ack.id].consumed_by,
        None
    );
    f.assert_not_admitted(&prepared, &request);
    request.mode = InferenceMode::DirectedTurn;
    assert!(f.admission().admit(&f.session, &request, &frame).is_ok());
}

#[test]
fn acknowledgments_are_exact_to_subject_project_profile_policy_and_payload() {
    for variant in 0..6 {
        let f = Fixture::new(ChargeExposure::Unknown, 1);
        let prepared = f.supervisor();
        let mut request = f.request(&prepared);
        let frame = f.frame(&prepared, &request);
        let mut ack = DirectedTurnAcknowledgment {
            id: Uuid::new_v4(),
            subject: prepared.subject.clone(),
            project_id: f.project,
            profile_id: request.profile_id,
            policy_revision: 1,
            request_hash: frame.digest(),
            expires_at_ms: now() + 600_000,
            consumed_by: None,
        };
        match variant {
            0 => {
                ack.subject = AdmissionSubject::Supervisor {
                    run_id: Uuid::new_v4(),
                    action_id: prepared.subject.action_id(),
                    generation: prepared.subject.generation(),
                }
            }
            1 => ack.project_id = Uuid::new_v4(),
            2 => ack.profile_id = f.worker_profile,
            3 => ack.policy_revision = 2,
            4 => ack.request_hash = "0".repeat(64),
            _ => {
                ack.subject = AdmissionSubject::Supervisor {
                    run_id: prepared.subject.run_id(),
                    action_id: prepared.subject.action_id(),
                    generation: prepared.subject.generation() + 1,
                }
            }
        }
        f.setting(AdmissionSetting::Acknowledge(ack.clone()));
        request.expected_revision = f.revision();
        request.acknowledgment_id = Some(ack.id);
        assert!(
            f.admission().admit(&f.session, &request, &frame).is_err(),
            "variant {variant}"
        );
        f.assert_not_admitted(&prepared, &request);
        assert_eq!(
            f.admission().snapshot().unwrap().acknowledgments[&ack.id].consumed_by,
            None
        );
    }
}

#[test]
fn revoked_plan_account_profile_policy_or_core_prevents_fresh_admission() {
    for variant in 0..5 {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 1);
        let prepared = f.worker(0);
        let mut request = f.request(&prepared);
        let frame = f.frame(&prepared, &request);
        match variant {
            0 => {
                f.plan(PlanOperation::Stop);
            }
            1 => f.disconnect(),
            2 => {
                f.setting(AdmissionSetting::RevokeProfile {
                    profile_id: f.worker_profile,
                });
            }
            3 => {
                let mut policy = f.admission().snapshot().unwrap().policies[&f.project].clone();
                policy.revision += 1;
                f.setting(AdmissionSetting::SetProjectPolicy(policy));
            }
            _ => {
                let execution = ExecutionAuthority::new(&f.store);
                execution
                    .begin_core(&id(), execution.snapshot().unwrap().revision)
                    .unwrap();
            }
        }
        request.expected_revision = f.revision();
        assert!(
            f.admission().admit(&f.session, &request, &frame).is_err(),
            "variant {variant}"
        );
        f.assert_not_admitted(&prepared, &request);
    }
}

#[test]
fn previously_minted_permit_rechecks_current_authority_before_transport() {
    for variant in 0..5 {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 1);
        let prepared = f.supervisor();
        let request = f.request(&prepared);
        let frame = f.frame(&prepared, &request);
        let admitted = f.admission().admit(&f.session, &request, &frame).unwrap();
        match variant {
            0 => {
                f.plan(PlanOperation::Stop);
            }
            1 => f.disconnect(),
            2 => {
                f.setting(AdmissionSetting::RevokeProfile {
                    profile_id: f.supervisor_profile,
                });
            }
            3 => {
                let mut policy = f.admission().snapshot().unwrap().policies[&f.project].clone();
                policy.revision += 1;
                f.setting(AdmissionSetting::SetProjectPolicy(policy));
            }
            _ => {
                let execution = ExecutionAuthority::new(&f.store);
                execution
                    .begin_core(&id(), execution.snapshot().unwrap().revision)
                    .unwrap();
            }
        }
        let mut called = false;
        assert!(
            f.admission()
                .submit_once(&f.session, admitted.permit.unwrap(), &frame, |_| {
                    called = true;
                    Ok(())
                })
                .is_err(),
            "variant {variant}"
        );
        assert!(!called);
        assert_eq!(
            f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state,
            AdmissionState::Reserved
        );
    }
}

#[test]
fn concurrent_store_handles_cannot_oversubscribe_shared_account_or_project_budget() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 1);
    let prepared = [f.worker(0), f.worker(1)];
    let requests = [f.request(&prepared[0]), f.request(&prepared[1])];
    let barrier = Arc::new(Barrier::new(3));
    let handles: Vec<_> = prepared
        .iter()
        .zip(&requests)
        .map(|(prepared, request)| {
            let store = Store::open(f.path(), &KEY).unwrap();
            provider_fixture::warm_store(&store);
            let session = f.session.clone();
            let frame = f.frame(prepared, request);
            let request = request.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                policy_fixture::admission(&store).admit(&session, &request, &frame)
            })
        })
        .collect();
    barrier.wait();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    provider_fixture::warm_store(&f.store);
    assert_eq!(f.admission().snapshot().unwrap().attempts.len(), 1);
    assert_eq!(
        prepared
            .iter()
            .filter(|p| f.action(p).state == ExecutionActionState::Dispatched)
            .count(),
        1
    );
    let loser = results.iter().position(Result::is_err).unwrap();
    let mut retry = requests[loser].clone();
    retry.command_id = id();
    retry.expected_revision = f.revision();
    assert!(f
        .admission()
        .admit(&f.session, &retry, &f.frame(&prepared[loser], &retry))
        .is_err());
    assert_eq!(
        f.action(&prepared[loser]).state,
        ExecutionActionState::Prepared
    );
    assert!(f
        .store
        .load_command_projection(ADMISSION, &retry.command_id)
        .unwrap()
        .is_none());
}

#[test]
fn concurrent_exact_duplicate_admissions_mint_only_one_transport_permit() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 1);
    let prepared = f.supervisor();
    let request = f.request(&prepared);
    let barrier = Arc::new(Barrier::new(3));
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let store = Store::open(f.path(), &KEY).unwrap();
            provider_fixture::warm_store(&store);
            let session = f.session.clone();
            let request = request.clone();
            let frame = f.frame(&prepared, &request);
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                policy_fixture::admission(&store).admit(&session, &request, &frame)
            })
        })
        .collect();
    barrier.wait();
    let results: Vec<_> = handles
        .into_iter()
        .map(|h| h.join().unwrap().unwrap())
        .collect();
    assert_eq!(results.iter().filter(|r| r.permit.is_some()).count(), 1);
    assert_eq!(results.iter().filter(|r| r.duplicate).count(), 1);
    provider_fixture::warm_store(&f.store);
    assert_eq!(f.admission().snapshot().unwrap().attempts.len(), 1);
}

#[test]
fn failed_transport_keeps_claimed_reservation_until_execution_resolves_and_reconciles() {
    for worker in [false, true] {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 1);
        let prepared = if worker { f.worker(0) } else { f.supervisor() };
        let request = f.request(&prepared);
        let frame = f.frame(&prepared, &request);
        let admitted = f.admission().admit(&f.session, &request, &frame).unwrap();
        let mut calls = 0;
        assert!(f
            .admission()
            .submit_once(&f.session, admitted.permit.unwrap(), &frame, |_| {
                calls += 1;
                Err(Error::InvalidState(
                    "Synthetic transport uncertainty".into(),
                ))
            })
            .is_err());
        assert_eq!(calls, 1);
        assert_eq!(
            f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state,
            AdmissionState::Claimed
        );
        assert!(f
            .admission()
            .reconcile_reservation(&f.session, &id(), f.revision(), request.dispatch_id)
            .is_err());
        assert!(f
            .admission()
            .admit(&f.session, &request, &frame)
            .unwrap()
            .permit
            .is_none());
        f.resolve_and_close(&prepared, request.dispatch_id);
        let reconciled = f
            .admission()
            .reconcile_reservation(&f.session, &id(), f.revision(), request.dispatch_id)
            .unwrap();
        assert_eq!(
            reconciled.attempts[&request.dispatch_id].state,
            AdmissionState::Reconciled
        );
        assert!(f
            .admission()
            .reconcile_reservation(&f.session, &id(), f.revision(), request.dispatch_id)
            .is_err());
    }
}

fn wait_until_expired(expires_at_ms: u64) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while now() <= expires_at_ms {
        assert!(
            std::time::Instant::now() < deadline,
            "clock did not reach fixture expiry"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn acknowledgment_expiry_before_admission_or_submission_never_reaches_transport() {
    for submit_after_expiry in [false, true] {
        let f = Fixture::new(ChargeExposure::Unknown, 1);
        let prepared = f.supervisor();
        let mut request = f.request(&prepared);
        let frame = f.frame(&prepared, &request);
        let expires_at_ms = now() + 250;
        let ack = DirectedTurnAcknowledgment {
            id: Uuid::new_v4(),
            subject: prepared.subject.clone(),
            project_id: f.project,
            profile_id: prepared.profile_id,
            policy_revision: 1,
            request_hash: frame.digest(),
            expires_at_ms,
            consumed_by: None,
        };
        f.setting(AdmissionSetting::Acknowledge(ack.clone()));
        request.expected_revision = f.revision();
        request.acknowledgment_id = Some(ack.id);
        if submit_after_expiry {
            let admitted = f.admission().admit(&f.session, &request, &frame).unwrap();
            wait_until_expired(expires_at_ms);
            let mut called = false;
            assert!(f
                .admission()
                .submit_once(&f.session, admitted.permit.unwrap(), &frame, |_| {
                    called = true;
                    Ok(())
                })
                .is_err());
            assert!(!called);
            let snapshot = f.admission().snapshot().unwrap();
            assert_eq!(
                snapshot.attempts[&request.dispatch_id].state,
                AdmissionState::Reserved
            );
            assert_eq!(
                snapshot.acknowledgments[&ack.id].consumed_by,
                Some(request.dispatch_id)
            );
            assert!(f
                .admission()
                .admit(&f.session, &request, &frame)
                .unwrap()
                .permit
                .is_none());
        } else {
            wait_until_expired(expires_at_ms);
            assert!(f.admission().admit(&f.session, &request, &frame).is_err());
            f.assert_not_admitted(&prepared, &request);
            assert_eq!(
                f.admission().snapshot().unwrap().acknowledgments[&ack.id].consumed_by,
                None
            );
        }
    }
}

#[test]
fn reduced_project_or_account_limits_fence_existing_permits_and_keep_reservations() {
    for change_project in [false, true] {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
        let a = f.worker(0);
        let b = f.worker(1);
        let first = f.request(&a);
        let first_frame = f.frame(&a, &first);
        let first_receipt = f
            .admission()
            .admit(&f.session, &first, &first_frame)
            .unwrap();
        let second = f.request(&b);
        let second_frame = f.frame(&b, &second);
        let second_receipt = f
            .admission()
            .admit(&f.session, &second, &second_frame)
            .unwrap();
        if change_project {
            let mut policy = f.admission().snapshot().unwrap().policies[&f.project].clone();
            policy.revision += 1;
            policy.max_active_attempts = 1;
            f.setting(AdmissionSetting::SetProjectPolicy(policy));
        } else {
            f.setting(AdmissionSetting::SetAccountLimit(AccountAttemptLimit {
                connection_id: f.connection.id,
                max_active_attempts: 1,
                max_total_attempts: 20,
            }));
        }
        let mut calls = 0;
        for (permit, frame) in [
            (first_receipt.permit.unwrap(), &first_frame),
            (second_receipt.permit.unwrap(), &second_frame),
        ] {
            assert!(f
                .admission()
                .submit_once(&f.session, permit, frame, |_| {
                    calls += 1;
                    Ok(())
                })
                .is_err());
        }
        assert_eq!(calls, 0);
        let snapshot = f.admission().snapshot().unwrap();
        assert_eq!(snapshot.attempts.len(), 2);
        assert!(snapshot
            .attempts
            .values()
            .all(|a| a.state == AdmissionState::Reserved));
        assert_eq!(f.action(&a).state, ExecutionActionState::Dispatched);
        assert_eq!(f.action(&b).state, ExecutionActionState::Dispatched);
    }
}

#[test]
fn reconciled_attempts_still_count_toward_a_reduced_total_account_limit() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let a = f.worker(0);
    let b = f.worker(1);
    let first = f.request(&a);
    let first_frame = f.frame(&a, &first);
    f.admission()
        .admit(&f.session, &first, &first_frame)
        .unwrap();
    let second = f.request(&b);
    let second_frame = f.frame(&b, &second);
    let second_receipt = f
        .admission()
        .admit(&f.session, &second, &second_frame)
        .unwrap();
    f.resolve_and_close(&a, first.dispatch_id);
    f.admission()
        .reconcile_reservation(&f.session, &id(), f.revision(), first.dispatch_id)
        .unwrap();
    f.setting(AdmissionSetting::SetAccountLimit(AccountAttemptLimit {
        connection_id: f.connection.id,
        max_active_attempts: 1,
        max_total_attempts: 1,
    }));
    let mut called = false;
    assert!(f
        .admission()
        .submit_once(
            &f.session,
            second_receipt.permit.unwrap(),
            &second_frame,
            |_| {
                called = true;
                Ok(())
            }
        )
        .is_err());
    assert!(!called);
    let snapshot = f.admission().snapshot().unwrap();
    assert_eq!(
        snapshot.attempts[&first.dispatch_id].state,
        AdmissionState::Reconciled
    );
    assert_eq!(
        snapshot.attempts[&second.dispatch_id].state,
        AdmissionState::Reserved
    );
}

#[test]
fn duplicate_settings_return_exact_historical_receipts_without_restoring_old_limits() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let command_id = id();
    let expected_revision = f.revision();
    let original = AccountAttemptLimit {
        connection_id: f.connection.id,
        max_active_attempts: 2,
        max_total_attempts: 10,
    };
    let first = f
        .admission()
        .update_setting(
            &f.session,
            &command_id,
            expected_revision,
            &Actor::User,
            AdmissionSetting::SetAccountLimit(original.clone()),
        )
        .unwrap();
    f.setting(AdmissionSetting::SetAccountLimit(AccountAttemptLimit {
        connection_id: f.connection.id,
        max_active_attempts: 1,
        max_total_attempts: 5,
    }));
    let before = f.store.replay("application:admission", 0, 100).unwrap();
    let duplicate = f
        .admission()
        .update_setting(
            &f.session,
            &command_id,
            expected_revision,
            &Actor::User,
            AdmissionSetting::SetAccountLimit(original.clone()),
        )
        .unwrap();
    assert_eq!(
        serde_json::to_value(&duplicate).unwrap(),
        serde_json::to_value(&first).unwrap()
    );
    assert_eq!(
        f.admission().snapshot().unwrap().account_limits[&f.connection.id].max_active_attempts,
        1
    );
    assert_eq!(
        f.store.replay("application:admission", 0, 100).unwrap(),
        before
    );
    let mut different = original;
    different.max_total_attempts += 1;
    assert!(f
        .admission()
        .update_setting(
            &f.session,
            &command_id,
            expected_revision,
            &Actor::User,
            AdmissionSetting::SetAccountLimit(different)
        )
        .is_err());
    assert!(f
        .admission()
        .update_setting(
            &f.session,
            &command_id,
            expected_revision,
            &Actor::Supervisor {
                team_id: f.team.to_string(),
                generation: 1
            },
            AdmissionSetting::SetAccountLimit(AccountAttemptLimit {
                connection_id: f.connection.id,
                max_active_attempts: 2,
                max_total_attempts: 10
            })
        )
        .is_err());
}

#[test]
fn reconciliation_duplicate_is_a_receipt_and_cannot_release_another_attempt() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let a = f.worker(0);
    let b = f.worker(1);
    let first = f.request(&a);
    let frame = f.frame(&a, &first);
    f.admission().admit(&f.session, &first, &frame).unwrap();
    let second = f.request(&b);
    let frame = f.frame(&b, &second);
    f.admission().admit(&f.session, &second, &frame).unwrap();
    f.resolve_and_close(&a, first.dispatch_id);
    let command_id = id();
    let revision = f.revision();
    let original = f
        .admission()
        .reconcile_reservation(&f.session, &command_id, revision, first.dispatch_id)
        .unwrap();
    f.setting(AdmissionSetting::SetAccountLimit(AccountAttemptLimit {
        connection_id: f.connection.id,
        max_active_attempts: 2,
        max_total_attempts: 10,
    }));
    let duplicate = f
        .admission()
        .reconcile_reservation(&f.session, &command_id, revision, first.dispatch_id)
        .unwrap();
    assert_eq!(
        serde_json::to_value(&duplicate).unwrap(),
        serde_json::to_value(&original).unwrap()
    );
    assert_eq!(
        f.admission().snapshot().unwrap().attempts[&second.dispatch_id].state,
        AdmissionState::Reserved
    );
    assert!(f
        .admission()
        .reconcile_reservation(&f.session, &command_id, revision, second.dispatch_id)
        .is_err());
    let execution = ExecutionAuthority::new(&f.store);
    execution
        .begin_core(&id(), execution.snapshot().unwrap().revision)
        .unwrap();
    assert!(f
        .admission()
        .reconcile_reservation(&f.session, &command_id, revision, first.dispatch_id)
        .is_err());
}

#[test]
fn profile_expiry_is_rechecked_at_admission_and_before_transport() {
    for submit_after_expiry in [false, true] {
        let f = Fixture::with_profile_lifetime(ChargeExposure::SubscriptionOnly, 1, 1_000);
        let prepared = f.supervisor();
        let request = f.request(&prepared);
        let frame = f.frame(&prepared, &request);
        let expiry = f.admission().snapshot().unwrap().profiles[&prepared.profile_id].expires_at_ms;
        if submit_after_expiry {
            let receipt = f.admission().admit(&f.session, &request, &frame).unwrap();
            wait_until_expired(expiry);
            let mut called = false;
            assert!(f
                .admission()
                .submit_once(&f.session, receipt.permit.unwrap(), &frame, |_| {
                    called = true;
                    Ok(())
                })
                .is_err());
            assert!(!called);
            assert_eq!(
                f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state,
                AdmissionState::Reserved
            );
        } else {
            wait_until_expired(expiry);
            assert!(f.admission().prepare_turn(&f.session, &request).is_err());
            assert!(f.admission().admit(&f.session, &request, &frame).is_err());
            f.assert_not_admitted(&prepared, &request);
        }
    }
}

#[test]
fn duplicate_profile_observation_never_unrevokes_its_current_record() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 1);
    let mut profile = f.admission().snapshot().unwrap().profiles[&f.supervisor_profile]
        .profile
        .clone();
    profile.id = Uuid::new_v4();
    let command_id = id();
    let revision = f.revision();
    let original = f
        .admission()
        .record_profile(
            &f.session,
            &command_id,
            revision,
            NativeProfileObservation::observed(profile.clone(), &f.protocol_profile("supervisor"))
                .unwrap(),
        )
        .unwrap();
    f.setting(AdmissionSetting::RevokeProfile {
        profile_id: profile.id,
    });
    let duplicate = f
        .admission()
        .record_profile(
            &f.session,
            &command_id,
            revision,
            NativeProfileObservation::observed(profile.clone(), &f.protocol_profile("supervisor"))
                .unwrap(),
        )
        .unwrap();
    assert_eq!(
        serde_json::to_value(&duplicate).unwrap(),
        serde_json::to_value(&original).unwrap()
    );
    assert!(f.admission().snapshot().unwrap().profiles[&profile.id].revoked);
    profile.expires_at_ms += 1;
    assert!(f
        .admission()
        .record_profile(
            &f.session,
            &command_id,
            revision,
            NativeProfileObservation::observed(profile, &f.protocol_profile("supervisor")).unwrap()
        )
        .is_err());
}

#[test]
fn reconnecting_the_same_subscription_account_does_not_reset_its_usage() {
    for lifetime_limit in [false, true] {
        let mut f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
        f.setting(AdmissionSetting::SetAccountLimit(AccountAttemptLimit {
            connection_id: f.connection.id,
            max_active_attempts: 1,
            max_total_attempts: if lifetime_limit { 1 } else { 20 },
        }));
        let first = f.worker(0);
        let first_request = f.request(&first);
        let first_frame = f.frame(&first, &first_request);
        f.admission()
            .admit(&f.session, &first_request, &first_frame)
            .unwrap();
        if lifetime_limit {
            f.resolve_and_close(&first, first_request.dispatch_id);
            f.admission()
                .reconcile_reservation(&f.session, &id(), f.revision(), first_request.dispatch_id)
                .unwrap();
        }
        let old_connection = f.connection.clone();
        f.disconnect();
        let coordinator = CoordinatorService::new(Store::open(f.path(), &KEY).unwrap());
        provider_fixture::warm_provider(&coordinator, &f.session);
        let observation = ConnectionObservation {
            provider: old_connection.provider,
            installed: true,
            version: Some(old_connection.runtime_version.clone()),
            authentication: AuthenticationState::Authenticated,
            auth_mode: ConnectionAuthMode::Subscription,
            account_fingerprint: Some(old_connection.account_fingerprint.clone()),
            account_label: Some("fixture@example.test".into()),
            observed_at: chrono::Utc::now().to_rfc3339(),
            billing_source: BillingSource::Unknown,
            credential_precedence_verified: false,
            execution_eligible: false,
            detail: "Same synthetic account reconnected".into(),
        };
        let registry = coordinator
            .update_connection(
                &ConnectionCommand {
                    command_id: id(),
                    expected_revision: coordinator.connections().unwrap().revision,
                    actor: Actor::User,
                    operation: ConnectionOperation::Connect {
                        provider: old_connection.provider,
                        expected_fingerprint: old_connection.account_fingerprint.clone(),
                        expected_runtime_version: old_connection.runtime_version.clone(),
                    },
                },
                Some(&observation),
            )
            .unwrap();
        let connection = &registry.connections[0];
        f.connection.id = Uuid::parse_str(&connection.id).unwrap();
        f.connection.generation = connection.generation;
        assert_ne!(f.connection.id, old_connection.id);
        assert_eq!(
            f.connection.account_fingerprint,
            old_connection.account_fingerprint
        );
        provider_fixture::warm_store(&f.store);
        let mut profile = f.admission().snapshot().unwrap().profiles[&f.second_worker_profile]
            .profile
            .clone();
        profile.id = Uuid::new_v4();
        profile.connection = f.connection.clone();
        f.second_worker_profile = profile.id;
        f.admission()
            .record_profile(
                &f.session,
                &id(),
                f.revision(),
                NativeProfileObservation::observed(profile, &f.protocol_profile("worker-1"))
                    .unwrap(),
            )
            .unwrap();
        let mut policy = f.admission().snapshot().unwrap().policies[&f.project].clone();
        policy.revision += 1;
        policy.allowed_profiles.insert(f.second_worker_profile);
        f.setting(AdmissionSetting::SetProjectPolicy(policy));
        f.setting(AdmissionSetting::SetAccountLimit(AccountAttemptLimit {
            connection_id: f.connection.id,
            max_active_attempts: 1,
            max_total_attempts: if lifetime_limit { 1 } else { 20 },
        }));
        let second = f.worker(1);
        let request = f.request(&second);
        let frame = f.frame(&second, &request);
        assert!(f.admission().admit(&f.session, &request, &frame).is_err());
        assert_eq!(f.action(&second).state, ExecutionActionState::Prepared);
        assert_eq!(f.admission().snapshot().unwrap().attempts.len(), 1);
    }
}

#[test]
fn an_active_assignment_cannot_take_another_slot_through_a_different_workspace() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let first = f.worker(0);
    let first_request = f.request(&first);
    let first_frame = f.frame(&first, &first_request);
    f.admission()
        .admit(&f.session, &first_request, &first_frame)
        .unwrap();
    std::fs::create_dir(f.directory.path().join("duplicate-worker")).unwrap();
    let mut profile = f.admission().snapshot().unwrap().profiles[&f.worker_profile]
        .profile
        .clone();
    profile.id = Uuid::new_v4();
    let profile_id = profile.id;
    profile.profile_hash = f.protocol_profile("duplicate-worker").digest();
    f.admission()
        .record_profile(
            &f.session,
            &id(),
            f.revision(),
            NativeProfileObservation::observed(profile, &f.protocol_profile("duplicate-worker"))
                .unwrap(),
        )
        .unwrap();
    let mut policy = f.admission().snapshot().unwrap().policies[&f.project].clone();
    policy.revision += 1;
    policy.allowed_profiles.insert(profile_id);
    f.setting(AdmissionSetting::SetProjectPolicy(policy));
    let duplicate = f.worker_in(0, "duplicate-worker", profile_id);
    let request = f.request(&duplicate);
    let frame = f.frame(&duplicate, &request);
    assert!(f.admission().admit(&f.session, &request, &frame).is_err());
    assert_eq!(f.action(&duplicate).state, ExecutionActionState::Prepared);
    assert_eq!(f.admission().snapshot().unwrap().attempts.len(), 1);
}

#[test]
fn profile_for_another_physical_worker_directory_and_replaced_directories_are_rejected() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let prepared = f.worker(0);
    let mut wrong = f.request(&prepared);
    wrong.profile_id = f.second_worker_profile;
    assert!(f.admission().prepare_turn(&f.session, &wrong).is_err());
    f.assert_not_admitted(&prepared, &wrong);
    let request = f.request(&prepared);
    let frame = f.frame(&prepared, &request);
    let receipt = f.admission().admit(&f.session, &request, &frame).unwrap();
    let original = prepared.root.as_ref().unwrap();
    std::fs::rename(original, f.directory.path().join("replaced-worker")).unwrap();
    std::fs::create_dir(original).unwrap();
    let mut called = false;
    assert!(f
        .admission()
        .submit_once(&f.session, receipt.permit.unwrap(), &frame, |_| {
            called = true;
            Ok(())
        })
        .is_err());
    assert!(!called);
    assert_eq!(
        f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state,
        AdmissionState::Reserved
    );
}

#[test]
fn plan_revocation_cannot_commit_between_the_transport_claim_and_submission() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 1);
    let prepared = f.supervisor();
    let request = f.request(&prepared);
    let frame = f.frame(&prepared, &request);
    let receipt = f.admission().admit(&f.session, &request, &frame).unwrap();
    let plan_revision = PlanRegistry::new(&f.store)
        .snapshot(f.team)
        .unwrap()
        .unwrap()
        .revision;
    let store = Store::open(f.path(), &KEY).unwrap();
    let session = f.session.clone();
    let team_id = f.team;
    let (start, started) = std::sync::mpsc::channel();
    let (attempting, attempted) = std::sync::mpsc::channel();
    let (finished, finish) = std::sync::mpsc::channel();
    let revoker = std::thread::spawn(move || {
        started.recv().unwrap();
        attempting.send(()).unwrap();
        let result = PlanRegistry::new(&store).execute(
            &session,
            &PlanCommand {
                command_id: id(),
                expected_revision: plan_revision,
                team_id,
                actor: PlanActor::User,
                operation: PlanOperation::Stop,
            },
        );
        finished.send(result).unwrap();
    });
    let mut submitted = false;
    f.admission()
        .submit_once(&f.session, receipt.permit.unwrap(), &frame, |bytes| {
            assert_eq!(bytes, frame.bytes());
            start.send(()).unwrap();
            attempted
                .recv_timeout(std::time::Duration::from_secs(1))
                .unwrap();
            assert!(matches!(
                finish.recv_timeout(std::time::Duration::from_millis(75)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ));
            submitted = true;
            Ok(())
        })
        .unwrap();
    assert!(submitted);
    let stopped = finish
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap()
        .unwrap();
    revoker.join().unwrap();
    assert_eq!(stopped.snapshot.status, TeamPlanStatus::Stopped);
    // The revoker committed through another connection. Reinspect the actual
    // original Store before the final read; the guarded submission has ended.
    provider_fixture::warm_store(&f.store);
    assert_eq!(
        f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state,
        AdmissionState::Claimed
    );
}

#[path = "admission/managed.rs"]
mod managed;
#[path = "admission/native_dispatch.rs"]
mod native_dispatch;
#[path = "admission/native_worker.rs"]
mod native_worker;
#[path = "admission/worker_context_reads.rs"]
mod worker_context_reads;
#[path = "admission/worker_turn_desktop.rs"]
mod worker_turn_desktop;

#[path = "admission/tool_approvals.rs"]
mod tool_approvals;

#[path = "admission/startup_recovery.rs"]
mod startup_recovery;

#[cfg(feature = "fixture-dispatch")]
#[path = "admission/native_approvals.rs"]
mod native_approvals;

#[cfg(feature = "fixture-dispatch")]
#[path = "admission/approval_desktop.rs"]
mod approval_desktop;

#[cfg(feature = "fixture-dispatch")]
#[path = "admission/native_dispatch_recovery.rs"]
mod native_dispatch_recovery;

#[test]
fn native_context_metadata_closes_cold_provider_and_admission_proofs() {
    for supervisor in [false, true] {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
        let prepared = if supervisor {
            f.supervisor()
        } else {
            f.worker(0)
        };
        let key = match prepared.subject {
            AdmissionSubject::Worker {
                run_id, action_id, ..
            } => format!("context.startup.v1:{run_id}:{action_id}"),
            AdmissionSubject::Supervisor {
                run_id, action_id, ..
            } => format!("context.supervisor-startup.v1:{run_id}:{action_id}"),
            _ => panic!("context fixture subject"),
        };
        let saved = f.store.load_projection(&key).unwrap().unwrap();
        let command = saved.value["command_id"].as_str().unwrap();
        let original = f
            .store
            .authenticated_command_projection(&key, command)
            .unwrap()
            .unwrap();
        assert_eq!(
            original.ownership,
            codeswitch_storage::InventoryOwnership::project(f.project.to_string())
        );
        assert_eq!(original.projection, saved.value);
        let event = f
            .store
            .load_command_evidence(&key, command)
            .unwrap()
            .unwrap();
        assert_eq!(event.events.len(), 1);
        assert_eq!(event.events[0].project_id, "application:context-delivery");
        let admission = f.admission().snapshot().unwrap();
        let cold = Store::open(f.path(), &KEY).unwrap();
        provider_fixture::warm_store(&cold);
        assert_eq!(
            cold.read_provider_connections_current().unwrap().revision,
            2
        );
        assert_eq!(
            serde_json::to_value(policy_fixture::admission(&cold).snapshot().unwrap()).unwrap(),
            serde_json::to_value(admission).unwrap()
        );
        assert_eq!(
            cold.load_command_evidence(&key, command).unwrap().unwrap(),
            event
        );
    }
}
