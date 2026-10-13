//! Original first-use dependency repository owner. Saved evidence is not a live
//! owner; this module never reconstructs one from a receipt, path or descriptor.
use super::preparation::{authenticate_settlement, enrollment_snapshot, Budget};
use super::*;
use crate::{
    artifact_dependencies::{self, DependencyJobInput},
    execution::{CoreSession, ExecutionAuthority},
    project_checks::CheckSource,
    worker_artifact::AuthenticatedArtifactSnapshot,
    workspace_jobs::WorkspacePreparationView,
    workspace_lifecycle::{
        self, LifecycleKind, LifecyclePhase, LifecycleRecord, LifecycleTarget,
        WorkspaceLifecycleService,
    },
};
use codeswitch_storage::{BlobStore, ProjectionUpdate};
use codeswitch_workspace::{
    RetainedDependencySnapshotMaterializer, SnapshotMaterializationObservation,
    SnapshotMaterializationPolicy, SnapshotMaterializationRetention, VolumeCancellation,
};
use std::sync::Arc;
pub(crate) struct ConsumptionBudget(Budget);
impl ConsumptionBudget {
    pub(crate) fn new(options: VolumeOperationOptions) -> Result<Self> {
        Ok(Self(Budget::new(options)?))
    }
    pub(crate) fn options(&self) -> Result<VolumeOperationOptions> {
        self.0.options()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArtifactConsumptionPhase {
    Intent,
    SourceAuthenticated,
    PreparationEntering,
    PreparedEvidence,
    Prepared,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactConsumptionPin {
    pub job_id: Uuid,
    pub workspace_id: Uuid,
    pub revision: u64,
    pub command_id: String,
    pub record_digest: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactConsumptionRecord {
    pub revision: u64,
    pub job_id: Uuid,
    pub workspace_id: Uuid,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub(crate) input: DependencyJobInput,
    pub original_capture_id: Uuid,
    pub original_snapshot_id: String,
    pub original_capture_digest: String,
    pub destination: MountSnapshot,
    pub policy: SnapshotMaterializationPolicy,
    pub lifecycle_operation_id: Uuid,
    pub phase: ArtifactConsumptionPhase,
    pub observation: Option<SnapshotMaterializationObservation>,
    pub repository: Option<ManagedWorkspaceSnapshot>,
    pub settlement: Option<LifecycleRecord>,
    pub execution_available: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Journal {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inventory_version: Option<u32>,
    nonce: Uuid,
    record: ArtifactConsumptionRecord,
}
struct Pending {
    journal: Journal,
    guards: Vec<ProjectionGuard>,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactConsumptionProgress {
    pub record: Option<ArtifactConsumptionRecord>,
    pub persistence_pending: bool,
    pub history_only: bool,
    pub reconciliation_required: bool,
    pub retention: Option<SnapshotMaterializationRetention>,
    pub execution_available: bool,
}
/// Exists only inside the owning job callback. It borrows the original mounted
/// volume, retains app-lock/partial filesystem state and keeps exact pending SQL.
/// A callback can inspect/retry an error without dropping this owner. Drop does
/// not clean, detach, release a writer or turn history into resumable handles.
pub struct DependencyWorkspaceOwner<'store, 'volume, M: HeldWorkspaceMount> {
    coordinator: &'store CoordinatorService,
    core: CoreSession,
    job: WorkspacePreparationView,
    input: DependencyJobInput,
    volume: &'volume ManagedVolume<'store, M>,
    blobs: &'store BlobStore,
    _keepalive: Arc<dyn Send + Sync>,
    budget: Option<Budget>,
    stop: VolumeCancellation,
    nonce: Uuid,
    journal: Option<Journal>,
    pending: Option<Pending>,
    decoded: Option<AuthenticatedArtifactSnapshot>,
    materializer: Option<RetainedDependencySnapshotMaterializer>,
    prepared: Option<PreparedWorkspace<'volume, M>>,
    attempted: bool,
    failed: bool,
    historical: bool,
    complete: bool,
}
/// Nonexecution borrow of resources still held by the original owner. It does
/// not validate current input, inspect files, prove quiescence, or allow a writer.
/// No constructor from records, Clone, Deserialize, paths or descriptor access.
/// ```compile_fail
/// use codeswitch_orchestrator::managed_workspace::{HeldWorkspaceMount, consumption::{DependencyWorkspaceOwner, DependencyWorkspaceRetention}};
/// fn escape<'a, 'b, M: HeldWorkspaceMount>(owner: &DependencyWorkspaceOwner<'a, 'b, M>) -> DependencyWorkspaceRetention<'static> {
///     owner.retain_nonexecuting().unwrap()
/// }
/// ```
pub struct DependencyWorkspaceRetention<'owner> {
    job: &'owner WorkspacePreparationView,
    _keepalive: &'owner Arc<dyn Send + Sync>,
    _repository: &'owner ManagedWorkspaceSnapshot,
}
impl DependencyWorkspaceRetention<'_> {
    pub fn workspace_id(&self) -> Uuid {
        self.job.workspace_id
    }
    pub fn job_id(&self) -> Uuid {
        self.job.job_id
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactConsumptionHistory {
    pub record: ArtifactConsumptionRecord,
    pub source: CheckSource,
    pub history_only: bool,
    pub execution_available: bool,
}
impl CoordinatorService {
    pub fn artifact_consumption_history(
        &self,
        core: &CoreSession,
        workspace: Uuid,
    ) -> Result<Option<ArtifactConsumptionHistory>> {
        if workspace.is_nil() {
            return Err(invalid());
        }
        let _gate = self.store.dispatch_guard().map_err(persistence)?;
        let execution = ExecutionAuthority::new(&self.store).snapshot()?;
        if execution.core_instance != Some(core.instance())
            || execution.core_generation != core.generation()
        {
            return Err(invalid());
        }
        Ok(
            read(&self.store, workspace)?.map(|(journal, source)| ArtifactConsumptionHistory {
                record: journal.record,
                source,
                history_only: true,
                execution_available: false,
            }),
        )
    }
}
impl<'store, 'volume, M: HeldWorkspaceMount> DependencyWorkspaceOwner<'store, 'volume, M> {
    // Keep each original owner borrow and its lifetime explicit at this private boundary.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        coordinator: &'store CoordinatorService,
        core: &CoreSession,
        job: WorkspacePreparationView,
        input: DependencyJobInput,
        volume: &'volume ManagedVolume<'store, M>,
        blobs: &'store BlobStore,
        budget: ConsumptionBudget,
        keepalive: Arc<dyn Send + Sync>,
    ) -> Result<Self> {
        if !std::ptr::eq(&coordinator.store, volume.store)
            || job.volume_id != volume.snapshot.volume_id
        {
            return Err(invalid());
        }
        let stop = budget.0.options.cancellation.clone();
        Ok(Self {
            coordinator,
            core: core.clone(),
            job,
            input,
            volume,
            blobs,
            _keepalive: keepalive,
            budget: Some(budget.0),
            stop,
            nonce: Uuid::new_v4(),
            journal: None,
            pending: None,
            decoded: None,
            materializer: None,
            prepared: None,
            attempted: false,
            failed: false,
            historical: false,
            complete: false,
        })
    }
    pub fn progress(&self) -> ArtifactConsumptionProgress {
        ArtifactConsumptionProgress {
            record: self.journal.as_ref().map(|j| j.record.clone()),
            persistence_pending: self.pending.is_some(),
            history_only: self.historical,
            reconciliation_required: self.failed && self.attempted,
            retention: self
                .materializer
                .as_ref()
                .map(RetainedDependencySnapshotMaterializer::retention),
            execution_available: false,
        }
    }
    pub fn request_stop(&self) {
        self.stop.cancel();
    }
    pub fn advance(&mut self) -> Result<ArtifactConsumptionProgress> {
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.advance_inner()))
                .unwrap_or_else(|_| Err(invalid()));
        if let Err(error) = result {
            // Later exact ACK is allowed, but a possibly-started lifecycle or FS
            // stage can never be replayed. SQL-only retries retain the same owner.
            if !matches!(error, Error::Persistence(_))
                || (self.attempted
                    && self
                        .pending
                        .as_ref()
                        .is_none_or(|p| p.journal.record.revision != 5)
                    && self.journal.as_ref().is_none_or(|j| j.record.revision != 5))
            {
                self.failed = true;
                self.stop.cancel();
            }
            return Err(error);
        }
        Ok(self.progress())
    }
    fn advance_inner(&mut self) -> Result<()> {
        if self.pending.is_some() {
            self.flush()?;
        }
        if self.historical || self.complete {
            return Ok(());
        }
        if self.failed {
            return Err(invalid());
        }
        self.budget()?.check()?;
        match self.journal.as_ref().map(|j| j.record.phase) {
            None => self.reserve(),
            Some(ArtifactConsumptionPhase::Intent) => self.decode(),
            Some(
                ArtifactConsumptionPhase::SourceAuthenticated
                | ArtifactConsumptionPhase::PreparationEntering,
            ) if !self.attempted => self.materialize(),
            Some(ArtifactConsumptionPhase::Prepared) => self.finish(),
            _ => Err(invalid()),
        }
    }
    /// The borrowed workspace cannot outlive this original owner/callback.
    /// It still needs ordinary writer/model qualification and explicit turn approval.
    /// Retain an already-completed original owner after a dependency fence or
    /// Stop. This is intentionally independent of current execution eligibility;
    /// no mutation or cancelled-control reset occurs and history cannot create it.
    pub fn retain_nonexecuting(&self) -> Result<DependencyWorkspaceRetention<'_>> {
        if self.historical || !self.complete {
            return Err(invalid());
        }
        let prepared = self.prepared.as_ref().ok_or_else(invalid)?;
        Ok(DependencyWorkspaceRetention {
            job: &self.job,
            _keepalive: &self._keepalive,
            _repository: prepared.snapshot(),
        })
    }

    pub fn execution(&self) -> Result<ManagedWorkspaceExecution<'_>> {
        if !self.complete
            || self.pending.is_some()
            || self.failed
            || self.historical
            || self.stop.is_cancelled()
        {
            return Err(invalid());
        }
        let options = VolumeOperationOptions {
            cancellation: self.stop.clone(),
            ..VolumeOperationOptions::default()
        };
        let workspace = self.prepared.as_ref().ok_or_else(invalid)?;
        workspace.verify_execution_binding(&options)?;
        let _gate = self
            .coordinator
            .store
            .dispatch_guard()
            .map_err(persistence)?;
        self.current(false)?;
        Ok(ManagedWorkspaceExecution { source: workspace })
    }
    fn budget(&self) -> Result<&Budget> {
        self.budget.as_ref().ok_or_else(invalid)
    }
    fn current(&self, preparation: bool) -> Result<Vec<ProjectionGuard>> {
        if preparation {
            self.budget()?.check()?;
        }
        if self.stop.is_cancelled() {
            return Err(artifact_dependencies::stale());
        }
        let execution = ExecutionAuthority::new(&self.coordinator.store).snapshot()?;
        if execution.core_instance != Some(self.core.instance())
            || execution.core_generation != self.core.generation()
        {
            return Err(invalid());
        }
        let (job, original, mut guards) = crate::workspace_jobs::dependency_input(
            &self.coordinator.store,
            self.job.workspace_id,
        )?
        .ok_or_else(invalid)?;
        if job.job_id != self.job.job_id
            || job.project_id != self.input.scope.selection.expected_project_id
            || job.project_id != self.job.project_id
            || value(&original)? != value(&self.input)?
        {
            return Err(invalid());
        }
        let (current, more) = artifact_dependencies::current_selection(
            &self.coordinator.store,
            &self.input.scope,
            &self.input.selected,
        )?;
        if value(&current)? != value(&self.input)? {
            return Err(invalid());
        }
        guards.extend(more);
        match (
            &self.journal,
            read(&self.coordinator.store, self.job.workspace_id)?,
        ) {
            (None, None) => {}
            (Some(a), Some((b, _))) if value(a)? == value(&b)? => {}
            _ => return Err(invalid()),
        }
        if let Some(journal) = &self.journal {
            if journal.record.phase == ArtifactConsumptionPhase::Prepared {
                require_current_repository(&self.coordinator.store, &journal.record)?;
            }
        }
        let options = if preparation {
            self.budget()?.options()?
        } else {
            VolumeOperationOptions {
                cancellation: self.stop.clone(),
                ..VolumeOperationOptions::default()
            }
        };
        self.volume.verify_current(&options)?;
        guards.extend(self.volume.guards());
        guards.push(ProjectionGuard {
            key: crate::execution::KEY.into(),
            expected_revision: execution.revision,
        });
        crate::worker_repository_input::unique_guards(guards)
    }
    fn reserve(&mut self) -> Result<()> {
        self.coordinator
            .assignment_workspaces()
            .begin_dependency_preparation(&self.core, self.job.job_id)?;
        let store = &self.coordinator.store;
        let _gate = store.dispatch_guard().map_err(persistence)?;
        if let Some((prior, _)) = read(store, self.job.workspace_id)? {
            if prior.record.job_id != self.job.job_id
                || value(&prior.record.input)? != value(&self.input)?
                || prior.record.destination != self.volume.snapshot
            {
                return Err(invalid());
            }
            self.journal = Some(prior);
            self.historical = true;
            return Ok(());
        }
        let guards = self.current(true)?;
        let enrollment = enrollment_snapshot(self.volume)?;
        let max_charged_bytes = enrollment
            .size_mib
            .checked_mul(1024 * 1024)
            .and_then(|n| n.checked_sub(64 * 1024 * 1024))
            .ok_or_else(invalid)?
            .min(2 * 1024 * 1024 * 1024);
        let lifecycle_operation_id = workspace_lifecycle::service_operation_id(
            &LifecycleTarget::Workspace {
                workspace_id: self.job.workspace_id,
            },
            LifecycleKind::Prepare,
            &effect_command(self.job.job_id),
        )?;
        let record = ArtifactConsumptionRecord {
            revision: 1,
            job_id: self.job.job_id,
            workspace_id: self.job.workspace_id,
            core_instance: self.core.instance(),
            core_generation: self.core.generation(),
            input: self.input.clone(),
            original_capture_id: self.job.capture_id,
            original_snapshot_id: self.job.snapshot_id.clone(),
            original_capture_digest: self.job.capture_digest.clone(),
            destination: self.volume.snapshot.clone(),
            policy: SnapshotMaterializationPolicy {
                max_charged_bytes,
                minimum_available_reserve_bytes: 64 * 1024 * 1024,
            },
            lifecycle_operation_id,
            phase: ArtifactConsumptionPhase::Intent,
            observation: None,
            repository: None,
            settlement: None,
            execution_available: false,
        };
        self.pending = Some(Pending {
            journal: Journal {
                inventory_version: Some(1),
                nonce: self.nonce,
                record,
            },
            guards,
        });
        drop(_gate);
        self.flush()
    }
    fn decode(&mut self) -> Result<()> {
        self.volume.verify(&self.budget()?.options()?)?;
        {
            let _gate = self
                .coordinator
                .store
                .dispatch_guard()
                .map_err(persistence)?;
            self.current(true)?;
        }
        let decoded = self.coordinator.worker_artifacts().decode_check_input(
            &self.core,
            &self.input.selected.artifact,
            self.blobs,
            &self.stop,
            &|| self.budget()?.check(),
        )?;
        self.decoded = Some(decoded);
        self.stage(
            ArtifactConsumptionPhase::SourceAuthenticated,
            None,
            None,
            None,
        )?;
        self.flush()
    }
    fn materialize(&mut self) -> Result<()> {
        if self.attempted {
            return Err(invalid());
        }
        self.volume.verify(&self.budget()?.options()?)?;
        if self.journal.as_ref().ok_or_else(invalid)?.record.phase
            == ArtifactConsumptionPhase::SourceAuthenticated
        {
            self.stage(
                ArtifactConsumptionPhase::PreparationEntering,
                None,
                None,
                None,
            )?;
            self.flush()?;
        }
        let record = self.journal.as_ref().ok_or_else(invalid)?.record.clone();
        self.materializer = Some(
            RetainedDependencySnapshotMaterializer::from_held_parent(
                &self.volume.root.path,
                self.volume.root.file.as_fd(),
                self.job.workspace_id,
                record.policy,
            )
            .map_err(workspace_error)?,
        );
        self.attempted = true; // before the first lifecycle call, including an unknown ACK
        let permit = workspace_lifecycle::service_permit_for_command_with_target(
            &self.coordinator.store,
            &self.core,
            LifecycleTarget::Workspace {
                workspace_id: self.job.workspace_id,
            },
            LifecycleKind::Prepare,
            &effect_command(self.job.job_id),
            &(&record.input, &record.policy, &record.destination),
            false,
            &workspace_lifecycle::ServiceTargetContext {
                volume_id: self.volume.snapshot.volume_id,
                volume_uuid: self.volume.snapshot.volume_uuid.clone(),
                app_root: self.volume.snapshot.app_owned_root.clone(),
            },
        )?;
        if permit.operation_id() != record.lifecycle_operation_id || permit.observation_only() {
            return Err(invalid());
        }
        permit.perform(|observation_only| {
            if observation_only {
                return Err(invalid());
            }
            #[cfg(test)]
            hooks::BEFORE_EFFECT.with_borrow_mut(|hook| {
                if let Some(hook) = hook.take() {
                    hook();
                }
            });
            let (observed, snapshot) = {
                let _gate = self
                    .coordinator
                    .store
                    .dispatch_guard()
                    .map_err(persistence)?;
                self.current(true)?;
                self.check_overlap()?;
                let options = self.budget()?.options()?;
                let input = self.decoded.as_ref().ok_or_else(invalid)?.snapshot();
                let materializer = self.materializer.as_mut().ok_or_else(invalid)?;
                let observed = materializer
                    .materialize(input, &options)
                    .map_err(workspace_error)?
                    .clone();
                let held = materializer
                    .verified_directory_fd(input, &options)
                    .map_err(workspace_error)?;
                let directory = DirectoryHold::from_held(&observed.repository.root, held)?;
                if directory.device != self.volume.root.device {
                    return Err(invalid());
                }
                let snapshot = ManagedWorkspaceSnapshot {
                    revision: 1,
                    binding: WorkspaceBinding {
                        workspace_id: self.job.workspace_id,
                        project_id: self.job.project_id.to_string(),
                        assignment_id: Some(self.job.request.assignment_id.to_string()),
                        kind: WorkspaceKind::Worker,
                    },
                    volume_id: self.job.volume_id,
                    volume_uuid: self.volume.mount.volume_uuid().into(),
                    snapshot_id: observed.snapshot_id.clone(),
                    capture_digest: observed.capture_digest.clone(),
                    root: observed.repository.root.clone(),
                    phase: WorkspacePhase::VerifiedBaseline,
                    repository: Some(observed.repository.clone()),
                    root_identity: Some(directory.identity.clone()),
                    execution_eligible: false,
                };
                self.prepared = Some(PreparedWorkspace {
                    volume: self.volume,
                    directory,
                    snapshot: snapshot.clone(),
                });
                (observed, snapshot)
            };
            self.volume.verify(&self.budget()?.options()?)?;
            self.stage(
                ArtifactConsumptionPhase::PreparedEvidence,
                Some(observed.clone()),
                Some(snapshot),
                None,
            )?;
            self.flush()?;
            Ok(((), true, digest(&observed)?))
        })?;
        let settled = WorkspaceLifecycleService::new(&self.coordinator.store)
            .service_operation(
                &LifecycleTarget::Workspace {
                    workspace_id: self.job.workspace_id,
                },
                LifecycleKind::Prepare,
                &effect_command(self.job.job_id),
            )?
            .ok_or_else(invalid)?;
        if settled.operation_id != record.lifecycle_operation_id
            || settled.phase != LifecyclePhase::Settled
            || settled.requires_quiescence
        {
            return Err(invalid());
        }
        authenticate_settlement(&self.coordinator.store, &settled)?;
        self.stage(
            ArtifactConsumptionPhase::Prepared,
            None,
            None,
            Some(settled),
        )?;
        self.flush()?;
        self.finish()
    }
    fn check_overlap(&self) -> Result<()> {
        let source = crate::worker_artifact::authenticated_check_input(
            &self.coordinator.store,
            self.input.selected.artifact.artifact_id,
        )?;
        let destination = self
            .volume
            .root
            .path
            .join(format!("worker-input-{}", self.job.workspace_id));
        let scope = &source.record.source.allocation.workspace_scope;
        let parent = crate::execution::PhysicalScope::observe(&self.volume.root.path)?;
        if parent.ancestors.contains(&scope.identity)
            || destination == scope.canonical_path
            || destination.starts_with(&scope.canonical_path)
            || scope.canonical_path.starts_with(&destination)
            || (scope.identity.device == self.volume.root.device
                && scope.identity.inode == self.volume.root.identity.inode)
        {
            return Err(invalid());
        }
        Ok(())
    }
    fn stage(
        &mut self,
        phase: ArtifactConsumptionPhase,
        observation: Option<SnapshotMaterializationObservation>,
        repository: Option<ManagedWorkspaceSnapshot>,
        settlement: Option<LifecycleRecord>,
    ) -> Result<()> {
        let _gate = self
            .coordinator
            .store
            .dispatch_guard()
            .map_err(persistence)?;
        let guards = self.current(true)?;
        let mut journal = self.journal.clone().ok_or_else(invalid)?;
        journal.inventory_version = Some(1);
        journal.record.revision = journal.record.revision.checked_add(1).ok_or_else(invalid)?;
        journal.record.phase = phase;
        if observation.is_some() {
            journal.record.observation = observation;
        }
        if repository.is_some() {
            journal.record.repository = repository;
        }
        if settlement.is_some() {
            journal.record.settlement = settlement;
        }
        validate(&journal)?;
        self.pending = Some(Pending { journal, guards });
        Ok(())
    }
    fn flush(&mut self) -> Result<()> {
        let pending = self.pending.as_ref().ok_or_else(invalid)?;
        let store = &self.coordinator.store;
        let gate = store.dispatch_guard().map_err(persistence)?;
        let command = command(
            pending.journal.record.workspace_id,
            pending.journal.record.revision,
        );
        let expected = value(&pending.journal)?;
        if let Some(saved) = store
            .read_native_artifact_consumption_original(
                self.job.workspace_id,
                pending.journal.record.revision,
            )
            .map_err(persistence)?
        {
            let (head, _) = read(store, self.job.workspace_id)?.ok_or_else(invalid)?;
            if saved.projection != expected || value(&head)? != expected {
                return Err(invalid());
            }
            self.journal = Some(head);
            self.pending = None;
            return Ok(());
        }
        self.current(true)?;
        let updates = if pending.journal.record.revision == 5 {
            vec![ProjectionUpdate {
                key: repository_key(self.job.workspace_id),
                expected_revision: 0,
                value: value(&repository_record(&pending.journal.record)?)?,
            }]
        } else {
            vec![]
        };
        store
            .commit_with_inventory_with_dispatch(
                &gate,
                &key(self.job.workspace_id),
                pending.journal.record.revision - 1,
                &command,
                &expected,
                &[NewEvent::new(
                    domain(self.job.workspace_id),
                    "artifactConsumed",
                    expected.clone(),
                )],
                &updates,
                &pending.guards,
                &consumption_inventory(&pending.journal.record)?,
            )
            .map_err(persistence)?;
        #[cfg(test)]
        if hooks::LOST_ACK.with(|r| {
            if r.get() == pending.journal.record.revision {
                r.set(0);
                true
            } else {
                false
            }
        }) {
            return Err(Error::Persistence("Synthetic consumption ACK lost".into()));
        }
        let (head, _) = read(store, self.job.workspace_id)?.ok_or_else(invalid)?;
        if value(&head)? != expected {
            return Err(invalid());
        }
        self.journal = Some(head);
        self.pending = None;
        Ok(())
    }
    fn finish(&mut self) -> Result<()> {
        self.budget()?.check()?;
        self.materializer
            .as_ref()
            .ok_or_else(invalid)?
            .verify(
                self.decoded.as_ref().ok_or_else(invalid)?.snapshot(),
                &self.budget()?.options()?,
            )
            .map_err(workspace_error)?;
        let workspace = self.prepared.as_ref().ok_or_else(invalid)?;
        let execution =
            workspace.execution_binding(&workspace.snapshot.binding, &self.budget()?.options()?)?;
        self.coordinator
            .assignment_workspaces()
            .finish_dependency_preparation(
                &self.core,
                self.job.job_id,
                &execution,
                &self.budget()?.options()?,
            )?;
        {
            let _gate = self
                .coordinator
                .store
                .dispatch_guard()
                .map_err(persistence)?;
            self.current(true)?;
        }
        self.complete = true;
        // Preparation's one absolute budget is finished, never renewed as a
        // worker-turn timer. Shared Stop remains independently sticky.
        self.budget.take();
        Ok(())
    }
}
// Exact logical provenance from the native job/input already checked by current().
// These refs are not BlobRefs, physical reachability or cleanup authority.
fn consumption_inventory(record: &ArtifactConsumptionRecord) -> Result<CommitInventory> {
    let project = record.input.scope.selection.expected_project_id;
    let source = record.input.artifact_source.workspace_id;
    let artifact = record.input.selected.artifact.artifact_id;
    let volume = record.destination.volume_id;
    if [project, source, artifact, volume, record.workspace_id]
        .iter()
        .any(Uuid::is_nil)
    {
        return Err(invalid());
    }
    let mut attribution = InventoryAttribution::project(project.to_string());
    attribution.resources = [
        format!("worker.artifact.journal.v1.{artifact}"),
        repository_key(source),
        repository_key(record.workspace_id),
        format!("workspace.storage.volume.v1:{volume}"),
    ]
    .into_iter()
    .collect::<std::collections::BTreeSet<_>>()
    .into_iter()
    .map(|identity| InventoryResource {
        kind: InventoryResourceKind::ManagedResource,
        identity,
        bytes: None,
    })
    .collect();
    Ok(CommitInventory {
        primary: attribution.clone(),
        command: attribution.clone(),
        events: vec![attribution.clone()],
        companions: if record.revision == 5 {
            [(
                repository_key(record.workspace_id),
                InventoryAttribution {
                    ownership: attribution.ownership,
                    resources: [
                        repository_key(record.workspace_id),
                        format!("workspace.storage.volume.v1:{volume}"),
                    ]
                    .into_iter()
                    .map(|identity| InventoryResource {
                        kind: InventoryResourceKind::ManagedResource,
                        identity,
                        bytes: None,
                    })
                    .collect(),
                },
            )]
            .into()
        } else {
            Default::default()
        },
    })
}
fn repository_record(
    record: &ArtifactConsumptionRecord,
) -> Result<Record<ManagedWorkspaceSnapshot>> {
    Ok(Record {
        snapshot: record.repository.clone().ok_or_else(invalid)?,
        digest: digest(record)?,
        active_command: None,
    })
}
pub(crate) fn key(workspace: Uuid) -> String {
    format!("artifact.consumption.v1.{workspace}")
}
fn command(workspace: Uuid, revision: u64) -> String {
    format!("artifact-consumption:{workspace}:{revision}")
}
fn domain(workspace: Uuid) -> String {
    format!("artifact-consumption:{workspace}")
}
fn effect_command(job: Uuid) -> String {
    format!("workspace-job-{job}-prepare")
}
pub(crate) fn authenticate(
    store: &Store,
    workspace: Uuid,
) -> Result<(ArtifactConsumptionRecord, CheckSource, Vec<ProjectionGuard>)> {
    let (journal, source, mut guards) = read_with_guards(store, workspace)?.ok_or_else(invalid)?;
    if journal.record.phase != ArtifactConsumptionPhase::Prepared {
        return Err(invalid());
    }
    require_current_repository(store, &journal.record)?;
    guards.push(ProjectionGuard {
        key: key(workspace),
        expected_revision: 5,
    });
    guards.push(ProjectionGuard {
        key: repository_key(workspace),
        expected_revision: 1,
    });
    Ok((journal.record, source, guards))
}
// Positive consumers still require the original repository to be current;
// historical companion authentication never supplies usable execution input.
fn require_current_repository(store: &Store, record: &ArtifactConsumptionRecord) -> Result<()> {
    let current = store
        .load_projection(&repository_key(record.workspace_id))
        .map_err(persistence)?
        .ok_or_else(invalid)?;
    if current.revision != 1 || current.value != value(&repository_record(record)?)? {
        return Err(invalid());
    }
    Ok(())
}
pub(crate) fn pin(record: &ArtifactConsumptionRecord) -> Result<ArtifactConsumptionPin> {
    Ok(ArtifactConsumptionPin {
        job_id: record.job_id,
        workspace_id: record.workspace_id,
        revision: record.revision,
        command_id: command(record.workspace_id, record.revision),
        record_digest: digest(record)?,
    })
}
fn read(store: &Store, workspace: Uuid) -> Result<Option<(Journal, CheckSource)>> {
    Ok(read_with_guards(store, workspace)?.map(|(journal, source, _)| (journal, source)))
}
fn read_with_guards(
    store: &Store,
    workspace: Uuid,
) -> Result<Option<(Journal, CheckSource, Vec<ProjectionGuard>)>> {
    let projection = artifact_dependencies::projection(store, &key(workspace))?;
    // A single bounded read authenticates all five possible originals, including
    // protected witnesses whose public receipt/head has been removed.
    let originals = store
        .read_native_artifact_consumption_originals(workspace)
        .map_err(persistence)?;
    let mut latest = None;
    for (offset, receipt) in originals.into_iter().enumerate() {
        let revision = offset as u64 + 1;
        #[cfg(test)]
        let receipt = if hooks::MISSING_RECEIPT.get() == Some((workspace, revision)) {
            None
        } else {
            receipt
        };
        if let Some(e) = receipt {
            let journal: Journal =
                serde_json::from_value(e.projection.clone()).map_err(persistence)?;
            validate(&journal)?;
            if journal.record.workspace_id != workspace
                || journal.record.revision != revision
                || e.result.revision != revision
                || e.result.duplicate
                || e.events.len() != 1
                || e.events[0].project_id != domain(workspace)
                || e.events[0].kind != "artifactConsumed"
                || e.events[0].payload != e.projection
            {
                return Err(invalid());
            }
            if revision > 1
                && latest
                    .as_ref()
                    .is_none_or(|(old, _): &(Journal, CheckSource)| {
                        old.record.revision + 1 != revision
                            || old.nonce != journal.nonce
                            || immutable(&old.record).ok() != immutable(&journal.record).ok()
                    })
            {
                return Err(invalid());
            }
            if let Some((old, source)) = &latest {
                if source.event_sequence >= e.events[0].sequence
                    || (old.record.observation.is_some()
                        && value(&old.record.observation)? != value(&journal.record.observation)?)
                    || (old.record.repository.is_some()
                        && value(&old.record.repository)? != value(&journal.record.repository)?)
                {
                    return Err(invalid());
                }
            }
            latest = Some((
                journal,
                CheckSource {
                    command_id: command(workspace, revision),
                    event_id: e.events[0].id.clone(),
                    event_sequence: e.events[0].sequence,
                    revision,
                },
            ));
        } else if projection.as_ref().is_some_and(|p| p.revision >= revision) {
            return Err(invalid());
        }
    }
    match (projection, latest) {
        (None, None) => Ok(None),
        (Some(p), Some((journal, source)))
            if p.revision == journal.record.revision && p.value == value(&journal)? =>
        {
            let (job, input, _) =
                crate::workspace_jobs::dependency_input(store, workspace)?.ok_or_else(invalid)?;
            if job.job_id != journal.record.job_id
                || value(&input)? != value(&journal.record.input)?
                || job.capture_id != journal.record.original_capture_id
                || job.snapshot_id != journal.record.original_snapshot_id
                || job.capture_digest != journal.record.original_capture_digest
            {
                return Err(invalid());
            }
            let guards = artifact_dependencies::historical_input(store, &journal.record.input)?;
            if journal.record.revision == 5 {
                // Historical preparation authenticates its exact original
                // companion, independently of today's mutable repository head.
                store
                    .authenticate_native_artifact_consumption_repository_original(
                        workspace,
                        &value(&repository_record(&journal.record)?)?,
                    )
                    .map_err(persistence)?;
                let sequence = authenticate_settlement(
                    store,
                    journal.record.settlement.as_ref().ok_or_else(invalid)?,
                )?;
                if sequence >= source.event_sequence {
                    return Err(invalid());
                }
            }
            Ok(Some((journal, source, guards)))
        }
        _ => Err(invalid()),
    }
}
fn immutable(record: &ArtifactConsumptionRecord) -> Result<serde_json::Value> {
    let mut record = record.clone();
    record.revision = 1;
    record.phase = ArtifactConsumptionPhase::Intent;
    record.observation = None;
    record.repository = None;
    record.settlement = None;
    value(&record)
}
fn validate(journal: &Journal) -> Result<()> {
    artifact_dependencies::bounded(journal, 64 * 1024)?;
    let r = &journal.record;
    let phase = match r.revision {
        1 => ArtifactConsumptionPhase::Intent,
        2 => ArtifactConsumptionPhase::SourceAuthenticated,
        3 => ArtifactConsumptionPhase::PreparationEntering,
        4 => ArtifactConsumptionPhase::PreparedEvidence,
        5 => ArtifactConsumptionPhase::Prepared,
        _ => return Err(invalid()),
    };
    if !matches!(journal.inventory_version, None | Some(1))
        || journal.nonce.is_nil()
        || r.job_id.is_nil()
        || r.workspace_id.is_nil()
        || r.core_instance.is_nil()
        || r.core_generation == 0
        || r.phase != phase
        || r.execution_available
        || r.observation.is_some() != (r.revision >= 4)
        || r.repository.is_some() != (r.revision >= 4)
        || r.settlement.is_some() != (r.revision == 5)
    {
        return Err(invalid());
    }
    if r.lifecycle_operation_id
        != workspace_lifecycle::service_operation_id(
            &LifecycleTarget::Workspace {
                workspace_id: r.workspace_id,
            },
            LifecycleKind::Prepare,
            &effect_command(r.job_id),
        )?
    {
        return Err(invalid());
    }
    if let Some(settled) = &r.settlement {
        if settled.operation_id != r.lifecycle_operation_id
            || settled.kind != LifecycleKind::Prepare
            || settled.target
                != (LifecycleTarget::Workspace {
                    workspace_id: r.workspace_id,
                })
            || settled.phase != LifecyclePhase::Settled
            || settled.requires_quiescence
            || settled.observation_only
            || settled.core_instance != r.core_instance
            || settled.core_generation != r.core_generation
            || settled.evidence_digest.as_deref()
                != Some(digest(r.observation.as_ref().ok_or_else(invalid)?)?.as_str())
        {
            return Err(invalid());
        }
    }
    if let (Some(o), Some(repo)) = (&r.observation, &r.repository) {
        if o.snapshot_id != r.input.selected.artifact.snapshot_id
            || o.capture_digest != r.input.selected.artifact.capture_digest
            || o.execution_available
            || repo.snapshot_id != o.snapshot_id
            || repo.capture_digest != o.capture_digest
            || repo.binding.workspace_id != r.workspace_id
            || repo.binding.project_id != r.input.scope.selection.expected_project_id.to_string()
            || repo.volume_id != r.destination.volume_id
            || repo.root != o.repository.root
            || repo.root
                != r.destination
                    .mount_path
                    .as_ref()
                    .ok_or_else(invalid)?
                    .join(format!("worker-input-{}", r.workspace_id))
            || repo.execution_eligible
        {
            return Err(invalid());
        }
    }
    Ok(())
}
fn invalid() -> Error {
    Error::InvalidState(
        "Original dependency consumption is unavailable, inconsistent or requires reconciliation"
            .into(),
    )
}
fn value(value: &impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(persistence)
}

#[cfg(test)]
pub(crate) mod hooks {
    use std::cell::{Cell, RefCell};
    thread_local! { pub static LOST_ACK: Cell<u64> = const { Cell::new(0) }; pub static MISSING_RECEIPT: Cell<Option<(uuid::Uuid, u64)>> = const { Cell::new(None) }; pub static BEFORE_EFFECT: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) }; }
}
