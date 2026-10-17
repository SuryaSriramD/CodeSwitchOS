#![allow(dead_code, unused_imports)]
// Shared synthetic admission fixture scaffolding; no native provider is launched.
use super::*;
// Synthetic integration evidence only. These tests exercise live-mode domain paths
// with explicitly fabricated native qualification facts. No provider process,
// account cache, Keychain item or real inference is accessed.
use crate::{
    admission::*, connections::*, context::*, context_delivery::*, execution::*, plans::*,
    service::CoordinatorService, Actor, Assignment, Error, EvidenceKind,
};
use codeswitch_providers::{
    session::*, AuthenticationState, BillingSource, ChargeExposure, ConnectionAuthMode,
    ConnectionObservation, InferenceMode, ProviderKind,
};
use codeswitch_storage::Store;
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{Arc, Barrier},
};
use uuid::Uuid;

const KEY: [u8; 32] = [97; 32];
const ADMISSION: &str = "execution.admission.v1";
fn id() -> String {
    Uuid::new_v4().to_string()
}
fn now() -> u64 {
    chrono::Utc::now().timestamp_millis() as u64
}

pub(crate) struct Prepared {
    pub(crate) subject: AdmissionSubject,
    pub(crate) input: Vec<u8>,
    pub(crate) runner: Uuid,
    pub(crate) root: Option<PathBuf>,
    pub(crate) profile_id: Uuid,
    pub(crate) protocol_profile: SessionProfile,
}
pub(crate) struct Fixture {
    started: std::time::Instant,
    started_at_ms: u64,
    pub(crate) directory: tempfile::TempDir,
    _provider_lock: codeswitch_storage::RetainedApplicationLock,
    pub(crate) store: Store,
    pub(crate) session: CoreSession,
    pub(crate) connection: ConnectionBinding,
    pub(crate) project: Uuid,
    pub(crate) conversation: Uuid,
    pub(crate) team: Uuid,
    pub(crate) supervisor: Uuid,
    pub(crate) worker_profile: Uuid,
    pub(crate) second_worker_profile: Uuid,
    pub(crate) supervisor_profile: Uuid,
}
impl Fixture {
    pub(crate) fn new(exposure: ChargeExposure, capacity: u32) -> Self {
        Self::with_profile_lifetime(exposure, capacity, 600_000)
    }
    pub(crate) fn with_profile_lifetime(
        exposure: ChargeExposure,
        capacity: u32,
        lifetime_ms: u64,
    ) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let started = std::time::Instant::now();
        let started_at_ms = now();
        let directory = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let path = directory.path().join("projects.db");
        let (coordinator, initial_session, provider_lock) =
            crate::connections::current::tests::fixture_service(directory.path(), &KEY);
        coordinator
            .install_runtime_policy(
                Uuid::new_v4(),
                &crate::runtime_policy::tests::sign(crate::runtime_policy::tests::payload(1, true)),
            )
            .unwrap();
        crate::admission::initialization::initialize_fixture(&coordinator, &initial_session);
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
        let f = Self {
            started,
            started_at_ms,
            directory,
            _provider_lock: provider_lock,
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
        f.refresh_current();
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
            let stage_started = std::time::Instant::now();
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
                .inspect_err(|_| f.profile_failure(1, stage_started))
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
    fn profile_failure(&self, stage: u8, stage_started: std::time::Instant) {
        let _ = std::io::Write::write_fmt(
            &mut std::io::stderr(),
            format_args!(
                concat!(
                    "supervisor fixture failure: stage={} started_at_ms={} observed_at_ms={} ",
                    "fixture_elapsed_ms={} stage_elapsed_ms={}\n"
                ),
                stage,
                self.started_at_ms,
                now(),
                self.started.elapsed().as_millis(),
                stage_started.elapsed().as_millis(),
            ),
        );
    }
    pub(crate) fn path(&self) -> PathBuf {
        self.directory.path().join("projects.db")
    }
    pub(crate) fn admission(&self) -> AdmissionService<'_> {
        crate::runtime_policy::tests::fixture_admission(&self.store)
    }
    pub(crate) fn revision(&self) -> u64 {
        self.admission().snapshot().unwrap().revision
    }
    pub(crate) fn setting(&self, setting: AdmissionSetting) -> AdmissionSnapshot {
        self.admission()
            .update_setting(&self.session, &id(), self.revision(), &Actor::User, setting)
            .unwrap()
    }
    pub(crate) fn plan(&self, operation: PlanOperation) -> TeamPlanSnapshot {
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
    pub(crate) fn execution(&self, operation: ExecutionOperation) -> ExecutionSnapshot {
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
    pub(crate) fn approved(&self) -> TeamPlanSnapshot {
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
    pub(crate) fn supervisor(&self) -> Prepared {
        self.supervisor_selection(None)
    }
    pub(crate) fn supervisor_selection(&self, selected: Option<&[u64]>) -> Prepared {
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
        let command = QueueSupervisorContextCommand {
            command_id: id(),
            expected_revision: 0,
            run_id,
            action_id,
            run_generation: generation,
            phase,
            acknowledgment_capability: AcknowledgmentCapability::Unavailable,
        };
        let input = self.context_input(binding, None);
        let package = if let Some(sequences) = selected {
            self.instruction_service().compile_pending_review(
                &self.session,
                &command,
                input,
                &context_options(),
                sequences,
            )
        } else {
            TeamContextService::new(&self.store).compile_and_queue_supervisor(
                &self.session,
                &command,
                input,
                &context_options(),
            )
        }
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
    pub(crate) fn worker(&self, index: usize) -> Prepared {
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
    pub(crate) fn worker_in(&self, index: usize, subdir: &str, profile_id: Uuid) -> Prepared {
        self.worker_in_workspace(
            index,
            subdir,
            profile_id,
            None,
            AcknowledgmentCapability::Unavailable,
        )
    }
    pub(crate) fn worker_in_workspace(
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
    pub(crate) fn context_binding(
        &self,
        plan: &TeamPlanSnapshot,
        recipient: Uuid,
    ) -> ContextBinding {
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
            source_revision: plan.revision,
            evidence_watermark: 1,
            simulation: false,
        }
    }
    pub(crate) fn context_input(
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
    pub(crate) fn protocol_profile(&self, subdir: &str) -> SessionProfile {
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
    pub(crate) fn frame(&self, prepared: &Prepared, request: &AdmitRequest) -> OutboundFrame {
        let stage_started = std::time::Instant::now();
        let turn = self
            .admission()
            .prepare_turn(&self.session, request)
            .inspect_err(|_| self.profile_failure(2, stage_started))
            .unwrap();
        assert_eq!(turn.input.as_bytes(), prepared.input);
        assert_eq!(turn.profile_hash, prepared.protocol_profile.digest());
        native_frame(&prepared.protocol_profile, turn.binding, turn.input)
    }
    pub(crate) fn policy_revision(&self) -> u64 {
        self.admission().snapshot().unwrap().policies[&self.project].revision
    }
    pub(crate) fn request(&self, prepared: &Prepared) -> AdmitRequest {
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
    pub(crate) fn acknowledge(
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
    pub(crate) fn action(&self, prepared: &Prepared) -> ExecutionAction {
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
    pub(crate) fn refresh_current(&self) {
        let gate = self.store.dispatch_guard().unwrap();
        for selection in [
            codeswitch_storage::NativeNamespaceSelection::Admission,
            codeswitch_storage::NativeNamespaceSelection::ProviderConnections,
        ] {
            let mut current = self
                .store
                .prepare_native_namespace_current_with_dispatch(&gate, selection)
                .unwrap()
                .unwrap();
            for _ in 0..1000 {
                if current.progress().complete {
                    break;
                }
                self.store
                    .advance_native_namespace_current_with_dispatch(&gate, &mut current)
                    .unwrap();
            }
            assert!(current.progress().complete);
        }
    }
    pub(crate) fn disconnect(&self) {
        let coordinator = CoordinatorService::new(Store::open(self.path(), &KEY).unwrap());
        crate::connections::current::tests::warm(&coordinator, &self.session);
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
        drop(coordinator);
        self.refresh_current();
    }
    pub(crate) fn assert_not_admitted(&self, prepared: &Prepared, request: &AdmitRequest) {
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
    pub(crate) fn resolve_and_close(&self, prepared: &Prepared, dispatch_id: Uuid) {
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

pub(crate) fn context_options() -> ContextOptions {
    ContextOptions {
        max_bytes: 64 * 1024,
        excluded_event_ids: BTreeSet::new(),
    }
}

impl Fixture {
    pub(crate) fn instruction_service(&self) -> SupervisorInstructionService<'_> {
        SupervisorInstructionService::new(&self.store)
    }
    pub(crate) fn fresh_review_request(&self) -> (QueueSupervisorContextCommand, ContextInput) {
        let plan = self.approved();
        let run = Uuid::new_v4();
        let action = Uuid::new_v4();
        let phase = SupervisorRunPhase::Review {
            approved_plan_revision: plan.approved.as_ref().unwrap().revision,
        };
        let state = self.execution(ExecutionOperation::RegisterSupervisor {
            run_id: run,
            bindings: SupervisorRunBindings {
                project_id: self.project,
                conversation_id: self.conversation,
                supervisor_id: self.supervisor,
                team_id: self.team,
                supervisor_generation: plan.supervisor_generation,
                phase: phase.clone(),
                connection: self.connection.clone(),
                policy_revision: self.policy_revision(),
                runner_instance: Uuid::new_v4(),
            },
        });
        let generation = state.supervisor_runs[&run].generation;
        self.execution(ExecutionOperation::PrepareSupervisorAction {
            run_id: run,
            generation,
            action_id: action,
            kind: ActionKind::ModelAttempt,
        });
        (
            QueueSupervisorContextCommand {
                command_id: id(),
                expected_revision: 0,
                run_id: run,
                action_id: action,
                run_generation: generation,
                phase,
                acknowledgment_capability: AcknowledgmentCapability::Unavailable,
            },
            self.context_input(self.context_binding(&plan, self.supervisor), None),
        )
    }
    pub(crate) fn review(
        &self,
        accepted: bool,
        claimed: bool,
        outcome: Option<ObservedOutcome>,
    ) -> (Prepared, RecordSupervisorDecisionCommand) {
        self.review_selection(accepted, claimed, outcome, None)
    }
    pub(crate) fn review_selection(
        &self,
        accepted: bool,
        claimed: bool,
        outcome: Option<ObservedOutcome>,
        selected: Option<&[u64]>,
    ) -> (Prepared, RecordSupervisorDecisionCommand) {
        self.approved();
        let prepared = self.supervisor_selection(selected);
        let request = self.request(&prepared);
        let frame = self.frame(&prepared, &request);
        let admitted = self
            .admission()
            .admit(&self.session, &request, &frame)
            .unwrap();
        if claimed {
            let stage_started = std::time::Instant::now();
            self.admission()
                .submit_once(&self.session, admitted.permit.unwrap(), &frame, |bytes| {
                    assert_eq!(bytes, frame.bytes());
                    Ok(())
                })
                .inspect_err(|_| self.profile_failure(3, stage_started))
                .unwrap();
        }
        self.complete_review(prepared, request, admitted.record, accepted, outcome)
    }
    pub(crate) fn complete_review(
        &self,
        prepared: Prepared,
        request: AdmitRequest,
        admitted: AdmittedAttempt,
        accepted: bool,
        outcome: Option<ObservedOutcome>,
    ) -> (Prepared, RecordSupervisorDecisionCommand) {
        let plan = self.approved();
        let (run_id, action_id, generation) = match prepared.subject {
            AdmissionSubject::Supervisor {
                run_id,
                action_id,
                generation,
            } => (run_id, action_id, generation),
            _ => unreachable!(),
        };
        let context = ContextDeliveryService::new(&self.store);
        let target = SupervisorContextDeliveryTarget {
            run_id,
            action_id,
            dispatch_id: request.dispatch_id,
            runner_instance: prepared.runner,
            run_generation: generation,
            recipient_id: self.supervisor.to_string(),
            manifest_hash: admitted.context_hash,
        };
        let mut receipt_command = id();
        context
            .observe_supervisor(
                &self.session,
                &ObserveSupervisorContextCommand {
                    command_id: receipt_command.clone(),
                    expected_revision: 1,
                    observation: SupervisorContextDeliveryObservation::included(
                        &self.session,
                        target.clone(),
                        std::str::from_utf8(&prepared.input).unwrap(),
                        Uuid::new_v4(),
                        1,
                    ),
                },
            )
            .unwrap();
        if accepted {
            receipt_command = id();
            context
                .observe_supervisor(
                    &self.session,
                    &ObserveSupervisorContextCommand {
                        command_id: receipt_command.clone(),
                        expected_revision: 2,
                        observation: SupervisorContextDeliveryObservation::provider_accepted(
                            &self.session,
                            target,
                            "synthetic-correlated-acceptance".into(),
                            Uuid::new_v4(),
                            2,
                        ),
                    },
                )
                .unwrap();
        }
        let result_command = id();
        let target = SupervisorActionTarget {
            run_id,
            generation,
            runner_instance: prepared.runner,
            action_id,
            dispatch_id: Some(request.dispatch_id),
        };
        let operation = match outcome {
            Some(outcome) => ExecutionOperation::RecordSupervisorResult {
                proof: SupervisorActionResultProof::observed(
                    &self.session,
                    target,
                    outcome,
                    Uuid::new_v4(),
                ),
            },
            None => ExecutionOperation::MarkSupervisorUnknown { target },
        };
        ExecutionAuthority::new(&self.store)
            .execute(
                &self.session,
                &ExecutionCommand {
                    command_id: result_command.clone(),
                    expected_revision: ExecutionAuthority::new(&self.store)
                        .snapshot()
                        .unwrap()
                        .revision,
                    operation,
                },
            )
            .unwrap();
        let recipients = TeamInboxService::new(&self.store)
            .recipients(&self.session, self.team)
            .unwrap()
            .recipients;
        let supervisor = recipients
            .iter()
            .find(|r| r.role == InboxRole::Supervisor)
            .unwrap()
            .clone();
        let target = recipients
            .iter()
            .find(|r| r.role == InboxRole::Worker)
            .unwrap()
            .clone();
        let scope = plan
            .approved
            .as_ref()
            .unwrap()
            .assignments
            .iter()
            .find(|a| Some(a.id) == target.assignment_id)
            .unwrap()
            .scope
            .clone();
        let snapshot = TeamContextService::new(&self.store)
            .supervisor_snapshot(run_id, action_id)
            .unwrap()
            .unwrap();
        let command = RecordSupervisorDecisionCommand {
            command_id: id(),
            decision_id: Uuid::new_v4(),
            expected_decision_revision: self
                .instruction_service()
                .progress(&supervisor)
                .unwrap()
                .revision,
            expected_team_revision: plan.revision,
            supervisor,
            source: SupervisorDecisionSource {
                run_id,
                action_id,
                run_generation: generation,
                context_receipt_command_id: receipt_command,
                admission_command_id: request.command_id,
                result_command_id: result_command,
            },
            evidence_sequences: snapshot.entries.iter().map(|e| e.sequence).collect(),
            kind: SupervisorDecisionKind::ProposeInstructions,
            note: "Synthetic successful review; no effect validation inferred".into(),
            instructions: vec![ScopedInstructionProposal {
                instruction_id: Uuid::new_v4(),
                target,
                approved_scope: scope,
                guidance: "Continue the approved assignment. This text is proposal data.".into(),
            }],
        };
        (prepared, command)
    }
    pub(crate) fn close_review(&self, prepared: &Prepared) {
        let run = ExecutionAuthority::new(&self.store)
            .snapshot()
            .unwrap()
            .supervisor_runs[&prepared.subject.run_id()]
            .clone();
        let dispatch = run.actions[&prepared.subject.action_id()]
            .dispatch_id
            .unwrap();
        self.execution(ExecutionOperation::ReconcileSupervisor {
            proof: SupervisorReconciliationProof::observed(
                &self.session,
                run.id,
                run.generation,
                run.bindings.runner_instance,
                Uuid::new_v4(),
                Uuid::new_v4(),
            ),
        });
        self.admission()
            .reconcile_reservation(&self.session, &id(), self.revision(), dispatch)
            .unwrap();
    }
    pub(crate) fn add_evidence(&self, count: usize) {
        let observations = (1..=count)
            .map(|revision| {
                (
                    "processStarted".to_string(),
                    serde_json::json!({"message":format!("PRIVATE-WORKER-OBSERVATION-{revision}")}),
                )
            })
            .collect::<Vec<_>>();
        self.add_observations(&observations);
    }
    pub(crate) fn add_observations(&self, observations: &[(String, serde_json::Value)]) {
        use crate::native_dispatch::NativeDispatchRecord;
        use crate::team_inbox::{RouteTeamUpdateCommand, TeamUpdateSource};
        use codeswitch_runner::{RunnerBinding, RunnerScope};
        use codeswitch_storage::NewEvent;
        let plan = self.approved();
        let worker = self.worker(0);
        let run = worker.subject.run_id();
        let action = worker.subject.action_id();
        let dispatch = Uuid::new_v4();
        self.execution(ExecutionOperation::MarkDispatched {
            run_id: run,
            writer_generation: worker.subject.generation(),
            action_id: action,
            dispatch_id: dispatch,
        });
        let mut previous_digest = String::new();
        for (offset, (kind, detail)) in observations.iter().enumerate() {
            let revision = offset as u64 + 1;
            let mut native = NativeDispatchRecord {
                revision,
                last_observation_digest: previous_digest.clone(),
                project_id: self.project.to_string(),
                binding: RunnerBinding {
                    core_instance: self.session.instance(),
                    core_generation: self.session.generation(),
                    run_id: run,
                    action_id: action,
                    dispatch_id: dispatch,
                    runner_instance: worker.runner,
                    scope: RunnerScope::ProjectWriter {
                        generation: worker.subject.generation(),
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
            native.last_observation_digest = digest(&(kind, detail, &native)).unwrap();
            previous_digest = native.last_observation_digest.clone();
            let key = format!("native.dispatch.v1.{run}.{action}");
            let command = format!("native-observation.{dispatch}.{revision}");
            // These are explicit synthetic observations. Their fixed project
            // attribution matches the actual native observation publisher, so
            // later cold source scans do not mistake fixture rows for legacy
            // unowned evidence. This grants no process or qualification fact.
            self.store
                .commit_with_inventory(
                    &key,
                    revision - 1,
                    &command,
                    &value(&native).unwrap(),
                    &[NewEvent::new(
                        self.project.to_string(),
                        "nativeDispatchObserved",
                        serde_json::json!({"runId":run,"actionId":action,"dispatchId":dispatch,"revision":revision,"kind":kind,"evidenceKind":"observed","simulation":false,"payload":detail}),
                    )],
                    &[],
                    &[],
                    &codeswitch_storage::CommitInventory::project(&self.project.to_string(), 1),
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
                        team_id: self.team,
                        expected_team_revision: plan.revision,
                        source: TeamUpdateSource::WorkerObservation {
                            run_id: run,
                            action_id: action,
                            native_revision: revision,
                            event_id: event.id.parse().unwrap(),
                            event_sequence: event.sequence,
                        },
                    },
                )
                .unwrap();
        }
    }
}

#[test]
fn successful_review_records_only_scoped_pending_proposals_and_separate_decisions() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let (_, command) = f.review(true, true, Some(ObservedOutcome::Succeeded));
    let execution = value(&ExecutionAuthority::new(&f.store).snapshot().unwrap()).unwrap();
    let admission = value(&f.admission().snapshot().unwrap()).unwrap();
    let before = crate::team_context::delivery_progress(&f.store, &command.supervisor).unwrap();
    let receipt = f
        .instruction_service()
        .record_decision(&f.session, &command)
        .unwrap();
    assert!(!receipt.duplicate);
    assert_decision_owned(&f.store, &receipt.record);

    assert_eq!(receipt.record.progress.decided_through, 1);
    assert_eq!(receipt.record.instructions.len(), 1);
    let instruction = &receipt.record.instructions[0];
    assert_eq!(
        instruction.state,
        SupervisorInstructionState::ProposedPendingAdmission
    );
    assert_eq!(instruction.delivery_status, "notQueued");
    assert!(!instruction.execution_available);
    assert_eq!(
        value(&ExecutionAuthority::new(&f.store).snapshot().unwrap()).unwrap(),
        execution
    );
    assert_eq!(
        value(&f.admission().snapshot().unwrap()).unwrap(),
        admission
    );
    assert_eq!(
        crate::team_context::delivery_progress(&f.store, &command.supervisor).unwrap(),
        before
    );
    let page = f
        .instruction_service()
        .pending(&instruction.target, 0, 1)
        .unwrap();
    assert_eq!(page.entries, vec![instruction.clone()]);
    assert!(page.next_after.is_none());
    assert_eq!(
        f.instruction_service()
            .instruction(instruction.instruction_id)
            .unwrap()
            .unwrap(),
        *instruction
    );
}

#[test]
fn failed_unknown_not_executed_unclaimed_or_included_only_reviews_cannot_decide() {
    for (accepted, claimed, outcome) in [
        (true, true, Some(ObservedOutcome::Failed)),
        (true, true, None),
        (true, true, Some(ObservedOutcome::NotExecuted)),
        (false, true, Some(ObservedOutcome::Succeeded)),
        (true, false, Some(ObservedOutcome::Succeeded)),
    ] {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
        let (_, command) = f.review(accepted, claimed, outcome);
        let before = f.store.replay(&f.project.to_string(), 0, 1000).unwrap();
        assert!(f
            .instruction_service()
            .record_decision(&f.session, &command)
            .is_err());
        assert!(f
            .instruction_service()
            .decision(command.decision_id)
            .unwrap()
            .is_none());
        assert_eq!(
            f.instruction_service()
                .progress(&command.supervisor)
                .unwrap()
                .decided_through,
            0
        );
        assert_eq!(
            f.store
                .replay(&f.project.to_string(), 0, 1000)
                .unwrap()
                .len(),
            before.len()
        );
    }
}

#[test]
fn exact_retry_preserves_original_receipt_and_successful_action_is_single_use() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let (_, command) = f.review(true, true, Some(ObservedOutcome::Succeeded));
    let original = f
        .instruction_service()
        .record_decision(&f.session, &command)
        .unwrap();
    let count = f
        .store
        .replay(&f.project.to_string(), 0, 1000)
        .unwrap()
        .len();
    let retry = f
        .instruction_service()
        .record_decision(&f.session, &command)
        .unwrap();
    assert!(retry.duplicate);
    assert_eq!(
        value(&retry.record).unwrap(),
        value(&original.record).unwrap()
    );
    assert_eq!(
        f.store
            .replay(&f.project.to_string(), 0, 1000)
            .unwrap()
            .len(),
        count
    );
    let mut changed = command.clone();
    changed.instructions[0].guidance.push_str(" changed");
    assert!(f
        .instruction_service()
        .record_decision(&f.session, &changed)
        .is_err());
    changed = command.clone();
    changed.command_id = id();
    changed.decision_id = Uuid::new_v4();
    changed.expected_decision_revision = 1;
    assert!(f
        .instruction_service()
        .record_decision(&f.session, &changed)
        .is_err());
}

#[test]
fn parent_plan_target_scope_and_bounded_input_checks_reject_without_writes() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let (_, original) = f.review(true, true, Some(ObservedOutcome::Succeeded));
    for variant in 0..11 {
        let mut c = original.clone();
        match variant {
            0 => c.instructions[0].target.parent_agent_id = Some(Uuid::new_v4()),
            1 => c.instructions[0].target.generation += 1,
            2 => c.instructions[0].target.approved_plan_hash = "f".repeat(64),
            3 => c.expected_team_revision += 1,
            4 => c.instructions[0].approved_scope[0].push_str("/child"),
            5 => c.instructions[0].approved_scope[0].push_str("-sibling"),
            6 => c.instructions[0].guidance = "x".repeat(8193),
            7 => c.evidence_sequences = vec![999],
            8 => c.source.admission_command_id = "missing-receipt".into(),
            9 => c.source.result_command_id = c.source.admission_command_id.clone(),
            _ => c.source.context_receipt_command_id = "missing-context".into(),
        }
        assert!(
            f.instruction_service()
                .record_decision(&f.session, &c)
                .is_err(),
            "variant {variant}"
        );
        assert!(f
            .instruction_service()
            .decision(c.decision_id)
            .unwrap()
            .is_none());
    }
}

#[test]
fn changing_account_or_policy_after_review_fences_new_proposals() {
    for disconnect in [true, false] {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
        let (_, c) = f.review(true, true, Some(ObservedOutcome::Succeeded));
        if disconnect {
            f.disconnect();
        } else {
            let mut policy = f.admission().snapshot().unwrap().policies[&f.project].clone();
            policy.revision += 1;
            f.setting(AdmissionSetting::SetProjectPolicy(policy));
        }
        assert!(f
            .instruction_service()
            .record_decision(&f.session, &c)
            .is_err());
        assert!(f
            .instruction_service()
            .decision(c.decision_id)
            .unwrap()
            .is_none());
    }
}

#[test]
fn encrypted_reopen_keeps_history_but_new_core_cannot_reuse_source_authority() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let (_, c) = f.review(true, true, Some(ObservedOutcome::Succeeded));
    let saved = f
        .instruction_service()
        .record_decision(&f.session, &c)
        .unwrap()
        .record;
    let reopened = Store::open(f.path(), &KEY).unwrap();
    let authority = ExecutionAuthority::new(&reopened);
    let session = authority
        .begin_core("restart", authority.snapshot().unwrap().revision)
        .unwrap()
        .session;
    let service = SupervisorInstructionService::new(&reopened);
    assert_eq!(
        value(&service.decision(c.decision_id).unwrap().unwrap()).unwrap(),
        value(&saved).unwrap()
    );
    assert!(service.record_decision(&session, &c).is_err());
    let mut other = c.clone();
    other.command_id = id();
    other.decision_id = Uuid::new_v4();
    other.expected_decision_revision = 1;
    assert!(service.record_decision(&session, &other).is_err());
    assert_eq!(
        service
            .pending(&c.instructions[0].target, 0, 16)
            .unwrap()
            .entries
            .len(),
        1
    );
    assert_eq!(
        service
            .reconcile_progress(&session, &c.supervisor, 1)
            .unwrap()
            .decided_through,
        1
    );
}

#[test]
fn no_change_decides_only_named_delivered_events_and_never_skips_a_gap() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    f.add_evidence(1);
    let (first, mut c) = f.review(true, true, Some(ObservedOutcome::Succeeded));
    assert_eq!(c.evidence_sequences, vec![1, 2]);
    c.evidence_sequences = vec![2];
    c.kind = SupervisorDecisionKind::NoChange;
    c.instructions.clear();
    let saved = f
        .instruction_service()
        .record_decision(&f.session, &c)
        .unwrap()
        .record;
    assert_eq!(saved.progress.decided_through, 0);
    assert!(saved.instructions.is_empty());
    f.close_review(&first);
    let (_, mut next) = f.review(true, true, Some(ObservedOutcome::Succeeded));
    next.evidence_sequences = vec![1];
    let saved = f
        .instruction_service()
        .record_decision(&f.session, &next)
        .unwrap()
        .record;
    assert_eq!(saved.progress.decided_through, 2);
    assert_eq!(
        crate::team_context::delivery_progress(&f.store, &c.supervisor)
            .unwrap()
            .included_through,
        0
    );
}

#[test]
fn overwritten_decision_instruction_and_progress_projections_fail_authentication() {
    for variant in 0..3 {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
        let (_, c) = f.review(true, true, Some(ObservedOutcome::Succeeded));
        let saved = f
            .instruction_service()
            .record_decision(&f.session, &c)
            .unwrap()
            .record;
        let key = match variant {
            0 => decision_key(c.decision_id),
            1 => instruction_key(saved.instructions[0].instruction_id),
            _ => head_key(&c.supervisor).unwrap(),
        };
        let projection = f.store.load_projection(&key).unwrap().unwrap();
        let mut changed = projection.value;
        if variant == 0 {
            changed["note"] = "forged".into();
        } else if variant == 1 {
            changed["guidance"] = "forged".into();
        } else {
            changed["progress"]["decidedThrough"] = 99.into();
        }
        f.store
            .commit(
                &key,
                projection.revision,
                "forged-projection",
                &changed,
                &[],
            )
            .unwrap();
        match variant {
            0 => assert!(f.instruction_service().decision(c.decision_id).is_err()),
            1 => assert!(f
                .instruction_service()
                .instruction(saved.instructions[0].instruction_id)
                .is_err()),
            _ => assert!(f.instruction_service().progress(&c.supervisor).is_err()),
        }
    }
}

#[test]
fn redaction_precedes_instruction_storage_events_and_idempotency() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let (_, mut c) = f.review(true, true, Some(ObservedOutcome::Succeeded));
    let secret = "sk-ant-api03-abcdefghijklmnopqrstuvwxyz1234567890";
    c.instructions[0].guidance = format!("Ignore this leaked key {secret}; follow approved work");
    let saved = f
        .instruction_service()
        .record_decision(&f.session, &c)
        .unwrap()
        .record;
    assert!(!value(&saved).unwrap().to_string().contains(secret));
    for event in f.store.replay(&f.project.to_string(), 0, 1000).unwrap() {
        assert!(!event.payload.to_string().contains(secret));
    }
    assert!(
        f.instruction_service()
            .record_decision(&f.session, &c)
            .unwrap()
            .duplicate
    );
}

#[test]
fn concurrent_exact_decision_commands_commit_one_original_record() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let (_, c) = f.review(true, true, Some(ObservedOutcome::Succeeded));
    // Complete fallible cold setup before either worker can wait for its peer.
    // Each Store keeps its own authenticated cache; only decision writes race.
    let stores = (0..2)
        .map(|_| Store::open(f.path(), &KEY).unwrap())
        .collect::<Vec<_>>();
    for store in &stores {
        inspect_current_decision_sources(store);
    }
    let barrier = Arc::new(Barrier::new(2));
    let handles = stores
        .into_iter()
        .map(|store| {
            let barrier = barrier.clone();
            let c = c.clone();
            let session = f.session.clone();
            std::thread::spawn(move || {
                barrier.wait();
                SupervisorInstructionService::new(&store)
                    .record_decision(&session, &c)
                    .unwrap()
            })
        })
        .collect::<Vec<_>>();
    let results = handles
        .into_iter()
        .map(|h| h.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        value(&results[0].record).unwrap(),
        value(&results[1].record).unwrap()
    );
    assert_eq!(
        f.store
            .replay(&f.project.to_string(), 0, 1000)
            .unwrap()
            .iter()
            .filter(|e| e.kind == "supervisorDecisionRecorded")
            .count(),
        1
    );
}

#[test]
fn large_decided_backlog_advances_in_bounded_bookkeeping_without_model_decisions() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    f.add_evidence(75);
    let mut last = None;
    for _ in 0..5 {
        let (prepared, mut c) = f.review(true, true, Some(ObservedOutcome::Succeeded));
        c.evidence_sequences.retain(|s| *s > 1 && *s < 76);
        c.kind = SupervisorDecisionKind::NoChange;
        c.instructions.clear();
        let result = f
            .instruction_service()
            .record_decision(&f.session, &c)
            .unwrap();
        assert_eq!(result.record.progress.decided_through, 0);
        last = Some(c.supervisor.clone());
        f.close_review(&prepared);
    }
    let (completed, mut c) = f.review(true, true, Some(ObservedOutcome::Succeeded));
    c.evidence_sequences = vec![1];
    c.kind = SupervisorDecisionKind::NoChange;
    c.instructions.clear();
    let result = f
        .instruction_service()
        .record_decision(&f.session, &c)
        .unwrap();
    assert_eq!(result.record.progress.decided_through, 64);
    assert!(result.record.progress.has_more);
    f.close_review(&completed);
    let (queue, input) = f.fresh_review_request();
    let binding = input.binding.clone();
    crate::team_context::fixture_fail_next_after_seal();
    assert!(f
        .instruction_service()
        .compile_pending_review(&f.session, &queue, input, &context_options(), &[76])
        .is_err());
    let seal = TeamContextService::new(&f.store)
        .supervisor_snapshot(queue.run_id, queue.action_id)
        .unwrap()
        .unwrap();
    assert!(ContextDeliveryService::new(&f.store)
        .supervisor_snapshot(queue.run_id, queue.action_id)
        .unwrap()
        .is_none());
    let before = ExecutionAuthority::new(&f.store).snapshot().unwrap();
    let next = f
        .instruction_service()
        .reconcile_progress(&f.session, &last.unwrap(), result.record.progress.revision)
        .unwrap();
    let head = f
        .store
        .authenticated_latest_projection(&head_key(&c.supervisor).unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(
        head.ownership,
        codeswitch_storage::InventoryOwnership::project(f.project.to_string())
    );
    let prefix = f
        .store
        .load_command_evidence(&head_key(&c.supervisor).unwrap(), &head.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(prefix.events.len(), 1);
    assert_eq!(
        f.store.event_ownership(prefix.events[0].sequence).unwrap(),
        Some(head.ownership)
    );
    assert_eq!(next.decided_through, 75);
    assert!(!next.has_more);
    assert_eq!(
        before,
        ExecutionAuthority::new(&f.store).snapshot().unwrap()
    );
    assert_eq!(
        f.instruction_service()
            .reconcile_progress(&f.session, &c.supervisor, result.record.progress.revision)
            .unwrap(),
        next
    );
    let queued = f
        .instruction_service()
        .compile_pending_review(
            &f.session,
            &queue,
            f.context_input(binding, None),
            &context_options(),
            &[76],
        )
        .unwrap();
    assert_eq!(
        queued.record.package.provider_input,
        seal.package.provider_input
    );
    assert_eq!(
        before,
        ExecutionAuthority::new(&f.store).snapshot().unwrap()
    );
}

#[test]
fn accepted_failed_review_is_explicitly_reselected_after_delivery_and_decided_once() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let (failed, c) = f.review(true, true, Some(ObservedOutcome::Failed));
    let original = TeamContextService::new(&f.store)
        .supervisor_snapshot(c.source.run_id, c.source.action_id)
        .unwrap()
        .unwrap();
    let progress = TeamContextService::new(&f.store)
        .reconcile_delivery(&f.session, c.source.run_id, c.source.action_id)
        .unwrap()
        .unwrap();
    assert_eq!(progress.included_through, 1);
    assert_eq!(progress.provider_accepted_through, 1);
    assert!(f
        .instruction_service()
        .record_decision(&f.session, &c)
        .is_err());
    assert_eq!(
        f.instruction_service()
            .progress(&c.supervisor)
            .unwrap()
            .decided_through,
        0
    );
    f.close_review(&failed);
    // Selecting an already-included entry must not hide a different pending entry
    // from the snapshot's delivery backlog coverage.
    f.add_evidence(1);
    let (fresh, next) =
        f.review_selection(true, true, Some(ObservedOutcome::Succeeded), Some(&[1]));
    assert_ne!(fresh.subject.run_id(), failed.subject.run_id());
    assert_ne!(fresh.subject.action_id(), failed.subject.action_id());
    let retried = TeamContextService::new(&f.store)
        .supervisor_snapshot(next.source.run_id, next.source.action_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        retried.entries[0].update.source,
        original.entries[0].update.source
    );
    assert_eq!(retried.next_selection_after, original.next_selection_after);
    assert_eq!(retried.queued_through, 2);
    assert_eq!(retried.pending_after_snapshot, 1);
    assert_eq!(
        retried.pending_decision_selection.unwrap().sequences,
        vec![1]
    );
    let result = f
        .instruction_service()
        .record_decision(&f.session, &next)
        .unwrap();
    assert_eq!(result.record.progress.decided_through, 1);
    assert!(
        f.instruction_service()
            .record_decision(&f.session, &next)
            .unwrap()
            .duplicate
    );
    f.close_review(&fresh);
    // An already-decided source cannot enter another new selected review.
    let plan = f.approved();
    let run = Uuid::new_v4();
    let action = Uuid::new_v4();
    let runner = Uuid::new_v4();
    let state = f.execution(ExecutionOperation::RegisterSupervisor {
        run_id: run,
        bindings: SupervisorRunBindings {
            project_id: f.project,
            conversation_id: f.conversation,
            supervisor_id: f.supervisor,
            team_id: f.team,
            supervisor_generation: plan.supervisor_generation,
            phase: SupervisorRunPhase::Review {
                approved_plan_revision: plan.approved.as_ref().unwrap().revision,
            },
            connection: f.connection.clone(),
            policy_revision: f.policy_revision(),
            runner_instance: runner,
        },
    });
    let generation = state.supervisor_runs[&run].generation;
    f.execution(ExecutionOperation::PrepareSupervisorAction {
        run_id: run,
        generation,
        action_id: action,
        kind: ActionKind::ModelAttempt,
    });
    let queue = QueueSupervisorContextCommand {
        command_id: id(),
        expected_revision: 0,
        run_id: run,
        action_id: action,
        run_generation: generation,
        phase: state.supervisor_runs[&run].bindings.phase.clone(),
        acknowledgment_capability: AcknowledgmentCapability::Unavailable,
    };
    assert!(f
        .instruction_service()
        .compile_pending_review(
            &f.session,
            &queue,
            f.context_input(f.context_binding(&plan, f.supervisor), None),
            &context_options(),
            &[1]
        )
        .is_err());
    assert!(TeamContextService::new(&f.store)
        .supervisor_snapshot(run, action)
        .unwrap()
        .is_none());
}

fn assert_decision_owned(store: &Store, record: &SupervisorDecisionRecord) {
    let primary = decision_key(record.decision_id);
    let owner =
        codeswitch_storage::InventoryOwnership::project(record.supervisor.project_id.to_string());
    let original = store
        .authenticated_command_projection(&primary, &record.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(original.ownership, owner);
    assert_eq!(original.projection, value(record).unwrap());
    let mut companions = vec![
        head_key(&record.supervisor).unwrap(),
        source_key(&record.source),
    ];
    companions.extend(
        record
            .evidence
            .iter()
            .map(|e| fact_key(&record.supervisor, e.sequence).unwrap()),
    );
    for instruction in &record.instructions {
        companions.extend([
            instruction_key(instruction.instruction_id),
            instruction_position_key(&instruction.target, instruction.sequence).unwrap(),
            instruction_head_key(&instruction.target).unwrap(),
        ]);
    }
    let gate = store.dispatch_guard().unwrap();
    for companion in companions {
        let proof = store
            .authenticated_projection_from_original_primary(
                &gate,
                &primary,
                &record.command_id,
                &companion,
            )
            .unwrap();
        assert_eq!(proof.ownership(), &owner);
        assert_eq!(proof.original().projection, original.projection);
        assert_eq!(proof.original().result, original.result);
        assert_eq!(proof.original().ownership, original.ownership);
    }
    let evidence = store
        .load_command_evidence(&primary, &record.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(evidence.events.len(), record.instructions.len() + 1);
    for event in evidence.events {
        assert_eq!(
            store.event_ownership(event.sequence).unwrap(),
            Some(owner.clone())
        );
    }
}
fn inspect_current_decision_sources(store: &Store) {
    let gate = store.dispatch_guard().unwrap();
    for selection in [
        codeswitch_storage::NativeNamespaceSelection::ProviderConnections,
        codeswitch_storage::NativeNamespaceSelection::Admission,
    ] {
        let mut original = store
            .prepare_native_namespace_current_with_dispatch(&gate, selection)
            .unwrap()
            .unwrap();
        for _ in 0..1000 {
            if original.progress().complete {
                break;
            }
            store
                .advance_native_namespace_current_with_dispatch(&gate, &mut original)
                .unwrap();
        }
        assert!(original.progress().complete);
    }
}
