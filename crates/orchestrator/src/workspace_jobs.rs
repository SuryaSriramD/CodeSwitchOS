//! Durable assignment preparation. Metadata never substitutes for the live scoped handle.
//! The owner invokes this synchronous service on a background thread and retains its app lock.
use crate::{
    artifact_dependencies::{self, DependencyJobInput, DependencyScope, DependencySelectionPin},
    capture_archive::{CaptureArchiveService, CaptureRecord},
    execution::{self, CoreSession, ExecutionAuthority},
    managed_workspace::{
        ApfsWorkspaceMountBackend, HeldWorkspaceMount, ManagedWorkspaceExecution,
        ManagedWorkspaceService, MountCommand, MountOperation, PrepareOperation,
        PrepareWorkspaceCommand, WorkspaceBinding, WorkspaceKind, WorkspaceMountBackend,
    },
    plan_desktop::ProductionSelectionRequest,
    plans::{self, PlanRegistry, TeamPlanStatus},
    service::CoordinatorService,
    workspace_lifecycle::{
        service_operation_id, LifecycleKind, LifecyclePhase, LifecycleTarget,
        WorkspaceLifecycleService,
    },
    workspace_storage::{
        ApfsWorkspaceVolumeBackend, KeyVaultFailure, MacWorkspaceKeyVault, VolumeBackendFailure,
        VolumeSlot, WorkspaceKeyVault, WorkspaceStorageCommand, WorkspaceStorageOperation,
        WorkspaceStoragePhase, WorkspaceStorageService, WorkspaceVolumeBackend,
    },
    Actor, Error, Result,
};
use codeswitch_storage::{
    BlobStore, CommitInventory, InventoryAttribution, InventoryOwnership, InventoryResource,
    InventoryResourceKind, NewEvent, ProjectionGuard, ProjectionUpdate,
};
use codeswitch_workspace::{VolumeOperationOptions, VolumeReconciliation, VolumeStatus};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    panic::{catch_unwind, AssertUnwindSafe},
    path::{Path, PathBuf},
};
use uuid::Uuid;
use zeroize::Zeroizing;

#[path = "workspace_jobs_creation.rs"]
mod creation;
pub use creation::{OriginalAssignmentWorkspaceCreation, WorkspaceCreationOutcome};

const INDEX: &str = "workspace.preparation.index.v1";
const MAX_JOBS: usize = 64;
/// Capacity, not eagerly allocated bytes: the native backend creates an encrypted sparse image.
pub const WORKER_VOLUME_SIZE_MIB: u64 = 4096;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrepareAssignmentWorkspaceRequest {
    pub command_id: String,
    pub selection: ProductionSelectionRequest,
    pub approved_plan_revision: u64,
    pub approved_plan_hash: String,
    pub assignment_id: Uuid,
    pub assignment_generation: u64,
    pub expected_capture_selection_revision: u64,
    /// Creation is revision zero. Later commands identify the already-created job.
    pub expected_revision: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkspacePreparationStage {
    Journaled,
    AuthenticatingArchive,
    Provisioning,
    Mounting,
    PreparingRepository,
    RegisteringAllocation,
    Prepared,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkspacePreparationStatus {
    Pending,
    Preparing,
    Prepared,
    OwnerEnded,
    ReconciliationRequired,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspacePreparationView {
    pub revision: u64,
    pub job_id: Uuid,
    pub request: PrepareAssignmentWorkspaceRequest,
    pub project_id: Uuid,
    pub team_id: Uuid,
    pub capture_id: Uuid,
    pub snapshot_id: String,
    pub capture_digest: String,
    pub workspace_id: Uuid,
    pub volume_id: Uuid,
    pub volume_size_mib: u64,
    pub stage: WorkspacePreparationStage,
    pub status: WorkspacePreparationStatus,
    /// Saved facts only; a separate owner registry reports live scoped availability.
    pub execution_eligible: bool,
    pub originating_core: Uuid,
    pub originating_generation: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct JobRecord {
    view: WorkspacePreparationView,
    request_digest: String,
    app_root: PathBuf,
    conversation_id: Uuid,
    supervisor_generation: u64,
    capture_revision: u64,
    provision: WorkspaceStorageCommand,
    mount: Option<MountCommand>,
    prepare: Option<PrepareWorkspaceCommand>,
    allocation: Option<(String, u64)>,
    /// Original outer lifecycle IDs are fixed before invoking their corresponding child.
    lifecycle_operations: Vec<Uuid>,
    /// Each completed step binds the exact returned child metadata, not an authority token.
    stage_evidence: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dependency: Option<DependencyJobInput>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct JobIndex {
    revision: u64,
    jobs: Vec<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TeamBaseline {
    revision: u64,
    project_id: Uuid,
    team_id: Uuid,
    plan_hash: String,
    capture_id: Uuid,
    snapshot_id: String,
    capture_digest: String,
}

pub struct AssignmentWorkspaceJobs<'a> {
    coordinator: &'a CoordinatorService,
}

impl CoordinatorService {
    pub fn assignment_workspaces(&self) -> AssignmentWorkspaceJobs<'_> {
        AssignmentWorkspaceJobs { coordinator: self }
    }
}

impl AssignmentWorkspaceJobs<'_> {
    /// Typed user intent, plus a root supplied only by the trusted application owner.
    /// No Keychain/helper/source IO takes place here; the durable job precedes those effects.
    pub fn create(
        &self,
        session: &CoreSession,
        request: &PrepareAssignmentWorkspaceRequest,
        app_root: &Path,
    ) -> Result<WorkspacePreparationView> {
        self.create_inner(session, request, app_root, None, None)
            .map(|created| created.view)
    }
    /// Explicit exact input selection. No implicit dependency choice is made by create().
    pub fn create_with_dependency(
        &self,
        session: &CoreSession,
        request: &PrepareAssignmentWorkspaceRequest,
        app_root: &Path,
        scope: &DependencyScope,
        selected: &DependencySelectionPin,
    ) -> Result<WorkspacePreparationView> {
        let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
        artifact_dependencies::selected(self.coordinator, session, scope)?;
        let (input, _) =
            artifact_dependencies::current_selection(&self.coordinator.store, scope, selected)?;
        if request.assignment_id != scope.consumer_assignment_id
            || request.assignment_generation != scope.consumer_assignment_generation
            || request.approved_plan_hash != scope.approved_plan_hash
            || request.approved_plan_revision != scope.approved_plan_revision
            || value(&request.selection)? != value(&scope.selection)?
        {
            return Err(integrity());
        }
        self.create_inner(session, request, app_root, Some(input), Some(&_gate))
            .map(|created| created.view)
    }
    fn create_inner(
        &self,
        session: &CoreSession,
        request: &PrepareAssignmentWorkspaceRequest,
        app_root: &Path,
        dependency: Option<DependencyJobInput>,
        dispatch: Option<&codeswitch_storage::DispatchGuard<'_>>,
    ) -> Result<creation::Created> {
        validate_command(&request.command_id)?;
        if request.expected_revision != 0
            || request.assignment_id.is_nil()
            || !valid_hash(&request.approved_plan_hash)
        {
            return Err(invalid("Invalid workspace preparation request"));
        }
        // Reuse the storage service's trusted, private absolute-root validation without keys/helpers.
        let storage = self.coordinator.workspace_storage(app_root)?;
        let app_root = storage.app_root().to_owned();
        let request_digest = request_digest(request, &app_root, dependency.as_ref())?;
        let job_id = job_id(request);
        self.core_guard(session)?;
        if let Some(old) = self.load(job_id)? {
            if old.request_digest != request_digest {
                return Err(invalid(
                    "Workspace command was already used for different input",
                ));
            }
            return Ok(creation::Created::historical(
                self.for_core(session, old.view),
            ));
        }
        let (selection, mut guards) = self.coordinator.selected_plan(&request.selection)?;
        let team = PlanRegistry::new(&self.coordinator.store)
            .snapshot(selection.team_id)?
            .ok_or_else(|| invalid("Approved team is missing"))?;
        let baseline = CaptureArchiveService::new(&self.coordinator.store)
            .selection(selection.project_id)?
            .ok_or_else(|| invalid("Capture a project baseline first"))?;
        if baseline.revision != request.expected_capture_selection_revision {
            return Err(Error::StaleRevision {
                expected: request.expected_capture_selection_revision,
                actual: baseline.revision,
            });
        }
        let capture = self.capture(baseline.capture_id)?;
        if capture.project_id != selection.project_id
            || capture.snapshot_id != baseline.snapshot_id
            || capture.capture_digest != baseline.capture_digest
        {
            return Err(integrity());
        }
        let volume_id = Uuid::new_v4();
        let workspace_id = Uuid::new_v4();
        let record = JobRecord {
            view: WorkspacePreparationView {
                revision: 1,
                job_id,
                request: request.clone(),
                project_id: selection.project_id,
                team_id: selection.team_id,
                capture_id: capture.capture_id,
                snapshot_id: capture.snapshot_id.clone(),
                capture_digest: capture.capture_digest.clone(),
                workspace_id,
                volume_id,
                volume_size_mib: WORKER_VOLUME_SIZE_MIB,
                stage: WorkspacePreparationStage::Journaled,
                status: WorkspacePreparationStatus::Pending,
                execution_eligible: false,
                originating_core: session.instance(),
                originating_generation: session.generation(),
            },
            request_digest: request_digest.clone(),
            app_root,
            conversation_id: selection.conversation_id,
            supervisor_generation: team.supervisor_generation,
            capture_revision: capture.revision,
            provision: WorkspaceStorageCommand {
                command_id: format!("workspace-job-{job_id}-provision"),
                expected_revision: 0,
                actor: Actor::User,
                operation: WorkspaceStorageOperation::Provision {
                    volume_id,
                    size_mib: WORKER_VOLUME_SIZE_MIB,
                },
            },
            mount: None,
            prepare: None,
            allocation: None,
            lifecycle_operations: vec![service_operation_id(
                &LifecycleTarget::Volume { volume_id },
                LifecycleKind::Provision,
                &format!("workspace-job-{job_id}-provision"),
            )?],
            stage_evidence: Vec::new(),
            dependency,
        };
        guards.extend(self.authority_guards(session, &record)?);
        guards.push(ProjectionGuard {
            key: format!("workspace.baseline-selection.v1.{}", selection.project_id),
            expected_revision: baseline.revision,
        });
        let mut index = self.index()?;
        if index.jobs.len() >= MAX_JOBS {
            return Err(invalid(
                "Workspace preparation history capacity is exhausted",
            ));
        }
        // One workspace per assignment generation. Different command IDs must not fork a writer's repository.
        for id in &index.jobs {
            let existing = self.required(*id)?;
            if existing.view.team_id == record.view.team_id
                && existing.view.request.assignment_id == request.assignment_id
                && existing.view.request.assignment_generation == request.assignment_generation
            {
                return Err(invalid(
                    "This assignment already has a workspace preparation job",
                ));
            }
        }
        let index_revision = index.revision;
        index.revision = next(index.revision)?;
        index.jobs.push(job_id);
        let mut updates = vec![ProjectionUpdate {
            key: INDEX.into(),
            expected_revision: index_revision,
            value: value(&index)?,
        }];
        if let Some(input) = &record.dependency {
            if input.artifact_source.baseline.capture_id != capture.capture_id
                || input.artifact_source.baseline.snapshot_id != capture.snapshot_id
                || input.artifact_source.baseline.capture_digest != capture.capture_digest
            {
                return Err(integrity());
            }
            updates.push(ProjectionUpdate {
                key: input_key(workspace_id),
                expected_revision: 0,
                value: value(&JobInputPointer {
                    revision: 1,
                    job_id,
                    command_id: request.command_id.clone(),
                    workspace_id,
                    input: input.clone(),
                })?,
            });
        }
        let baseline_key = team_baseline_key(record.view.team_id, &request.approved_plan_hash);
        if let Some(old) = self
            .coordinator
            .store
            .load_projection(&baseline_key)
            .map_err(persist)?
        {
            let pin: TeamBaseline = serde_json::from_value(old.value).map_err(persist)?;
            if pin.revision != old.revision
                || pin.revision != 1
                || pin.project_id != record.view.project_id
                || pin.team_id != record.view.team_id
                || pin.plan_hash != request.approved_plan_hash
                || pin.capture_id != capture.capture_id
                || pin.snapshot_id != capture.snapshot_id
                || pin.capture_digest != capture.capture_digest
            {
                return Err(invalid(
                    "The approved team's baseline is already pinned to another capture",
                ));
            }
            guards.push(ProjectionGuard {
                key: baseline_key,
                expected_revision: old.revision,
            });
        } else {
            updates.push(ProjectionUpdate {
                key: baseline_key,
                expected_revision: 0,
                value: value(&TeamBaseline {
                    revision: 1,
                    project_id: record.view.project_id,
                    team_id: record.view.team_id,
                    plan_hash: request.approved_plan_hash.clone(),
                    capture_id: capture.capture_id,
                    snapshot_id: capture.snapshot_id,
                    capture_digest: capture.capture_digest,
                })?,
            });
        }
        let guards = crate::worker_repository_input::unique_guards(guards)?;
        let record_value = value(&record)?;
        let events = [event(&record, "workspacePreparationCreated")];
        let inventory = creation_inventory(&record, &index, &updates)?;
        let result = match dispatch {
            Some(gate) => self.coordinator.store.commit_with_inventory_with_dispatch(
                gate,
                &key(job_id),
                0,
                &request.command_id,
                &record_value,
                &events,
                &updates,
                &guards,
                &inventory,
            ),
            None => self.coordinator.store.commit_with_inventory(
                &key(job_id),
                0,
                &request.command_id,
                &record_value,
                &events,
                &updates,
                &guards,
                &inventory,
            ),
        };
        #[cfg(test)]
        let result = creation::test_lost_reply(result);
        let receipt = match result {
            Ok(receipt) => receipt,
            Err(error) => {
                if let Some(old) = self.load(job_id)? {
                    if old.request_digest == request_digest {
                        return Ok(creation::Created::historical(
                            self.for_core(session, old.view),
                        ));
                    }
                }
                return Err(persist(error));
            }
        };
        if receipt.duplicate {
            return Ok(creation::Created::historical(
                self.for_core(session, self.required(job_id)?.view),
            ));
        }
        creation::Created::committed(record, &receipt)
    }

    /// Bounded metadata reads. A previous core's prepared job is never presented as live.
    pub fn list(&self, session: &CoreSession) -> Result<Vec<WorkspacePreparationView>> {
        self.core_guard(session)?;
        let result = self
            .index()?
            .jobs
            .into_iter()
            .map(|id| self.required(id).map(|r| self.for_core(session, r.view)))
            .collect::<Result<_>>()?;
        self.core_guard(session)?;
        Ok(result)
    }

    pub fn get(&self, session: &CoreSession, id: Uuid) -> Result<WorkspacePreparationView> {
        self.core_guard(session)?;
        let view = self.for_core(session, self.required(id)?.view);
        self.core_guard(session)?;
        Ok(view)
    }

    /// Trusted scoped operation; R cannot retain the borrowed workspace. This launches no provider.
    pub fn with_prepared<R>(
        &self,
        session: &CoreSession,
        id: Uuid,
        blobs: &BlobStore,
        options: &VolumeOperationOptions,
        operation: impl FnOnce(&ManagedWorkspaceExecution<'_>) -> Result<R>,
    ) -> Result<R> {
        self.with_prepared_backends(
            session,
            id,
            blobs,
            options,
            (
                MacWorkspaceKeyVault,
                ApfsWorkspaceVolumeBackend,
                ApfsWorkspaceMountBackend,
            ),
            operation,
        )
    }

    /// Backends are trusted Rust objects, never renderer data. The same orchestration path is used
    /// for native execution and deterministic lifecycle fixtures.
    pub fn with_prepared_backends<K, V, B, R>(
        &self,
        session: &CoreSession,
        id: Uuid,
        blobs: &BlobStore,
        options: &VolumeOperationOptions,
        backends: (K, V, B),
        operation: impl FnOnce(&ManagedWorkspaceExecution<'_>) -> Result<R>,
    ) -> Result<R>
    where
        K: WorkspaceKeyVault,
        V: WorkspaceVolumeBackend,
        B: WorkspaceMountBackend,
    {
        let store = &self.coordinator.store;
        let _owner = store
            .workspace_lifecycle_guard(&id.to_string())
            .map_err(persist)?;
        let mut record = self.required(id)?;
        self.authority_guards(session, &record)?;
        if record.dependency.is_some() {
            return Err(invalid(
                "Use the retained dependent-owner callback for this job",
            ));
        }
        if record.view.status != WorkspacePreparationStatus::Pending
            || record.view.stage != WorkspacePreparationStage::Journaled
        {
            return Err(invalid(
                "Existing preparation needs explicit reconciliation; it cannot be replayed",
            ));
        }
        self.check_cancelled(options)?;
        let guard_record = record.clone();
        let guard = JobEffectGuard {
            jobs: self,
            session,
            record: &guard_record,
            options,
        };
        let result = catch_unwind(AssertUnwindSafe(|| {
            record.view.status = WorkspacePreparationStatus::Preparing;
            record.view.stage = WorkspacePreparationStage::AuthenticatingArchive;
            self.save(session, &mut record, "authenticate")?;
            let capture = self.capture(record.view.capture_id)?;
            let snapshot = capture.open(blobs)?;
            self.check_cancelled(options)?;
            let volume =
                self.provision_and_mount(session, id, &mut record, options, backends, &guard)?;
            let binding = WorkspaceBinding {
                workspace_id: record.view.workspace_id,
                project_id: record.view.project_id.to_string(),
                assignment_id: Some(record.view.request.assignment_id.to_string()),
                kind: WorkspaceKind::Worker,
            };
            record.prepare = Some(PrepareWorkspaceCommand {
                command_id: format!("workspace-job-{id}-prepare"),
                expected_revision: 0,
                actor: Actor::User,
                binding: binding.clone(),
                operation: PrepareOperation::Create,
            });
            record.view.stage = WorkspacePreparationStage::PreparingRepository;
            record.lifecycle_operations.push(service_operation_id(
                &LifecycleTarget::Workspace {
                    workspace_id: record.view.workspace_id,
                },
                LifecycleKind::Prepare,
                &record.prepare.as_ref().unwrap().command_id,
            )?);
            self.save(session, &mut record, "repository-intent")?;
            let prepared = volume.prepare(
                session,
                record.prepare.as_ref().unwrap(),
                &snapshot,
                options,
            )?;
            self.ensure_operation_settled(
                &LifecycleTarget::Workspace {
                    workspace_id: record.view.workspace_id,
                },
                LifecycleKind::Prepare,
                &record.prepare.as_ref().unwrap().command_id,
                record.lifecycle_operations[2],
            )?;
            self.check_cancelled(options)?;
            record.stage_evidence.push(digest(&prepared.snapshot)?);
            let workspace = prepared
                .workspace
                .ok_or_else(|| invalid("Prepared repository is unavailable"))?;
            let execution = workspace.execution_binding(&binding, options)?;
            let lifecycle = WorkspaceLifecycleService::new(store);
            let allocation_revision = lifecycle.snapshot()?.revision;
            record.allocation = Some((
                format!("workspace-job-{id}-allocation"),
                allocation_revision,
            ));
            record.view.stage = WorkspacePreparationStage::RegisteringAllocation;
            self.save(session, &mut record, "allocation-intent")?;
            let (command, revision) = record.allocation.as_ref().unwrap();
            lifecycle.register_allocation(
                session,
                command,
                *revision,
                capture.capture_id,
                &execution,
                options,
            )?;
            self.check_cancelled(options)?;
            record.view.stage = WorkspacePreparationStage::Prepared;
            record.view.status = WorkspacePreparationStatus::Prepared;
            self.save(session, &mut record, "prepared")?;
            // The callback has no serialized grant: it must perform fresh execution admission.
            guard.check()?;
            let output = operation(&execution)?;
            record.view.status = WorkspacePreparationStatus::OwnerEnded;
            self.save_history(session, &mut record, "owner-ended")?;
            Ok(output)
        }))
        .unwrap_or_else(|_| {
            Err(invalid(
                "Workspace owner was interrupted; reconciliation is required",
            ))
        });
        if result.is_err() {
            // A failed bookkeeping write may already have committed. Never replace the retained
            // child command or repeat its effect to make progress. Mark only the latest exact job.
            if let Ok(mut current) = self.required(id) {
                if current.request_digest == record.request_digest
                    && current.view.originating_core == session.instance()
                    && current.view.status != WorkspacePreparationStatus::OwnerEnded
                {
                    current.view.status = WorkspacePreparationStatus::ReconciliationRequired;
                    let _ = self.save_history(session, &mut current, "interrupted");
                }
            }
        }
        result
    }

    fn provision_and_mount<'a, 'guard, 'service, K, V, B>(
        &'a self,
        session: &CoreSession,
        id: Uuid,
        record: &mut JobRecord,
        options: &VolumeOperationOptions,
        backends: (K, V, B),
        guard: &'guard JobEffectGuard<'guard, 'service>,
    ) -> Result<
        crate::managed_workspace::ManagedVolume<'a, GuardedHeldMount<'guard, 'service, B::Mount>>,
    >
    where
        K: WorkspaceKeyVault,
        V: WorkspaceVolumeBackend,
        B: WorkspaceMountBackend,
    {
        let store = &self.coordinator.store;
        let storage = WorkspaceStorageService::with_backends(
            store,
            &record.app_root,
            GuardedKeys {
                backend: &backends.0,
                guard,
            },
            GuardedVolumes {
                backend: backends.1,
                guard,
            },
        )?;
        let managed = ManagedWorkspaceService::with_backends(
            store,
            &record.app_root,
            GuardedKeys {
                backend: &backends.0,
                guard,
            },
            GuardedMounts {
                backend: backends.2,
                guard,
            },
        )?;
        record.view.stage = WorkspacePreparationStage::Provisioning;
        self.save(session, record, "provision-intent")?;
        let volume_state = storage.execute(session, &record.provision, options)?;
        self.ensure_operation_settled(
            &LifecycleTarget::Volume {
                volume_id: record.view.volume_id,
            },
            LifecycleKind::Provision,
            &record.provision.command_id,
            record.lifecycle_operations[0],
        )?;
        if volume_state.phase != WorkspaceStoragePhase::Ready || volume_state.blockage.is_some() {
            return Err(invalid("Workspace storage requires reconciliation"));
        }
        self.check_cancelled(options)?;
        record.stage_evidence.push(digest(&volume_state)?);
        record.mount = Some(MountCommand {
            command_id: format!("workspace-job-{id}-mount"),
            expected_revision: 0,
            actor: Actor::User,
            volume_id: record.view.volume_id,
            enrollment_revision: volume_state.revision,
            operation: MountOperation::Unlock,
        });
        record.view.stage = WorkspacePreparationStage::Mounting;
        record.lifecycle_operations.push(service_operation_id(
            &LifecycleTarget::Volume {
                volume_id: record.view.volume_id,
            },
            LifecycleKind::Mount,
            &record.mount.as_ref().unwrap().command_id,
        )?);
        self.save(session, record, "mount-intent")?;
        let mounted = managed.mount(session, record.mount.as_ref().unwrap(), options)?;
        self.ensure_operation_settled(
            &LifecycleTarget::Volume {
                volume_id: record.view.volume_id,
            },
            LifecycleKind::Mount,
            &record.mount.as_ref().unwrap().command_id,
            record.lifecycle_operations[1],
        )?;
        self.check_cancelled(options)?;
        record.stage_evidence.push(digest(&mounted.snapshot)?);
        mounted
            .volume
            .ok_or_else(|| invalid("Mounted workspace is unavailable"))
    }
    /// Keeps the app-lock and original volume on this stack through the entire
    /// retained callback, including error inspection and the eventual worker turn.
    pub fn with_dependency_owner<R>(
        &self,
        session: &CoreSession,
        id: Uuid,
        blobs: &BlobStore,
        options: &VolumeOperationOptions,
        keepalive: std::sync::Arc<dyn Send + Sync>,
        operation: impl FnOnce(
            &mut crate::managed_workspace::consumption::DependencyWorkspaceOwner<
                '_,
                '_,
                GuardedHeldMount<'_, '_, codeswitch_workspace::MountedVolume>,
            >,
        ) -> Result<R>,
    ) -> Result<R> {
        self.with_dependency_owner_backends(
            session,
            id,
            blobs,
            options,
            (
                MacWorkspaceKeyVault,
                ApfsWorkspaceVolumeBackend,
                ApfsWorkspaceMountBackend,
            ),
            keepalive,
            operation,
        )
    }
    // Explicit original inputs mirror the existing backend callback plus its app-lock keepalive.
    #[allow(clippy::too_many_arguments)]
    pub fn with_dependency_owner_backends<K, V, B, R>(
        &self,
        session: &CoreSession,
        id: Uuid,
        blobs: &BlobStore,
        options: &VolumeOperationOptions,
        backends: (K, V, B),
        keepalive: std::sync::Arc<dyn Send + Sync>,
        operation: impl FnOnce(
            &mut crate::managed_workspace::consumption::DependencyWorkspaceOwner<
                '_,
                '_,
                GuardedHeldMount<'_, '_, B::Mount>,
            >,
        ) -> Result<R>,
    ) -> Result<R>
    where
        K: WorkspaceKeyVault,
        V: WorkspaceVolumeBackend,
        B: WorkspaceMountBackend,
    {
        let _owner = self
            .coordinator
            .store
            .workspace_lifecycle_guard(&id.to_string())
            .map_err(persist)?;
        let mut record = self.required(id)?;
        self.authority_guards(session, &record)?;
        let input = record.dependency.clone().ok_or_else(integrity)?;
        if record.view.status != WorkspacePreparationStatus::Pending
            || record.view.stage != WorkspacePreparationStage::Journaled
        {
            return Err(invalid("Original dependent job cannot be relaunched"));
        }
        let budget =
            crate::managed_workspace::consumption::ConsumptionBudget::new(options.clone())?;
        let options = budget.options()?;
        let guarded = record.clone();
        let guard = JobEffectGuard {
            jobs: self,
            session,
            record: &guarded,
            options: &options,
        };
        let result = catch_unwind(AssertUnwindSafe(|| {
            record.view.status = WorkspacePreparationStatus::Preparing;
            record.view.stage = WorkspacePreparationStage::AuthenticatingArchive;
            self.save(session, &mut record, "authenticate")?;
            let volume =
                self.provision_and_mount(session, id, &mut record, &options, backends, &guard)?;
            let mut owner = crate::managed_workspace::consumption::DependencyWorkspaceOwner::new(
                self.coordinator,
                session,
                record.view.clone(),
                input,
                &volume,
                blobs,
                budget,
                keepalive,
            )?;
            // The callback starts before advance: a failed/unknown preparation
            // can be inspected while all original handles remain retained.
            let output = operation(&mut owner)?;
            let mut current = self.required(id)?;
            if current.view.status == WorkspacePreparationStatus::Prepared {
                current.view.status = WorkspacePreparationStatus::OwnerEnded;
                self.save_history(session, &mut current, "owner-ended")?;
            } else {
                return Err(invalid(
                    "Dependent owner ended before completed preparation",
                ));
            }
            Ok(output)
        }))
        .unwrap_or_else(|_| Err(invalid("Dependent owner was interrupted")));
        if result.is_err() {
            if let Ok(mut current) = self.required(id) {
                if current.view.originating_core == session.instance()
                    && current.view.status != WorkspacePreparationStatus::OwnerEnded
                {
                    current.view.status = WorkspacePreparationStatus::ReconciliationRequired;
                    let _ = self.save_history(session, &mut current, "interrupted");
                }
            }
        }
        result
    }
    pub(crate) fn begin_dependency_preparation(
        &self,
        session: &CoreSession,
        id: Uuid,
    ) -> Result<()> {
        let mut record = self.required(id)?;
        self.authority_guards(session, &record)?;
        if record.dependency.is_none()
            || record.view.status != WorkspacePreparationStatus::Preparing
        {
            return Err(integrity());
        }
        if record.view.stage == WorkspacePreparationStage::PreparingRepository {
            return Ok(());
        }
        if record.view.stage != WorkspacePreparationStage::Mounting {
            return Err(integrity());
        }
        record.prepare = Some(PrepareWorkspaceCommand {
            command_id: format!("workspace-job-{id}-prepare"),
            expected_revision: 0,
            actor: Actor::User,
            binding: WorkspaceBinding {
                workspace_id: record.view.workspace_id,
                project_id: record.view.project_id.to_string(),
                assignment_id: Some(record.view.request.assignment_id.to_string()),
                kind: WorkspaceKind::Worker,
            },
            operation: PrepareOperation::Create,
        });
        record.view.stage = WorkspacePreparationStage::PreparingRepository;
        record.lifecycle_operations.push(service_operation_id(
            &LifecycleTarget::Workspace {
                workspace_id: record.view.workspace_id,
            },
            LifecycleKind::Prepare,
            &record.prepare.as_ref().unwrap().command_id,
        )?);
        self.save(session, &mut record, "repository-intent")?;
        Ok(())
    }
    pub(crate) fn finish_dependency_preparation(
        &self,
        session: &CoreSession,
        id: Uuid,
        workspace: &ManagedWorkspaceExecution<'_>,
        options: &VolumeOperationOptions,
    ) -> Result<()> {
        let mut record = self.required(id)?;
        if record.dependency.is_none()
            || record.view.workspace_id != workspace.binding().workspace_id
        {
            return Err(integrity());
        }
        self.authority_guards(session, &record)?;
        if record.view.status == WorkspacePreparationStatus::Prepared {
            return Ok(());
        }
        if record.view.status != WorkspacePreparationStatus::Preparing {
            return Err(integrity());
        }
        let lifecycle = WorkspaceLifecycleService::new(&self.coordinator.store);
        if record.view.stage == WorkspacePreparationStage::PreparingRepository {
            self.ensure_operation_settled(
                &LifecycleTarget::Workspace {
                    workspace_id: record.view.workspace_id,
                },
                LifecycleKind::Prepare,
                &record.prepare.as_ref().ok_or_else(integrity)?.command_id,
                *record.lifecycle_operations.last().ok_or_else(integrity)?,
            )?;
            record.stage_evidence.push(digest(workspace.snapshot())?);
            record.allocation = Some((
                format!("workspace-job-{id}-allocation"),
                lifecycle.snapshot()?.revision,
            ));
            record.view.stage = WorkspacePreparationStage::RegisteringAllocation;
            self.save(session, &mut record, "allocation-intent")?;
        }
        if record.view.stage != WorkspacePreparationStage::RegisteringAllocation {
            return Err(integrity());
        }
        let (command, revision) = record.allocation.as_ref().ok_or_else(integrity)?;
        lifecycle.register_consumed_allocation(
            session,
            command,
            *revision,
            record.view.capture_id,
            workspace,
            options,
        )?;
        self.check_cancelled(options)?;
        record.view.stage = WorkspacePreparationStage::Prepared;
        record.view.status = WorkspacePreparationStatus::Prepared;
        self.save(session, &mut record, "prepared")
    }

    fn ensure_operation_settled(
        &self,
        target: &LifecycleTarget,
        kind: LifecycleKind,
        command: &str,
        id: Uuid,
    ) -> Result<()> {
        let service = WorkspaceLifecycleService::new(&self.coordinator.store);
        let original = service
            .service_operation(target, kind, command)?
            .ok_or_else(integrity)?;
        if original.operation_id != id
            || original.phase != LifecyclePhase::Settled
            || original.requires_quiescence
        {
            return Err(invalid(
                "Original workspace lifecycle operation requires reconciliation",
            ));
        }
        let state = service.snapshot()?;
        if state.active.values().any(|active| &active.target == target) {
            return Err(invalid("Workspace lifecycle operation is still fenced"));
        }
        Ok(())
    }

    /// Current authority check for a trusted owner holding a prepared scope; metadata remains no permit.
    pub fn validate_owner(&self, session: &CoreSession, id: Uuid) -> Result<()> {
        let record = self.required(id)?;
        if record.view.status != WorkspacePreparationStatus::Prepared {
            return Err(invalid("Workspace preparation is not held for a new task"));
        }
        self.authority_guards(session, &record).map(|_| ())
    }

    fn save(&self, session: &CoreSession, record: &mut JobRecord, suffix: &str) -> Result<()> {
        let guards = self.authority_guards(session, record)?;
        self.commit_transition(record, suffix, &guards)
    }
    fn save_history(
        &self,
        session: &CoreSession,
        record: &mut JobRecord,
        suffix: &str,
    ) -> Result<()> {
        self.commit_transition(record, suffix, &[self.core_guard(session)?])
    }
    fn commit_transition(
        &self,
        record: &mut JobRecord,
        suffix: &str,
        guards: &[ProjectionGuard],
    ) -> Result<()> {
        let expected = record.view.revision;
        let mut next_record = record.clone();
        next_record.view.revision = next(expected)?;
        let command = format!("workspace-job-{}-{suffix}", record.view.job_id);
        let expected_value = value(&next_record)?;
        let inventory = job_inventory(&next_record)?;
        let result = self.coordinator.store.commit_with_inventory(
            &key(record.view.job_id),
            expected,
            &command,
            &expected_value,
            &[event(&next_record, "workspacePreparationAdvanced")],
            &[],
            guards,
            &inventory,
        );
        if let Err(error) = result {
            let receipt = self
                .coordinator
                .store
                .load_command_projection(&key(record.view.job_id), &command)
                .map_err(persist)?;
            if receipt.as_ref() != Some(&expected_value) {
                return Err(persist(error));
            }
        }
        *record = next_record;
        Ok(())
    }
    fn authority_guards(
        &self,
        session: &CoreSession,
        record: &JobRecord,
    ) -> Result<Vec<ProjectionGuard>> {
        if record.view.originating_core != session.instance()
            || record.view.originating_generation != session.generation()
        {
            return Err(Error::Permission(
                "Workspace preparation belongs to an earlier core".into(),
            ));
        }
        let team = PlanRegistry::new(&self.coordinator.store)
            .snapshot(record.view.team_id)?
            .ok_or_else(|| invalid("Workspace team is missing"))?;
        let approved = team
            .approved
            .as_ref()
            .filter(|_| team.status == TeamPlanStatus::Approved)
            .ok_or_else(|| Error::Permission("Workspace requires an approved plan".into()))?;
        let request = &record.view.request;
        if team.project_id != record.view.project_id
            || team.conversation_id != record.conversation_id
            || team.supervisor_generation != record.supervisor_generation
            || approved.revision != request.approved_plan_revision
            || approved.content_hash != request.approved_plan_hash
            || !approved.assignments.iter().any(|a| {
                a.id == request.assignment_id && a.generation == request.assignment_generation
            })
        {
            return Err(Error::Permission(
                "Workspace assignment or approved plan changed".into(),
            ));
        }
        let assignment = approved
            .assignments
            .iter()
            .find(|a| a.id == request.assignment_id)
            .ok_or_else(integrity)?;
        if record.dependency.is_none() && !assignment.depends_on.is_empty() {
            return Err(invalid("This assignment requires an explicit exact dependency input and original consumption owner"));
        }
        let capture = self.capture(record.view.capture_id)?;
        if capture.revision != record.capture_revision
            || capture.project_id != record.view.project_id
            || capture.snapshot_id != record.view.snapshot_id
            || capture.capture_digest != record.view.capture_digest
        {
            return Err(integrity());
        }
        let mut guards = vec![
            self.core_guard(session)?,
            ProjectionGuard {
                key: plans::projection_key(team.team_id),
                expected_revision: team.revision,
            },
            ProjectionGuard {
                key: format!("workspace.capture.v1.{}", capture.capture_id),
                expected_revision: capture.revision,
            },
        ];
        if let Some(input) = &record.dependency {
            let (current, more) = artifact_dependencies::current_selection(
                &self.coordinator.store,
                &input.scope,
                &input.selected,
            )?;
            if value(&current)? != value(input)? {
                return Err(integrity());
            }
            guards.extend(more);
        }
        crate::worker_repository_input::unique_guards(guards)
    }
    fn core_guard(&self, session: &CoreSession) -> Result<ProjectionGuard> {
        let current = ExecutionAuthority::new(&self.coordinator.store).snapshot()?;
        if current.core_instance != Some(session.instance())
            || current.core_generation != session.generation()
        {
            return Err(Error::Permission("Workspace core session is stale".into()));
        }
        Ok(ProjectionGuard {
            key: execution::KEY.into(),
            expected_revision: current.revision,
        })
    }
    fn capture(&self, id: Uuid) -> Result<CaptureRecord> {
        CaptureArchiveService::new(&self.coordinator.store)
            .record(id)?
            .ok_or_else(integrity)
    }
    fn index(&self) -> Result<JobIndex> {
        let Some(stored) = self
            .coordinator
            .store
            .load_projection(INDEX)
            .map_err(persist)?
        else {
            return Ok(JobIndex::default());
        };
        let index: JobIndex = serde_json::from_value(stored.value).map_err(persist)?;
        if index.revision != stored.revision
            || index.jobs.len() > MAX_JOBS
            || index.jobs.iter().any(Uuid::is_nil)
            || index
                .jobs
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != index.jobs.len()
        {
            return Err(integrity());
        }
        Ok(index)
    }
    fn required(&self, id: Uuid) -> Result<JobRecord> {
        self.load(id)?
            .ok_or_else(|| invalid("Workspace preparation was not found"))
    }
    /// Authenticated original preparation facts for a data-only output artifact.
    /// This does not reconstruct an execution owner or require the originating core.
    pub(crate) fn artifact_binding(
        &self,
        session: &CoreSession,
        id: Uuid,
    ) -> Result<(WorkspacePreparationView, ProjectionGuard)> {
        self.core_guard(session)?;
        let record = self.load(id)?.ok_or_else(integrity)?;
        if record.view.stage != WorkspacePreparationStage::Prepared
            || !matches!(
                record.view.status,
                WorkspacePreparationStatus::Prepared | WorkspacePreparationStatus::OwnerEnded
            )
            || record.prepare.is_none()
            || record.allocation.is_none()
        {
            return Err(invalid(
                "Artifact requires authenticated completed workspace preparation",
            ));
        }
        // An intact older Prepared head cannot hide a later terminal owner
        // receipt. This bounded read is specific to the artifact provenance seam.
        for suffix in ["prepared", "owner-ended", "interrupted"] {
            if self
                .coordinator
                .store
                .load_command_evidence(&key(id), &format!("workspace-job-{id}-{suffix}"))
                .map_err(persist)?
                .is_some_and(|e| e.result.revision > record.view.revision)
            {
                return Err(integrity());
            }
        }
        let guard = ProjectionGuard {
            key: key(id),
            expected_revision: record.view.revision,
        };
        Ok((record.view, guard))
    }

    fn load(&self, id: Uuid) -> Result<Option<JobRecord>> {
        load_job(&self.coordinator.store, id)
    }
    fn for_core(
        &self,
        session: &CoreSession,
        mut view: WorkspacePreparationView,
    ) -> WorkspacePreparationView {
        if view.originating_core != session.instance()
            || view.originating_generation != session.generation()
        {
            view.status = WorkspacePreparationStatus::ReconciliationRequired;
        }
        view
    }
    fn check_cancelled(&self, options: &VolumeOperationOptions) -> Result<()> {
        if options.cancellation.is_cancelled() {
            Err(invalid("Workspace preparation cancellation was requested"))
        } else {
            Ok(())
        }
    }
}

// Logical native-record references retain lineage but do not assert physical
// blob ownership or turn the global job catalogue into project-owned content.
fn native_reference(identity: String) -> InventoryResource {
    InventoryResource {
        kind: InventoryResourceKind::ManagedResource,
        identity,
        bytes: None,
    }
}
fn job_inventory(record: &JobRecord) -> Result<CommitInventory> {
    let view = &record.view;
    if view.project_id.is_nil()
        || view.workspace_id.is_nil()
        || view.volume_id.is_nil()
        || view.capture_id.is_nil()
        || view.project_id != view.request.selection.expected_project_id
    {
        return Err(integrity());
    }
    let mut resources = vec![
        native_reference(format!(
            "workspace.managed.repository.v1:{}",
            view.workspace_id
        )),
        native_reference(format!("workspace.storage.volume.v1:{}", view.volume_id)),
        native_reference(format!("workspace.capture.v1.{}", view.capture_id)),
    ];
    if let Some(input) = &record.dependency {
        if input.artifact_source.workspace_id.is_nil()
            || input.artifact_source.baseline.capture_id.is_nil()
        {
            return Err(integrity());
        }
        for identity in [
            format!(
                "workspace.managed.repository.v1:{}",
                input.artifact_source.workspace_id
            ),
            format!(
                "workspace.capture.v1.{}",
                input.artifact_source.baseline.capture_id
            ),
        ] {
            if !resources.iter().any(|r| r.identity == identity) {
                resources.push(native_reference(identity));
            }
        }
    }
    let mut inventory = CommitInventory::project(&view.project_id.to_string(), 1);
    inventory.primary.resources = resources.clone();
    inventory.command.resources = resources.clone();
    inventory.events[0].resources = resources;
    Ok(inventory)
}
fn creation_inventory(
    record: &JobRecord,
    index: &JobIndex,
    updates: &[ProjectionUpdate],
) -> Result<CommitInventory> {
    if index.jobs.len() > MAX_JOBS {
        return Err(integrity());
    }
    let mut inventory = job_inventory(record)?;
    for update in updates {
        let attribution = if update.key == INDEX {
            InventoryAttribution {
                ownership: InventoryOwnership {
                    application: true,
                    projects: vec![],
                },
                resources: index
                    .jobs
                    .iter()
                    .map(|id| native_reference(key(*id)))
                    .collect(),
            }
        } else if update.key == input_key(record.view.workspace_id) {
            let input = record.dependency.as_ref().ok_or_else(integrity)?;
            let mut attribution = InventoryAttribution::project(record.view.project_id.to_string());
            for identity in [
                format!(
                    "workspace.managed.repository.v1:{}",
                    record.view.workspace_id
                ),
                format!(
                    "workspace.managed.repository.v1:{}",
                    input.artifact_source.workspace_id
                ),
                format!(
                    "workspace.capture.v1.{}",
                    input.artifact_source.baseline.capture_id
                ),
            ] {
                if !attribution.resources.iter().any(|r| r.identity == identity) {
                    attribution.resources.push(native_reference(identity));
                }
            }
            attribution
        } else if update.key
            == team_baseline_key(record.view.team_id, &record.view.request.approved_plan_hash)
        {
            InventoryAttribution {
                ownership: InventoryOwnership::project(record.view.project_id.to_string()),
                resources: vec![native_reference(format!(
                    "workspace.capture.v1.{}",
                    record.view.capture_id
                ))],
            }
        } else {
            return Err(integrity());
        };
        inventory.companions.insert(update.key.clone(), attribution);
    }
    Ok(inventory)
}

struct JobEffectGuard<'a, 'service> {
    jobs: &'a AssignmentWorkspaceJobs<'service>,
    session: &'a CoreSession,
    record: &'a JobRecord,
    options: &'a VolumeOperationOptions,
}
impl JobEffectGuard<'_, '_> {
    fn check(&self) -> Result<()> {
        self.jobs.check_cancelled(self.options)?;
        self.jobs
            .authority_guards(self.session, self.record)
            .map(|_| ())
    }
}
struct GuardedKeys<'a, 'service, K> {
    backend: &'a K,
    guard: &'a JobEffectGuard<'a, 'service>,
}
impl<K: WorkspaceKeyVault> WorkspaceKeyVault for GuardedKeys<'_, '_, K> {
    fn volume_key(
        &self,
        service: &str,
        account: &str,
        create: bool,
    ) -> std::result::Result<Zeroizing<[u8; 32]>, KeyVaultFailure> {
        self.guard
            .check()
            .map_err(|_| KeyVaultFailure::Unavailable)?;
        let key = self.backend.volume_key(service, account, create)?;
        self.guard
            .check()
            .map_err(|_| KeyVaultFailure::Unavailable)?;
        Ok(key)
    }
}
struct GuardedVolumes<'a, 'service, V> {
    backend: V,
    guard: &'a JobEffectGuard<'a, 'service>,
}
impl<V: WorkspaceVolumeBackend> WorkspaceVolumeBackend for GuardedVolumes<'_, '_, V> {
    fn inspect_slot(
        &self,
        root: &Path,
        id: Uuid,
    ) -> std::result::Result<VolumeSlot, VolumeBackendFailure> {
        self.guard
            .check()
            .map_err(|_| VolumeBackendFailure::Unavailable)?;
        self.backend.inspect_slot(root, id)
    }
    fn create(
        &self,
        root: &Path,
        id: Uuid,
        size: u64,
        key: &[u8; 32],
        options: &VolumeOperationOptions,
    ) -> std::result::Result<VolumeStatus, VolumeBackendFailure> {
        self.guard
            .check()
            .map_err(|_| VolumeBackendFailure::Unavailable)?;
        let result = self.backend.create(root, id, size, key, options)?;
        self.guard
            .check()
            .map_err(|_| VolumeBackendFailure::Uncertain)?;
        Ok(result)
    }
    fn reconcile(
        &self,
        root: &Path,
        id: Uuid,
        options: &VolumeOperationOptions,
    ) -> std::result::Result<VolumeReconciliation, VolumeBackendFailure> {
        self.guard
            .check()
            .map_err(|_| VolumeBackendFailure::Unavailable)?;
        self.backend.reconcile(root, id, options)
    }
}
struct GuardedMounts<'a, 'service, B> {
    backend: B,
    guard: &'a JobEffectGuard<'a, 'service>,
}
impl<'a, 'service, B: WorkspaceMountBackend> WorkspaceMountBackend
    for GuardedMounts<'a, 'service, B>
{
    type Mount = GuardedHeldMount<'a, 'service, B::Mount>;
    fn unlock(
        &self,
        root: &Path,
        id: Uuid,
        key: &[u8; 32],
        options: &VolumeOperationOptions,
    ) -> Result<Self::Mount> {
        self.guard.check()?;
        let mount = self.backend.unlock(root, id, key, options)?;
        self.guard.check()?;
        Ok(GuardedHeldMount {
            mount,
            guard: self.guard,
        })
    }
    fn observe(
        &self,
        root: &Path,
        id: Uuid,
        options: &VolumeOperationOptions,
    ) -> Result<Option<Self::Mount>> {
        self.guard.check()?;
        let mount = self.backend.observe(root, id, options)?;
        self.guard.check()?;
        Ok(mount.map(|mount| GuardedHeldMount {
            mount,
            guard: self.guard,
        }))
    }
}
/// Opaque original job mount. Fields and construction remain private.
/// It is named only to carry the existing job guards through the retained callback.
pub struct GuardedHeldMount<'a, 'service, M> {
    mount: M,
    guard: &'a JobEffectGuard<'a, 'service>,
}
impl<M: HeldWorkspaceMount> HeldWorkspaceMount for GuardedHeldMount<'_, '_, M> {
    fn mount_path(&self) -> &Path {
        self.mount.mount_path()
    }
    fn volume_uuid(&self) -> &str {
        self.mount.volume_uuid()
    }
    fn verify(&self, options: &VolumeOperationOptions) -> Result<()> {
        self.guard.check()?;
        self.mount.verify(options)?;
        self.guard.check()
    }
    fn verify_local_identity(&self) -> Result<()> {
        self.guard.check()?;
        self.mount.verify_local_identity()?;
        self.guard.check()
    }
}
fn key(id: Uuid) -> String {
    format!("workspace.preparation.v1.{id}")
}
fn team_baseline_key(id: Uuid, hash: &str) -> String {
    format!("workspace.team-baseline.v1.{id}.{hash}")
}
fn job_id(request: &PrepareAssignmentWorkspaceRequest) -> Uuid {
    let hash = Sha256::digest(format!(
        "CodeSwitchOS/workspace-job/v1/{}/{}",
        request.selection.expected_project_id, request.command_id
    ));
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&hash[..16]);
    Uuid::from_bytes(bytes)
}
fn value(value: &impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(persist)
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persist)?)
    ))
}
fn event(record: &JobRecord, kind: &str) -> NewEvent {
    NewEvent::new(
        record.view.project_id.to_string(),
        kind,
        serde_json::json!({
            "jobId":record.view.job_id,"revision":record.view.revision,"stage":record.view.stage,
            "status":record.view.status,"executionEligible":false
        }),
    )
}
fn valid_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
}
fn validate_command(command: &str) -> Result<()> {
    if command.is_empty()
        || command.len() > 128
        || !command
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
    {
        Err(invalid("Invalid workspace command identity"))
    } else {
        Ok(())
    }
}
fn next(value: u64) -> Result<u64> {
    value
        .checked_add(1)
        .ok_or_else(|| invalid("Workspace revision exhausted"))
}
fn invalid(message: &str) -> Error {
    Error::InvalidState(message.into())
}
fn integrity() -> Error {
    Error::Persistence("Workspace preparation record is inconsistent".into())
}
fn persist(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}

#[path = "workspace_recovery_desktop.rs"]
mod recovery_desktop;
pub use recovery_desktop::{
    CancelUnstartedWorkspaceRequest, WorkspaceRecoveryCancellation, WorkspaceRecoveryCursor,
    WorkspaceRecoveryItem, WorkspaceRecoveryPage, WorkspaceRecoveryReceiptView,
    WorkspaceRecoveryRequest, WorkspaceRecoveryScope, WorkspaceRecoveryUnavailable,
};

#[cfg(test)]
#[path = "workspace_jobs_tests.rs"]
mod tests;

fn load_job(store: &codeswitch_storage::Store, id: Uuid) -> Result<Option<JobRecord>> {
    let Some(stored) = store.load_projection(&key(id)).map_err(persist)? else {
        if store
            .latest_command_id(&key(id))
            .map_err(persist)?
            .is_some()
        {
            return Err(integrity());
        }
        return Ok(None);
    };
    let record: JobRecord = serde_json::from_value(stored.value).map_err(persist)?;
    if record.view.revision != stored.revision
        || record.view.job_id != id
        || job_id(&record.view.request) != id
        || record.view.execution_eligible
        || record.view.volume_id.is_nil()
        || record.view.workspace_id.is_nil()
        || record.view.project_id != record.view.request.selection.expected_project_id
        || record.view.team_id != record.view.request.selection.expected_team_id
        || record.request_digest
            != request_digest(
                &record.view.request,
                &record.app_root,
                record.dependency.as_ref(),
            )?
        || record.stage_evidence.len() > 3
        || record.stage_evidence.iter().any(|h| !valid_hash(h))
    {
        return Err(integrity());
    }
    let original = store
        .load_command_projection(&key(id), &record.view.request.command_id)
        .map_err(persist)?
        .ok_or_else(integrity)?;
    let original: JobRecord = serde_json::from_value(original).map_err(persist)?;
    let mut immutable_view = record.view.clone();
    immutable_view.revision = 1;
    immutable_view.stage = WorkspacePreparationStage::Journaled;
    immutable_view.status = WorkspacePreparationStatus::Pending;
    if value(&immutable_view)? != value(&original.view)?
        || original.request_digest != record.request_digest
        || original.app_root != record.app_root
        || original.conversation_id != record.conversation_id
        || original.supervisor_generation != record.supervisor_generation
        || original.capture_revision != record.capture_revision
        || value(&original.dependency)? != value(&record.dependency)?
        || value(&original.provision)? != value(&record.provision)?
    {
        return Err(integrity());
    }
    let provision = WorkspaceStorageCommand {
        command_id: format!("workspace-job-{id}-provision"),
        expected_revision: 0,
        actor: Actor::User,
        operation: WorkspaceStorageOperation::Provision {
            volume_id: record.view.volume_id,
            size_mib: WORKER_VOLUME_SIZE_MIB,
        },
    };
    if value(&record.provision)? != value(&provision)? {
        return Err(integrity());
    }
    let mut operations = vec![service_operation_id(
        &LifecycleTarget::Volume {
            volume_id: record.view.volume_id,
        },
        LifecycleKind::Provision,
        &provision.command_id,
    )?];
    if let Some(mount) = &record.mount {
        let expected = MountCommand {
            command_id: format!("workspace-job-{id}-mount"),
            expected_revision: 0,
            actor: Actor::User,
            volume_id: record.view.volume_id,
            enrollment_revision: mount.enrollment_revision,
            operation: MountOperation::Unlock,
        };
        if mount.enrollment_revision == 0 || value(mount)? != value(&expected)? {
            return Err(integrity());
        }
        operations.push(service_operation_id(
            &LifecycleTarget::Volume {
                volume_id: record.view.volume_id,
            },
            LifecycleKind::Mount,
            &mount.command_id,
        )?);
    }
    if let Some(prepare) = &record.prepare {
        let expected = PrepareWorkspaceCommand {
            command_id: format!("workspace-job-{id}-prepare"),
            expected_revision: 0,
            actor: Actor::User,
            binding: WorkspaceBinding {
                workspace_id: record.view.workspace_id,
                project_id: record.view.project_id.to_string(),
                assignment_id: Some(record.view.request.assignment_id.to_string()),
                kind: WorkspaceKind::Worker,
            },
            operation: PrepareOperation::Create,
        };
        if record.mount.is_none() || value(prepare)? != value(&expected)? {
            return Err(integrity());
        }
        operations.push(service_operation_id(
            &LifecycleTarget::Workspace {
                workspace_id: record.view.workspace_id,
            },
            LifecycleKind::Prepare,
            &prepare.command_id,
        )?);
    }
    if record.lifecycle_operations != operations
        || record.view.volume_size_mib != WORKER_VOLUME_SIZE_MIB
        || record.allocation.as_ref().is_some_and(|(command, _)| {
            record.prepare.is_none() || command != &format!("workspace-job-{id}-allocation")
        })
    {
        return Err(integrity());
    }
    let suffix = match record.view.status {
        WorkspacePreparationStatus::Pending
            if record.view.stage == WorkspacePreparationStage::Journaled =>
        {
            None
        }
        WorkspacePreparationStatus::Preparing => Some(match record.view.stage {
            WorkspacePreparationStage::AuthenticatingArchive => "authenticate",
            WorkspacePreparationStage::Provisioning => "provision-intent",
            WorkspacePreparationStage::Mounting => "mount-intent",
            WorkspacePreparationStage::PreparingRepository => "repository-intent",
            WorkspacePreparationStage::RegisteringAllocation => "allocation-intent",
            _ => return Err(integrity()),
        }),
        WorkspacePreparationStatus::Prepared
            if record.view.stage == WorkspacePreparationStage::Prepared =>
        {
            Some("prepared")
        }
        WorkspacePreparationStatus::OwnerEnded
            if record.view.stage == WorkspacePreparationStage::Prepared =>
        {
            Some("owner-ended")
        }
        WorkspacePreparationStatus::ReconciliationRequired => Some("interrupted"),
        _ => return Err(integrity()),
    };
    let command = suffix
        .map(|s| format!("workspace-job-{id}-{s}"))
        .unwrap_or_else(|| record.view.request.command_id.clone());
    if store
        .load_command_projection(&key(id), &command)
        .map_err(persist)?
        .as_ref()
        != Some(&value(&record)?)
    {
        return Err(integrity());
    }
    if store
        .latest_command_id(&key(id))
        .map_err(persist)?
        .as_deref()
        != Some(command.as_str())
    {
        return Err(integrity());
    }
    Ok(Some(record))
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct JobInputPointer {
    revision: u64,
    job_id: Uuid,
    command_id: String,
    workspace_id: Uuid,
    input: DependencyJobInput,
}
pub(crate) fn input_key(workspace: Uuid) -> String {
    format!("workspace.dependency-input.v1.{workspace}")
}
fn request_digest(
    request: &PrepareAssignmentWorkspaceRequest,
    root: &Path,
    input: Option<&DependencyJobInput>,
) -> Result<String> {
    match input {
        None => digest(&(request, root)),
        Some(input) => digest(&("dependency-input-v1", request, root, input)),
    }
}
/// No paths or owner values are reconstructed. The pointer is authenticated by
/// the immutable original job receipt, whose input and workspace were atomic.
pub(crate) fn dependency_input(
    store: &codeswitch_storage::Store,
    workspace: Uuid,
) -> Result<
    Option<(
        WorkspacePreparationView,
        DependencyJobInput,
        Vec<ProjectionGuard>,
    )>,
> {
    let Some(p) = store
        .load_projection(&input_key(workspace))
        .map_err(persist)?
    else {
        return Ok(None);
    };
    let pointer: JobInputPointer = serde_json::from_value(p.value).map_err(persist)?;
    if p.revision != 1
        || pointer.revision != 1
        || pointer.workspace_id != workspace
        || pointer.job_id.is_nil()
        || pointer.command_id.len() > 160
    {
        return Err(integrity());
    }
    let job = load_job(store, pointer.job_id)?.ok_or_else(integrity)?;
    if job.view.workspace_id != workspace
        || job.view.request.command_id != pointer.command_id
        || value(&job.dependency)? != value(&Some(&pointer.input))?
    {
        return Err(integrity());
    }
    let guards = vec![
        ProjectionGuard {
            key: input_key(workspace),
            expected_revision: 1,
        },
        ProjectionGuard {
            key: key(job.view.job_id),
            expected_revision: job.view.revision,
        },
    ];
    Ok(Some((job.view, pointer.input, guards)))
}
pub(crate) fn authenticated_job_input(
    store: &codeswitch_storage::Store,
    expected: &WorkspacePreparationView,
) -> Result<Option<DependencyJobInput>> {
    let job = load_job(store, expected.job_id)?.ok_or_else(integrity)?;
    // A publication pins original immutable preparation, and may precede OwnerEnded.
    let mut a = job.view.clone();
    let mut b = expected.clone();
    for view in [&mut a, &mut b] {
        view.revision = 1;
        view.status = WorkspacePreparationStatus::Pending;
        view.stage = WorkspacePreparationStage::Journaled;
    }
    if value(&a)? != value(&b)? {
        return Err(integrity());
    }
    if let Some(input) = &job.dependency {
        let (_, pointed, _) =
            dependency_input(store, expected.workspace_id)?.ok_or_else(integrity)?;
        if value(input)? != value(&pointed)? {
            return Err(integrity());
        }
    }
    Ok(job.dependency)
}

/// Authenticated immutable job provenance for User policy. This is inert metadata,
/// not a workspace handle, eligibility proof, or execution-owner factory.
pub(crate) struct ToolScopeJob {
    pub view: WorkspacePreparationView,
    pub conversation_id: Uuid,
    pub original_digest: String,
    pub guard: ProjectionGuard,
}
pub(crate) fn authenticated_tool_scope_job(
    store: &codeswitch_storage::Store,
    id: Uuid,
) -> Result<ToolScopeJob> {
    let job = load_job(store, id)?.ok_or_else(integrity)?;
    let proof = store
        .load_command_evidence(&key(id), &job.view.request.command_id)
        .map_err(persist)?
        .ok_or_else(integrity)?;
    let original: JobRecord = serde_json::from_value(proof.projection.clone()).map_err(persist)?;
    if proof.result.revision != 1
        || original.view.revision != 1
        || proof.events.len() != 1
        || proof.events[0].kind != "workspacePreparationCreated"
        || proof.events[0].project_id != job.view.project_id.to_string()
        || proof.events[0].payload != event(&original, "workspacePreparationCreated").payload
        || proof.events[0].sequence == 0
        || Uuid::parse_str(&proof.events[0].id)
            .ok()
            .is_none_or(|v| v.is_nil())
    {
        return Err(integrity());
    }
    Ok(ToolScopeJob {
        conversation_id: job.conversation_id,
        original_digest: digest(&proof.projection)?,
        guard: ProjectionGuard {
            key: key(id),
            expected_revision: job.view.revision,
        },
        view: job.view,
    })
}
