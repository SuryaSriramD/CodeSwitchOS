//! Trusted preparation of one approved assignment's first native worker turn.
//! No qualification, spending acknowledgment or provider process is created here.
use crate::{
    admission::{self, AdmissionRole, AdmissionService, AdmissionSubject, AdmitRequest},
    connections::{self, ConnectionStatus},
    context::{
        ContextAuthority, ContextBinding, ContextInput, ContextOptions, ContextParticipant,
        ContextPhase,
    },
    context_delivery::{
        AcknowledgmentCapability, ContextDeliveryService, ContextDeliveryState, QueueContextCommand,
    },
    execution::{
        ActionKind, CoreSession, ExecutionAuthority, ExecutionCommand, ExecutionOperation,
        RunBindings, SupervisorBinding,
    },
    managed_workspace::ManagedWorkspaceExecution,
    native_worker::{PreparedNativeWorkerTurn, WorkerLaunchConfiguration},
    plans::{self, ApprovedAssignment, PlanRegistry, TeamPlanSnapshot},
    service::CoordinatorService,
    team_context::TeamContextService,
    workspace_jobs::WorkspacePreparationView,
    workspace_lifecycle::WorkspaceLifecycleService,
    Error, Result,
};
use codeswitch_providers::{ConnectionAuthMode, InferenceMode, ProviderKind};
use codeswitch_storage::{CommitInventory, NewEvent, ProjectionGuard, ProjectionUpdate};
use codeswitch_workspace::VolumeOperationOptions;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    sync::{atomic::AtomicBool, Arc},
};
use uuid::Uuid;

/// Renderer intent only; provider configuration and authority are never accepted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrepareAssignmentWorkerRequest {
    pub command_id: String,
    pub job_id: Uuid,
    pub expected_job_revision: u64,
}

/// Supplied exclusively by independently qualified trusted configuration code.
/// The producer does not enroll these facts or infer them from installed software.
#[derive(Clone)]
pub struct TrustedWorkerConfiguration {
    pub profile_id: Uuid,
    pub launch: WorkerLaunchConfiguration,
    pub acknowledgment_capability: AcknowledgmentCapability,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AssignmentWorkerView {
    pub job_id: Uuid,
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub team_id: Uuid,
    pub assignment_id: Uuid,
    pub assignment_generation: u64,
    pub assignment_title: String,
    pub assignment_scope: Vec<String>,
    pub approved_plan_revision: u64,
    pub approved_plan_hash: String,
    pub workspace_id: Uuid,
    pub profile_id: Uuid,
    pub provider: ProviderKind,
    pub run_id: Uuid,
    pub action_id: Uuid,
    pub dispatch_id: Uuid,
    pub runner_instance: Uuid,
    pub client_message_id: Uuid,
    pub writer_generation: u64,
    pub context_hash: String,
    pub execution_available: bool,
}

/// A prepared request, not an inference permit. Only this producer constructs it.
pub struct PreparedAssignmentWorker {
    command: PrepareAssignmentWorkerRequest,
    configuration_digest: String,
    request: AdmitRequest,
    view: AssignmentWorkerView,
}
impl PreparedAssignmentWorker {
    pub fn request(&self) -> &AdmitRequest {
        &self.request
    }
    pub fn view(&self) -> &AssignmentWorkerView {
        &self.view
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Record {
    pub(crate) revision: u64,
    pub(crate) command: PrepareAssignmentWorkerRequest,
    pub(crate) configuration_digest: String,
    pub(crate) core_instance: Uuid,
    pub(crate) core_generation: u64,
    pub(crate) view: AssignmentWorkerView,
    pub(crate) root: std::path::PathBuf,
    pub(crate) bindings: RunBindings,
    pub(crate) reserve_revision: u64,
    pub(crate) action_revision: u64,
    pub(crate) admission_revision: u64,
    pub(crate) acknowledgment_capability: AcknowledgmentCapability,
}

impl Record {
    fn reserve(&self) -> ExecutionCommand {
        ExecutionCommand {
            command_id: child(self.command.job_id, "reserve"),
            expected_revision: self.reserve_revision,
            operation: ExecutionOperation::ReserveWriter {
                run_id: self.view.run_id,
                root: self.root.clone(),
                bindings: self.bindings.clone(),
            },
        }
    }
    fn action(&self) -> ExecutionCommand {
        ExecutionCommand {
            command_id: child(self.command.job_id, "action"),
            expected_revision: self.action_revision,
            operation: ExecutionOperation::PrepareAction {
                run_id: self.view.run_id,
                writer_generation: self.view.writer_generation,
                action_id: self.view.action_id,
                kind: ActionKind::ModelAttempt,
            },
        }
    }
    fn context_command(&self) -> QueueContextCommand {
        QueueContextCommand {
            command_id: child(self.command.job_id, "context"),
            expected_revision: 0,
            run_id: self.view.run_id,
            action_id: self.view.action_id,
            writer_generation: self.view.writer_generation,
            acknowledgment_capability: self.acknowledgment_capability,
        }
    }
    fn admit_request(&self) -> AdmitRequest {
        AdmitRequest {
            command_id: child(self.command.job_id, "admission"),
            expected_revision: self.admission_revision,
            subject: AdmissionSubject::Worker {
                run_id: self.view.run_id,
                action_id: self.view.action_id,
                generation: self.view.writer_generation,
            },
            profile_id: self.view.profile_id,
            dispatch_id: self.view.dispatch_id,
            mode: InferenceMode::DirectedTurn,
            acknowledgment_id: None,
        }
    }
}

struct Validated {
    job: WorkspacePreparationView,
    team: TeamPlanSnapshot,
    assignment: ApprovedAssignment,
    connection: crate::execution::ConnectionBinding,
    policy_revision: u64,
    admission_revision: u64,
    execution_revision: u64,
    writer_generation: u64,
    guards: Vec<ProjectionGuard>,
    dependency_pins: Vec<crate::context::ContextPin>,
}

impl CoordinatorService {
    /// Must run inside the existing live workspace owner's scope. An interrupted
    /// request cannot allocate a replacement run or replay setup. The original
    /// same-core owner may settle a sealed, still-unclaimed context transaction.
    pub fn prepare_assignment_worker(
        &self,
        session: &CoreSession,
        request: &PrepareAssignmentWorkerRequest,
        workspace: &ManagedWorkspaceExecution<'_>,
        configuration: &TrustedWorkerConfiguration,
        options: &VolumeOperationOptions,
    ) -> Result<PreparedAssignmentWorker> {
        validate_request(request)?;
        if let Some(previous) = self
            .store
            .load_projection(&command_key(&request.command_id))
            .map_err(persist)?
        {
            if previous.revision != 1 || previous.value != value(request)? {
                return Err(denied(
                    "Worker preparation command was used for another request",
                ));
            }
            if self.worker_request_record(request.job_id)?.is_none() {
                return Err(integrity());
            }
        }
        let _owner = self
            .store
            .workspace_lifecycle_guard(&owner_id(request.job_id).to_string())
            .map_err(persist)?;
        let validated =
            self.validate_worker_request(session, request, workspace, configuration, options)?;
        let configuration_digest = config_digest(configuration)?;
        if let Some(record) = self.worker_request_record(request.job_id)? {
            if value(&record.command)? != value(request)?
                || record.configuration_digest != configuration_digest
                || record.core_instance != session.instance()
                || record.core_generation != session.generation()
                || !matches!(record.revision, 1 | 2)
            {
                return Err(denied("This workspace already has a worker preparation; reconcile its original request"));
            }
            if record.revision == 1 {
                return self
                    .resume_sealed_worker_request(session, workspace, validated, record, options);
            }
            return self.finish_worker_request(session, workspace, record, options);
        }
        let generation = validated
            .writer_generation
            .checked_add(1)
            .ok_or_else(integrity)?;
        let run_id = Uuid::new_v4();
        let action_id = Uuid::new_v4();
        let runner_instance = Uuid::new_v4();
        let dispatch_id = Uuid::new_v4();
        let approved = validated.team.approved.as_ref().ok_or_else(integrity)?;
        let bindings = RunBindings {
            assignment_id: validated.assignment.id,
            assignment_generation: validated.assignment.generation,
            connection: validated.connection.clone(),
            supervisor: Some(SupervisorBinding {
                team_id: validated.team.team_id,
                generation: validated.team.supervisor_generation,
                approved_plan_revision: approved.revision,
            }),
            policy_revision: validated.policy_revision,
            runner_instance,
        };
        let mut record = Record {
            revision: 1,
            command: request.clone(),
            configuration_digest,
            core_instance: session.instance(),
            core_generation: session.generation(),
            view: AssignmentWorkerView {
                job_id: request.job_id,
                project_id: validated.job.project_id,
                conversation_id: validated.team.conversation_id,
                team_id: validated.team.team_id,
                assignment_id: validated.assignment.id,
                assignment_generation: validated.assignment.generation,
                assignment_title: validated.assignment.title.clone(),
                assignment_scope: validated.assignment.scope.clone(),
                approved_plan_revision: approved.revision,
                approved_plan_hash: approved.content_hash.clone(),
                workspace_id: workspace.binding().workspace_id,
                profile_id: configuration.profile_id,
                provider: validated.assignment.provider,
                run_id,
                action_id,
                dispatch_id,
                runner_instance,
                client_message_id: Uuid::new_v4(),
                writer_generation: generation,
                context_hash: String::new(),
                execution_available: false,
            },
            root: workspace.root().into(),
            bindings,
            reserve_revision: validated.execution_revision,
            action_revision: validated
                .execution_revision
                .checked_add(1)
                .ok_or_else(integrity)?,
            admission_revision: validated.admission_revision,
            acknowledgment_capability: configuration.acknowledgment_capability,
        };
        let mut guards = validated.guards.clone();
        guards.push(ProjectionGuard {
            key: crate::execution::KEY.into(),
            expected_revision: validated.execution_revision,
        });
        self.commit_worker_request(&record, "intent", &guards)?;
        // Fixed child commands/revisions were durably recorded before any grant.
        // An error after this point never starts a replacement preparation.
        let authority = ExecutionAuthority::new(&self.store);
        #[cfg(test)]
        run_test_hook("before-reserve");
        authority.execute_with_guards(session, &record.reserve(), &validated.guards)?;
        #[cfg(test)]
        run_test_hook("after-reserve");
        authority.execute_with_guards(session, &record.action(), &validated.guards)?;
        let input = context_input(&validated, &record);
        let queued = TeamContextService::new(&self.store).compile_and_queue(
            session,
            &record.context_command(),
            input,
            &ContextOptions {
                max_bytes: 64 * 1024,
                excluded_event_ids: BTreeSet::new(),
            },
        )?;
        record.view.context_hash = queued.record.package.manifest.content_hash;
        record.revision = 2;
        let mut guards = validated.guards;
        guards.push(ProjectionGuard {
            key: crate::execution::KEY.into(),
            expected_revision: validated
                .execution_revision
                .checked_add(2)
                .ok_or_else(integrity)?,
        });
        guards.push(ProjectionGuard {
            key: crate::context_delivery::key(run_id, action_id),
            expected_revision: 1,
        });
        self.commit_worker_request(&record, "ready", &guards)?;
        self.finish_worker_request(session, workspace, record, options)
    }

    /// Only this original live scope can proceed to zero-inference initialization.
    /// Actual input still requires the separate exact-frame User confirmation.
    pub fn prepare_assignment_native_turn<'store, 'workspace, 'session>(
        &'store self,
        session: &'session CoreSession,
        workspace: &'workspace ManagedWorkspaceExecution<'_>,
        prepared: &PreparedAssignmentWorker,
        configuration: &TrustedWorkerConfiguration,
        options: VolumeOperationOptions,
        cancellation: Arc<AtomicBool>,
    ) -> Result<PreparedNativeWorkerTurn<'store, 'workspace, 'session>> {
        self.validate_worker_request(
            session,
            &prepared.command,
            workspace,
            configuration,
            &options,
        )?;
        let record = self
            .worker_request_record(prepared.command.job_id)?
            .ok_or_else(integrity)?;
        if record.revision != 2
            || config_digest(configuration)? != prepared.configuration_digest
            || record.configuration_digest != prepared.configuration_digest
            || value(&record.view)? != value(&prepared.view)?
            || value(&record.admit_request())? != value(&prepared.request)?
            || record.core_instance != session.instance()
            || record.core_generation != session.generation()
        {
            return Err(denied("Prepared worker identity or configuration changed"));
        }
        // Authenticate the original shared package again before even the
        // transport-only setup. A retained renderer request is not evidence.
        self.finish_worker_request(session, workspace, record.clone(), &options)?;
        let mut launch = configuration.launch.clone();
        launch.client_message_id = record.view.client_message_id;
        PreparedNativeWorkerTurn::prepare_with_admission(
            AdmissionService::with_runtime_policy_trust(&self.store, self.runtime_policy_trust),
            session,
            workspace,
            prepared.request.clone(),
            launch,
            options,
            cancellation,
        )
    }

    fn validate_worker_request(
        &self,
        session: &CoreSession,
        request: &PrepareAssignmentWorkerRequest,
        workspace: &ManagedWorkspaceExecution<'_>,
        configuration: &TrustedWorkerConfiguration,
        options: &VolumeOperationOptions,
    ) -> Result<Validated> {
        let jobs = self.assignment_workspaces();
        jobs.validate_owner(session, request.job_id)?;
        let job = jobs.get(session, request.job_id)?;
        if job.revision != request.expected_job_revision {
            return Err(denied("Workspace preparation revision changed"));
        }
        let (selection, mut guards) = self.selected_plan(&job.request.selection)?;
        let team = PlanRegistry::new(&self.store)
            .snapshot(job.team_id)?
            .ok_or_else(integrity)?;
        let approved = team.approved.as_ref().ok_or_else(integrity)?;
        let assignment = approved
            .assignments
            .iter()
            .find(|a| a.id == job.request.assignment_id)
            .cloned()
            .ok_or_else(integrity)?;
        if selection.conversation_id != team.conversation_id
            || workspace.binding().workspace_id != job.workspace_id
            || workspace.binding().project_id != job.project_id.to_string()
            || workspace.volume_id() != job.volume_id
            || !workspace.belongs_to_store(&self.store)
        {
            return Err(denied(
                "Held workspace differs from the exact approved preparation",
            ));
        }
        let lifecycle = WorkspaceLifecycleService::new(&self.store).snapshot()?;
        let allocation = lifecycle
            .allocations
            .get(&job.workspace_id)
            .ok_or_else(integrity)?;
        if allocation.binding != *workspace.binding()
            || allocation.capture_id != job.capture_id
            || allocation.volume_id != job.volume_id
            || allocation.volume_uuid != workspace.volume_uuid()
            || allocation.capture_digest != workspace.capture_digest()
            || allocation.snapshot_id != workspace.snapshot_id()
            || allocation.volume_scope.canonical_path != workspace.volume_root()
        {
            return Err(integrity());
        }
        let repository_input = crate::worker_repository_input::require_assignment(
            &self.store,
            allocation,
            Some(&job),
            &assignment,
        )?;
        guards.extend(repository_input.require_current(&self.store)?);
        let dependency_pins = dependency_context_pins(repository_input.consumption.as_ref())?;
        workspace.verify_scope(
            &self.store,
            workspace.binding(),
            &allocation.workspace_scope,
            options,
        )?;
        allocation.volume_scope.verify()?;
        let admission = AdmissionService::new(&self.store).snapshot()?;
        let profile = admission
            .profiles
            .get(&configuration.profile_id)
            .ok_or_else(|| denied("No independently enrolled execution profile is available"))?;
        let launch = &configuration.launch;
        if profile.revoked
            || profile.expires_at_ms <= now()
            || profile.role != AdmissionRole::Worker
            || profile.connection.provider != assignment.provider
            || assignment.provider != ProviderKind::Codex
            || launch.profile.digest() != profile.profile_hash
            || launch.profile.cwd() != workspace.root()
            || profile.working_directory != allocation.workspace_scope
            || launch.profile.configuration_digest() != profile.connection.configuration_digest
            || launch.profile.runtime_version() != profile.connection.runtime_version
            || profile.launch_command_digest.as_deref()
                != Some(admission::launch_command_digest(&launch.command, &launch.policy)?.as_str())
            || !launch.helper_path.is_absolute()
            || launch.handshake_timeout.is_zero()
            || launch.handshake_timeout > std::time::Duration::from_secs(30)
            || launch.app_version.is_empty()
            || launch.app_version.len() > 256
        {
            return Err(denied(
                "The supplied configuration is not this workspace's enrolled native profile",
            ));
        }
        let policy = admission
            .policies
            .get(&job.project_id)
            .ok_or_else(|| denied("Project spending policy is missing"))?;
        if !policy.allowed_profiles.contains(&configuration.profile_id)
            || !admission
                .account_limits
                .contains_key(&profile.connection.id)
        {
            return Err(denied(
                "The profile and account require explicit admission policy",
            ));
        }
        admission::check_capacity(&admission, policy, &profile.connection)?;
        let connection = profile.connection.clone();
        let registry = connections::load_registry(&self.store)?;
        if !registry.connections.iter().any(|c| {
            c.id == connection.id.to_string()
                && c.generation == connection.generation
                && c.provider == connection.provider
                && c.account_fingerprint == connection.account_fingerprint
                && c.version == connection.runtime_version
                && c.status == ConnectionStatus::Connected
                && c.auth_mode == ConnectionAuthMode::Subscription
        }) {
            return Err(denied(
                "The current subscription account differs from the enrolled profile",
            ));
        }
        let execution = ExecutionAuthority::new(&self.store).snapshot()?;
        if execution.core_instance != Some(session.instance())
            || execution.core_generation != session.generation()
        {
            return Err(denied("Worker preparation core was superseded"));
        }
        guards.extend(workspace.projection_guards());
        let capture = crate::capture_archive::CaptureArchiveService::new(&self.store)
            .record(job.capture_id)?
            .ok_or_else(integrity)?;
        if capture.project_id != job.project_id
            || capture.snapshot_id != job.snapshot_id
            || capture.capture_digest != job.capture_digest
        {
            return Err(integrity());
        }
        guards.push(ProjectionGuard {
            key: format!("workspace.capture.v1.{}", job.capture_id),
            expected_revision: capture.revision,
        });
        guards.extend([
            ProjectionGuard {
                key: plans::projection_key(team.team_id),
                expected_revision: team.revision,
            },
            ProjectionGuard {
                key: format!("workspace.preparation.v1.{}", job.job_id),
                expected_revision: job.revision,
            },
            ProjectionGuard {
                key: admission::KEY.into(),
                expected_revision: admission.revision,
            },
            ProjectionGuard {
                key: connections::KEY.into(),
                expected_revision: registry.revision,
            },
        ]);
        let guards = crate::worker_repository_input::unique_guards(guards)?;
        Ok(Validated {
            dependency_pins,
            job,
            team,
            assignment,
            connection,
            policy_revision: policy.revision,
            admission_revision: admission.revision,
            execution_revision: execution.revision,
            writer_generation: execution.last_writer_generation,
            guards,
        })
    }

    fn resume_sealed_worker_request(
        &self,
        session: &CoreSession,
        workspace: &ManagedWorkspaceExecution<'_>,
        validated: Validated,
        mut record: Record,
        options: &VolumeOperationOptions,
    ) -> Result<PreparedAssignmentWorker> {
        let context = TeamContextService::new(&self.store);
        let sealed = context
            .snapshot(record.view.run_id, record.view.action_id)?
            .ok_or_else(|| denied("Incomplete worker preparation requires reconciliation"))?;
        let execution = ExecutionAuthority::new(&self.store).snapshot()?;
        let run = execution
            .runs
            .get(&record.view.run_id)
            .ok_or_else(integrity)?;
        let action = run
            .actions
            .get(&record.view.action_id)
            .ok_or_else(integrity)?;
        if sealed.core_instance != session.instance()
            || sealed.core_generation != session.generation()
            || sealed.team_revision != validated.team.revision
            || sealed.recipient.approved_plan_hash != record.view.approved_plan_hash
            || record.admission_revision != validated.admission_revision
            || record.bindings.policy_revision != validated.policy_revision
            || record.root != workspace.root()
            || value(&run.bindings)? != value(&record.bindings)?
            || value(&validated.connection)? != value(&record.bindings.connection)?
            || run.lease.generation != record.view.writer_generation
            || run.lease.admitted_core_generation != session.generation()
            || run.lease.state != crate::execution::LeaseState::Held
            || action.kind != ActionKind::ModelAttempt
            || action.state != crate::execution::ExecutionActionState::Prepared
            || action.dispatch_id.is_some()
            || crate::native_worker::setup_snapshot(
                &self.store,
                record.view.run_id,
                record.view.action_id,
            )?
            .is_some()
        {
            return Err(denied(
                "The sealed worker request no longer has its original preparation authority",
            ));
        }
        // Only settle the existing immutable package. Writer/action creation and
        // native initialization are deliberately absent from this retry path.
        let queued = context.compile_and_queue(
            session,
            &record.context_command(),
            context_input(&validated, &record),
            &ContextOptions {
                max_bytes: 64 * 1024,
                excluded_event_ids: BTreeSet::new(),
            },
        )?;
        record.view.context_hash = queued.record.package.manifest.content_hash;
        record.revision = 2;
        let mut guards = validated.guards;
        guards.push(ProjectionGuard {
            key: crate::execution::KEY.into(),
            expected_revision: execution.revision,
        });
        guards.push(ProjectionGuard {
            key: crate::context_delivery::key(record.view.run_id, record.view.action_id),
            expected_revision: 1,
        });
        self.commit_worker_request(&record, "ready", &guards)?;
        self.finish_worker_request(session, workspace, record, options)
    }

    fn finish_worker_request(
        &self,
        session: &CoreSession,
        workspace: &ManagedWorkspaceExecution<'_>,
        record: Record,
        options: &VolumeOperationOptions,
    ) -> Result<PreparedAssignmentWorker> {
        let admission =
            AdmissionService::with_runtime_policy_trust(&self.store, self.runtime_policy_trust)
                .managed_worker(workspace.reborrow(), options.clone())?;
        let input = admission.prepare_turn(session, &record.admit_request())?;
        let context = ContextDeliveryService::new(&self.store)
            .snapshot(record.view.run_id, record.view.action_id)?
            .ok_or_else(integrity)?;
        let shared = TeamContextService::new(&self.store)
            .snapshot(record.view.run_id, record.view.action_id)?
            .ok_or_else(|| denied("Original shared context evidence is unavailable"))?;
        if context.recovery_required
            || context.record.state != ContextDeliveryState::Queued
            || context.record.package.manifest.content_hash != record.view.context_hash
            || context.record.package.provider_input != input.input
            || shared.core_instance != session.instance()
            || shared.core_generation != session.generation()
            || shared.recipient.assignment_id != Some(record.view.assignment_id)
            || shared.recipient.generation != record.view.assignment_generation
            || shared.recipient.approved_plan_hash != record.view.approved_plan_hash
            || value(&shared.package)? != value(&context.record.package)?
        {
            return Err(denied("Original worker context is no longer eligible"));
        }
        let request = record.admit_request();
        Ok(PreparedAssignmentWorker {
            command: record.command,
            configuration_digest: record.configuration_digest,
            request,
            view: record.view,
        })
    }

    fn commit_worker_request(
        &self,
        record: &Record,
        stage: &str,
        guards: &[ProjectionGuard],
    ) -> Result<()> {
        let stored_value = value(record)?;
        let command = child(record.command.job_id, stage);
        let updates = if stage == "intent" {
            vec![ProjectionUpdate {
                key: command_key(&record.command.command_id),
                expected_revision: 0,
                value: value(&record.command)?,
            }]
        } else {
            vec![]
        };
        let mut inventory = CommitInventory::project(&record.view.project_id.to_string(), 1);
        inventory.companions = updates
            .iter()
            .map(|update| (update.key.clone(), inventory.primary.clone()))
            .collect();
        let result = self.store.commit_with_inventory(
            &key(record.command.job_id),
            record.revision - 1,
            &command,
            &stored_value,
            &[NewEvent::new(
                record.view.project_id.to_string(),
                "assignmentWorkerPrepared",
                stored_value.clone(),
            )],
            &updates,
            guards,
            &inventory,
        );
        if let Err(error) = result {
            if self
                .store
                .load_command_projection(&key(record.command.job_id), &command)
                .map_err(persist)?
                .as_ref()
                != Some(&stored_value)
            {
                return Err(persist(error));
            }
        }
        Ok(())
    }

    fn worker_request_record(&self, job_id: Uuid) -> Result<Option<Record>> {
        history_record(&self.store, job_id)
    }
}

pub(crate) fn history_record(
    store: &codeswitch_storage::Store,
    job_id: Uuid,
) -> Result<Option<Record>> {
    let Some(saved) = store
        .load_projection(&key(job_id))
        .map_err(history_read_error)?
    else {
        return Ok(None);
    };
    let record: Record =
        serde_json::from_value(saved.value.clone()).map_err(|_| history_invalid())?;
    if record.revision != saved.revision
        || !matches!(record.revision, 1 | 2)
        || record.command.job_id != job_id
        || record.view.job_id != job_id
        || record.view.execution_available
    {
        return Err(history_invalid());
    }
    let mut intent = record.clone();
    intent.revision = 1;
    intent.view.context_hash.clear();
    for (expected, stage) in [
        (&intent, "intent"),
        (
            &record,
            if record.revision == 1 {
                "intent"
            } else {
                "ready"
            },
        ),
    ] {
        let evidence = store
            .load_command_evidence(&key(job_id), &child(job_id, stage))
            .map_err(history_read_error)?
            .ok_or_else(history_invalid)?;
        if evidence.projection != value(expected)?
            || evidence.result.revision != expected.revision
            || evidence.events.len() != 1
            || evidence.events[0].kind != "assignmentWorkerPrepared"
            || evidence.events[0].project_id != record.view.project_id.to_string()
            || evidence.events[0].payload != value(expected)?
        {
            return Err(history_invalid());
        }
    }
    Ok(Some(record))
}

fn context_input(validated: &Validated, record: &Record) -> ContextInput {
    let team = &validated.team;
    let assignment = &validated.assignment;
    let approved = team.approved.as_ref().expect("validated approval");
    let mut roster = vec![ContextParticipant {
        agent_id: team.supervisor_id.to_string(),
        parent_agent_id: None,
        assignment_id: None,
        generation: team.supervisor_generation,
        status: "plan approved; runtime activity not included".into(),
        declared_task: team.objective.clone(),
        last_received_watermark: 0,
        observation_coverage: "No native activity included".into(),
    }];
    roster.extend(approved.assignments.iter().map(|a| ContextParticipant {
        agent_id: a.worker_id.to_string(),
        parent_agent_id: Some(team.supervisor_id.to_string()),
        assignment_id: Some(a.id.to_string()),
        generation: a.generation,
        status: "assigned; runtime activity not included".into(),
        declared_task: a.title.clone(),
        last_received_watermark: 0,
        observation_coverage: "No native activity included".into(),
    }));
    ContextInput {
        binding: ContextBinding { phase: ContextPhase::ApprovedExecution, project_id: team.project_id.to_string(),
            conversation_id: team.conversation_id.to_string(), team_id: team.team_id.to_string(), recipient_id: assignment.worker_id.to_string(),
            assignment_id: Some(assignment.id.to_string()), assignment_generation: Some(assignment.generation),
            supervisor_generation: team.supervisor_generation, account_binding_id: Some(validated.connection.id.to_string()),
            account_generation: Some(validated.connection.generation), workspace_id: Some(record.view.workspace_id.to_string()),
            workspace_generation: Some(record.view.writer_generation), policy_revision: validated.policy_revision,
            approved_plan_revision: approved.revision, source_revision: team.revision, evidence_watermark: 0, simulation: false },
        authority: ContextAuthority { objective: team.objective.clone(), scope: assignment.scope.clone(),
            constraints: vec![format!("Deliverables: {}", assignment.deliverables.join("; "))],
            denials: vec!["The approved assignment does not authorize scope expansion or approval on the user's behalf.".into()],
            skill_pins: vec![], artifact_pins: validated.dependency_pins.clone(), assignments: approved.assignments.iter().map(|a| crate::Assignment {
                id: a.id.to_string(), title: a.title.clone(), scope: a.scope.clone(), acceptance_checks: a.acceptance_checks.clone(),
                depends_on: a.depends_on.iter().map(Uuid::to_string).collect(), worker_id: a.worker_id.to_string() }).collect() },
        roster, authorized_conversation_ids: BTreeSet::from([team.conversation_id.to_string()]),
        authorized_event_ids: BTreeSet::new(), evidence: vec![],
    }
}
fn config_digest(configuration: &TrustedWorkerConfiguration) -> Result<String> {
    let launch = &configuration.launch;
    // The client message identity is generated by the durable request, not its registry entry.
    Ok(format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&(
                configuration.profile_id,
                &launch.helper_path,
                &launch.command,
                &launch.policy,
                &launch.profile,
                &launch.app_version,
                launch.handshake_timeout.as_millis(),
                configuration.acknowledgment_capability
            ))
            .map_err(persist)?
        )
    ))
}
fn validate_request(request: &PrepareAssignmentWorkerRequest) -> Result<()> {
    if request.job_id.is_nil()
        || request.expected_job_revision == 0
        || request.command_id.is_empty()
        || request.command_id.len() > 128
        || !request
            .command_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
    {
        return Err(Error::InvalidInput(
            "Bounded worker preparation identifiers are required".into(),
        ));
    }
    Ok(())
}
fn key(job: Uuid) -> String {
    format!("worker.request.v1.{job}")
}
fn owner_id(job: Uuid) -> Uuid {
    let digest = Sha256::digest(format!("codeswitch/worker-request-owner/v1/{job}").as_bytes());
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest[..16]);
    Uuid::from_bytes(bytes)
}
fn child(job: Uuid, stage: &str) -> String {
    format!("worker-request-{job}-{stage}")
}
fn command_key(command: &str) -> String {
    format!(
        "worker.request.command.v1.{:x}",
        Sha256::digest(command.as_bytes())
    )
}
fn value(value: &impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(persist)
}
fn now() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}
fn denied(message: &str) -> Error {
    Error::Permission(message.into())
}
fn integrity() -> Error {
    Error::Persistence("Worker preparation evidence is inconsistent".into())
}
fn persist(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}

#[cfg(test)]
type TestHook = (&'static str, Box<dyn FnOnce()>);
#[cfg(test)]
thread_local! { static TEST_HOOK: std::cell::RefCell<Option<TestHook>> = const { std::cell::RefCell::new(None) }; }
#[cfg(test)]
fn run_test_hook(stage: &str) {
    let hook = TEST_HOOK.with(|slot| {
        if slot
            .borrow()
            .as_ref()
            .is_some_and(|(expected, _)| *expected == stage)
        {
            slot.borrow_mut().take()
        } else {
            None
        }
    });
    if let Some((_, work)) = hook {
        work();
    }
}

#[cfg(test)]
#[path = "worker_request_tests.rs"]
pub(crate) mod tests;

fn history_invalid() -> Error {
    Error::InvalidState("Worker request historical evidence is inconsistent".into())
}
fn history_read_error(error: codeswitch_storage::Error) -> Error {
    match error {
        codeswitch_storage::Error::IntegrityFailed
        | codeswitch_storage::Error::Json(_)
        | codeswitch_storage::Error::IdempotencyConflict => history_invalid(),
        other => persist(other),
    }
}

pub(crate) fn dependency_context_pins(
    consumed: Option<&crate::managed_workspace::consumption::ArtifactConsumptionRecord>,
) -> Result<Vec<crate::context::ContextPin>> {
    let Some(consumed) = consumed else {
        return Ok(vec![]);
    };
    let pin = crate::managed_workspace::consumption::pin(consumed)?;
    Ok(vec![crate::context::ContextPin {
        id: format!("artifact:{}", consumed.input.selected.artifact.artifact_id),
        version: format!(
            "{};edge:{}:{};consumption:{}",
            consumed.input.selected.artifact.revision,
            consumed.input.selected.edge_id,
            consumed.input.selected.revision,
            pin.command_id
        ),
        content_hash: pin.record_digest,
    }])
}
