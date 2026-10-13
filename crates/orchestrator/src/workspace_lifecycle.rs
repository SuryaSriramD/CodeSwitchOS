//! Durable exclusion between workspace lifecycle effects and every unreleased writer reservation.
//! External work never holds the SQL dispatch gate. Records and paths are not execution authority.
#[cfg(test)]
use crate::execution::LeaseState;
use crate::{
    capture_archive::CaptureArchiveService,
    execution::{self, CoreSession, ExecutionAuthority, PhysicalScope},
    managed_workspace::{ManagedWorkspaceExecution, WorkspaceBinding},
    Error, Result,
};
use codeswitch_storage::{
    CommitInventory, InventoryAttribution, InventoryOwnership, InventoryResource,
    InventoryResourceKind, NewEvent, ProjectionGuard, ProjectionUpdate, Store,
    WorkspaceLifecycleGuard,
};
use codeswitch_workspace::VolumeOperationOptions;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicBool, Ordering},
};
use uuid::Uuid;

#[path = "workspace_lifecycle_boot.rs"]
mod boot;
#[path = "workspace_lifecycle_origin.rs"]
mod origin;
#[path = "workspace_lifecycle_recovery.rs"]
mod recovery;
pub use boot::BootSession;
pub use origin::{
    BootChangeObservation, KnownServiceTarget, LifecycleHelperScope, LifecycleOrigin,
    MutationOrigin, TargetRecordProvenance,
};
pub use recovery::{
    CancelUnstartedLifecycleCommand, LifecycleCancellationReceipt, LifecycleCancellationRecord,
    LifecycleRecoveryAssessment, LifecycleRecoveryState,
};

pub(crate) const KEY: &str = "workspace.lifecycle.v1";
const MAX_ALLOCATIONS: usize = 256;
const MAX_ACTIVE: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum LifecycleTarget {
    Volume { volume_id: Uuid },
    Workspace { workspace_id: Uuid },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LifecycleKind {
    Provision,
    Mount,
    Prepare,
    RecoverStorage,
    RecoverMount,
    RecoverWorkspace,
    Detach,
    ObserveWorkspace,
    RuntimeProbe,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LifecyclePhase {
    Intent,
    Started,
    Uncertain,
    Settled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceAllocation {
    pub binding: WorkspaceBinding,
    pub capture_id: Uuid,
    pub volume_id: Uuid,
    pub volume_uuid: String,
    pub snapshot_id: String,
    pub capture_digest: String,
    pub workspace_scope: PhysicalScope,
    pub volume_scope: PhysicalScope,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveLifecycle {
    pub operation_id: Uuid,
    pub target: LifecycleTarget,
    /// None deliberately excludes all writers until a verified allocation supplies a scope.
    pub scope: Option<PhysicalScope>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceLifecycleSnapshot {
    pub revision: u64,
    pub allocations: BTreeMap<Uuid, WorkspaceAllocation>,
    pub active: BTreeMap<Uuid, ActiveLifecycle>,
}
#[derive(Debug, Clone, Serialize)]
pub struct LifecycleRequest {
    pub command_id: String,
    pub expected_revision: u64,
    pub target: LifecycleTarget,
    pub kind: LifecycleKind,
    /// Digest of the exact trusted service command and configured app root.
    pub operation_digest: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LifecycleRecord {
    pub revision: u64,
    /// Authenticated first-original ownership declaration; absent legacy bytes
    /// remain shared/protected. This is not execution or cleanup authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inventory_version: Option<u8>,
    pub operation_id: Uuid,
    pub target: LifecycleTarget,
    pub kind: LifecycleKind,
    pub phase: LifecyclePhase,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub observation_only: bool,
    /// An earlier helper may still apply effects; ordinary observation cannot clear this fence.
    #[serde(default)]
    pub requires_quiescence: bool,
    pub operation_digest: String,
    pub evidence_digest: Option<String>,
    /// Immutable original dispatch facts; absent legacy records must be quarantined on recovery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<LifecycleOrigin>,
    claim_id: Uuid,
    request_digest: String,
}

/// Trusted wrapper metadata only; not deserializable and not execution/containment authority.
#[derive(Debug, Clone)]
pub(crate) struct ServiceTargetContext {
    pub volume_id: Uuid,
    pub volume_uuid: Option<String>,
    pub app_root: std::path::PathBuf,
}

pub struct WorkspaceLifecycleService<'a> {
    store: &'a Store,
}
/// Current-core, single-use authority to invoke the bound trusted service. No Clone/Deserialize.
/// Drop has no effects: an interrupted intent remains fenced until explicit observation.
pub struct LifecyclePermit<'a> {
    store: &'a Store,
    session: CoreSession,
    record: LifecycleRecord,
    used: AtomicBool,
    liveness: WorkspaceLifecycleGuard<'a>,
}

impl<'a> WorkspaceLifecycleService<'a> {
    pub fn new(store: &'a Store) -> Self {
        Self { store }
    }
    pub fn snapshot(&self) -> Result<WorkspaceLifecycleSnapshot> {
        load(self.store)
    }
    pub(crate) fn validate_core(&self, session: &CoreSession) -> Result<()> {
        current_execution(self.store, session).map(|_| ())
    }
    pub fn operation(&self, id: Uuid) -> Result<Option<LifecycleRecord>> {
        let Some(stored) = self
            .store
            .load_projection(&operation_key(id))
            .map_err(persistence)?
        else {
            return Ok(None);
        };
        let record: LifecycleRecord = serde_json::from_value(stored.value).map_err(persistence)?;
        if record.inventory_version.is_some_and(|version| version != 1)
            || record.revision != stored.revision
            || record.operation_id != id
            || record.claim_id.is_nil()
            || !valid_hash(&record.request_digest)
            || !valid_hash(&record.operation_digest)
        {
            return Err(integrity());
        }
        origin::validate_origin(self.store, &record)?;
        Ok(Some(record))
    }

    /// Allocation identity is derived from a live managed borrow, never renderer paths or JSON.
    pub fn register_allocation(
        &self,
        session: &CoreSession,
        command_id: &str,
        expected_revision: u64,
        capture_id: Uuid,
        workspace: &ManagedWorkspaceExecution<'_>,
        options: &VolumeOperationOptions,
    ) -> Result<WorkspaceLifecycleSnapshot> {
        validate_command(command_id)?;
        if !workspace.belongs_to_store(self.store) {
            return Err(denied("Workspace belongs to another Store"));
        }
        workspace.verify(options)?; // May invoke a bounded native observer; never under the SQL gate.
        let record = CaptureArchiveService::new(self.store)
            .record(capture_id)?
            .ok_or_else(integrity)?;
        if workspace.binding().project_id != record.project_id.to_string()
            || workspace.snapshot_id() != record.snapshot_id
            || workspace.capture_digest() != record.capture_digest
        {
            return Err(denied(
                "Allocation does not match the archived project baseline",
            ));
        }
        let scope = PhysicalScope::observe(workspace.root())?;
        workspace.verify_scope(self.store, workspace.binding(), &scope, options)?;
        let allocation = WorkspaceAllocation {
            binding: workspace.binding().clone(),
            capture_id,
            volume_id: workspace.volume_id(),
            volume_uuid: workspace.volume_uuid().into(),
            snapshot_id: workspace.snapshot_id().into(),
            capture_digest: workspace.capture_digest().into(),
            workspace_scope: scope,
            volume_scope: PhysicalScope::observe(workspace.volume_root())?,
        };
        let mut state = self.snapshot()?;
        check_revision(expected_revision, state.revision)?;
        if state
            .allocations
            .contains_key(&allocation.binding.workspace_id)
            || state.allocations.len() >= MAX_ALLOCATIONS
        {
            return Err(denied(
                "Allocation already exists or registry capacity is exhausted",
            ));
        }
        ensure_unfenced(&state, &allocation.workspace_scope)?;
        let execution = current_execution(self.store, session)?;
        ensure_no_writer(&execution, Some(&allocation.workspace_scope))?;
        let mut guards = workspace.projection_guards().to_vec();
        guards.push(ProjectionGuard {
            key: execution::KEY.into(),
            expected_revision: execution.revision,
        });
        guards.push(ProjectionGuard {
            key: format!("workspace.capture.v1.{capture_id}"),
            expected_revision: record.revision,
        });
        state
            .allocations
            .insert(allocation.binding.workspace_id, allocation);
        state.revision = next_revision(state.revision)?;
        self.store
            .commit_with_inventory(
                KEY,
                expected_revision,
                command_id,
                &value(&state)?,
                &[event("allocationRegistered", &state.revision)?],
                &[],
                &guards,
                &aggregate_inventory(&state)?,
            )
            .map_err(persistence)?;
        Ok(state)
    }

    /// Private bridge from the original retained consumed-input owner. The
    /// common capture stays lineage; exact actual tree is authenticated separately.
    pub(crate) fn register_consumed_allocation(
        &self,
        session: &CoreSession,
        command_id: &str,
        expected_revision: u64,
        capture_id: Uuid,
        workspace: &ManagedWorkspaceExecution<'_>,
        options: &VolumeOperationOptions,
    ) -> Result<WorkspaceLifecycleSnapshot> {
        validate_command(command_id)?;
        if !workspace.belongs_to_store(self.store) {
            return Err(integrity());
        }
        let (consumed, _, _) = crate::managed_workspace::consumption::authenticate(
            self.store,
            workspace.binding().workspace_id,
        )?;
        if consumed.original_capture_id != capture_id
            || command_id != format!("workspace-job-{}-allocation", consumed.job_id)
        {
            return Err(integrity());
        }
        // Historical ACK first. It cannot restore a live owner or bypass Stop.
        if let Some(saved) = self
            .store
            .load_command_evidence(KEY, command_id)
            .map_err(persistence)?
        {
            let old: WorkspaceLifecycleSnapshot =
                serde_json::from_value(saved.projection).map_err(persistence)?;
            let current = self.snapshot()?;
            let original = old
                .allocations
                .get(&workspace.binding().workspace_id)
                .ok_or_else(integrity)?;
            if saved.result.revision != expected_revision.checked_add(1).ok_or_else(integrity)?
                || old.revision != saved.result.revision
                || current
                    .allocations
                    .get(&workspace.binding().workspace_id)
                    .map(value)
                    .transpose()?
                    != Some(value(original)?)
                || original.capture_id != capture_id
                || original.snapshot_id != workspace.snapshot_id()
                || original.capture_digest != workspace.capture_digest()
            {
                return Err(integrity());
            }
            return Ok(current);
        }
        let preflight = workspace.preflight(options)?;
        let scope = PhysicalScope::observe(workspace.root())?;
        let volume_scope = PhysicalScope::observe(workspace.volume_root())?;
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        workspace.verify_scope_current(
            &preflight,
            self.store,
            workspace.binding(),
            &scope,
            options,
        )?;
        let allocation = WorkspaceAllocation {
            binding: workspace.binding().clone(),
            capture_id,
            volume_id: workspace.volume_id(),
            volume_uuid: workspace.volume_uuid().into(),
            snapshot_id: workspace.snapshot_id().into(),
            capture_digest: workspace.capture_digest().into(),
            workspace_scope: scope,
            volume_scope,
        };
        let input = crate::worker_repository_input::authenticate(self.store, &allocation, None)?;
        if input.consumption.is_none() {
            return Err(integrity());
        }
        let mut guards = input.require_current(self.store)?;
        let mut state = self.snapshot()?;
        check_revision(expected_revision, state.revision)?;
        if state
            .allocations
            .contains_key(&allocation.binding.workspace_id)
            || state.allocations.len() >= MAX_ALLOCATIONS
        {
            return Err(integrity());
        }
        ensure_unfenced(&state, &allocation.workspace_scope)?;
        let execution = current_execution(self.store, session)?;
        ensure_no_writer(&execution, Some(&allocation.workspace_scope))?;
        guards.extend(workspace.projection_guards());
        guards.push(ProjectionGuard {
            key: execution::KEY.into(),
            expected_revision: execution.revision,
        });
        state
            .allocations
            .insert(allocation.binding.workspace_id, allocation);
        state.revision = next_revision(state.revision)?;
        let guards = crate::worker_repository_input::unique_guards(guards)?;
        self.store
            .commit_with_inventory_with_dispatch(
                &gate,
                KEY,
                expected_revision,
                command_id,
                &value(&state)?,
                &[event("allocationRegistered", &state.revision)?],
                &[],
                &guards,
                &aggregate_inventory(&state)?,
            )
            .map_err(persistence)?;
        Ok(state)
    }

    pub fn begin(
        &self,
        session: &CoreSession,
        request: &LifecycleRequest,
    ) -> Result<LifecyclePermit<'a>> {
        self.begin_inner(session, request, None, false, None, None)
    }
    /// Explicit recovery obtains observation-only authority. It never recreates the original effect
    /// permit. Production callers must invoke only their read/observe recovery primitive.
    pub fn begin_recovery(
        &self,
        session: &CoreSession,
        request: &LifecycleRequest,
        operation_id: Uuid,
    ) -> Result<LifecyclePermit<'a>> {
        if !matches!(
            request.kind,
            LifecycleKind::RecoverStorage
                | LifecycleKind::RecoverMount
                | LifecycleKind::RecoverWorkspace
                | LifecycleKind::ObserveWorkspace
        ) {
            return Err(denied("Recovery permits can only observe existing effects"));
        }
        self.begin_inner(session, request, Some(operation_id), false, None, None)
    }

    fn begin_inner(
        &self,
        session: &CoreSession,
        request: &LifecycleRequest,
        recovering: Option<Uuid>,
        legacy_uncertainty: bool,
        binding: Option<ServiceCommandBinding>,
        target_context: Option<&ServiceTargetContext>,
    ) -> Result<LifecyclePermit<'a>> {
        validate_command(&request.command_id)?;
        if !valid_hash(&request.operation_digest) {
            return Err(integrity());
        }
        let mut state = self.snapshot()?;
        check_revision(request.expected_revision, state.revision)?;
        let execution = current_execution(self.store, session)?;
        let scope = target_scope(&state, &request.target)?;
        if matches!(
            request.kind,
            LifecycleKind::ObserveWorkspace | LifecycleKind::RuntimeProbe
        ) && (!matches!(request.target, LifecycleTarget::Workspace { .. })
            || scope.is_none()
            || legacy_uncertainty)
        {
            return Err(denied(
                "Workspace observation requires a registered, non-quarantined allocation",
            ));
        }
        ensure_no_writer(&execution, scope.as_ref())?;
        if recovering.is_none() && state.active.len() >= MAX_ACTIVE {
            return Err(denied("Lifecycle operation capacity exhausted"));
        }
        for active in state.active.values() {
            if Some(active.operation_id) == recovering {
                if active.target != request.target {
                    return Err(denied("Recovery target differs from the fenced operation"));
                }
            } else if scopes_overlap(active.scope.as_ref(), scope.as_ref()) {
                return Err(denied(
                    "An overlapping lifecycle operation remains unresolved",
                ));
            }
        }
        let operation_id = recovering.unwrap_or_else(|| operation_id(&request.command_id));
        let liveness = self
            .store
            .workspace_lifecycle_guard(&operation_id.to_string())
            .map_err(persistence)?;
        liveness.validate().map_err(persistence)?;
        let existing = self.operation(operation_id)?;
        let old_revision = existing.as_ref().map_or(0, |record| record.revision);
        if recovering.is_some() {
            if !state.active.contains_key(&operation_id)
                || existing
                    .as_ref()
                    .is_none_or(|r| r.phase == LifecyclePhase::Settled)
            {
                return Err(denied("No unresolved lifecycle effect exists to observe"));
            }
            if !compatible_recovery(
                existing.as_ref().expect("checked record").kind,
                request.kind,
            ) {
                return Err(denied("Recovery belongs to a different lifecycle service"));
            }
        } else if existing.is_some() {
            return Err(denied(
                "Lifecycle command already exists; its effect permit cannot be replayed",
            ));
        }
        let (origin, anchor, mut guards) = origin::build_origin(
            self.store,
            &state,
            session,
            request,
            operation_id,
            existing.as_ref(),
            (legacy_uncertainty, target_context),
        )?;
        if request.kind == LifecycleKind::ObserveWorkspace
            && !matches!(origin, LifecycleOrigin::ObservationOnly { .. })
        {
            return Err(denied(
                "Read-only observation cannot adopt mutation uncertainty",
            ));
        }
        let quarantined = origin.is_quarantined();
        let record = LifecycleRecord {
            revision: next_revision(old_revision)?,
            inventory_version: if existing.as_ref().is_some_and(|old| old.origin.is_some()) {
                existing.as_ref().and_then(|old| old.inventory_version)
            } else {
                Some(1)
            },
            operation_id,
            target: request.target.clone(),
            kind: request.kind,
            phase: LifecyclePhase::Intent,
            core_instance: session.instance(),
            core_generation: session.generation(),
            observation_only: recovering.is_some() || is_recovery(request.kind) || quarantined,
            operation_digest: request.operation_digest.clone(),
            requires_quiescence: quarantined
                || existing.as_ref().is_some_and(|r| {
                    r.requires_quiescence
                        || (!r.observation_only
                            && matches!(
                                r.phase,
                                LifecyclePhase::Started | LifecyclePhase::Uncertain
                            ))
                }),
            evidence_digest: None,
            origin: Some(origin),
            claim_id: Uuid::new_v4(),
            request_digest: digest(&(session.instance(), session.generation(), request))?,
        };
        state.active.insert(
            operation_id,
            ActiveLifecycle {
                operation_id,
                target: request.target.clone(),
                scope,
            },
        );
        let previous = state.revision;
        state.revision = next_revision(state.revision)?;
        let mut updates = vec![ProjectionUpdate {
            key: KEY.into(),
            expected_revision: previous,
            value: value(&state)?,
        }];
        if let Some(anchor) = anchor {
            updates.push(anchor);
        }
        if let Some(binding) = binding {
            if binding.operation_id != operation_id
                || binding.outer_command_id != request.command_id
                || binding.operation_digest != request.operation_digest
                || binding.target != request.target
                || binding.kind != request.kind
            {
                return Err(integrity());
            }
            updates.push(ProjectionUpdate {
                key: service_binding_key(&binding.outer_command_id),
                expected_revision: 0,
                value: value(&binding)?,
            });
        }
        guards.push(ProjectionGuard {
            key: execution::KEY.into(),
            expected_revision: execution.revision,
        });
        let attribution = if existing.as_ref().is_some_and(|old| old.origin.is_some()) {
            original_attribution(self.store, &record)?
        } else {
            fresh_attribution(self.store, &record)?
        };
        let inventory = operation_inventory(&record, attribution, &state, &updates)?;
        self.store
            .commit_with_inventory(
                &operation_key(operation_id),
                old_revision,
                &request.command_id,
                &value(&record)?,
                &[event("lifecycleIntent", &record)?],
                &updates,
                &guards,
                &inventory,
            )
            .map_err(persistence)?;
        Ok(LifecyclePermit {
            store: self.store,
            session: session.clone(),
            record,
            used: AtomicBool::new(false),
            liveness,
        })
    }
}

impl LifecyclePermit<'_> {
    pub fn operation_id(&self) -> Uuid {
        self.record.operation_id
    }
    pub fn observation_only(&self) -> bool {
        self.record.observation_only
    }

    /// Start one provider inspection under its own mutation fence. This is not
    /// a model action or read-only workspace observation; startup may have effects.
    pub(crate) fn start_runtime_probe(&mut self) -> Result<()> {
        if self.record.kind != LifecycleKind::RuntimeProbe
            || self.record.observation_only
            || !matches!(self.record.origin, Some(LifecycleOrigin::Mutation(_)))
            || self.used.swap(true, Ordering::AcqRel)
        {
            return Err(denied(
                "Runtime probe permit is not a fresh mutation intent",
            ));
        }
        self.persist_phase(LifecyclePhase::Started, None)
    }

    /// Current local checks under the caller's dispatch gate. Retains the OS
    /// ownership lock and exact durable fence; no native IO or settlement.
    pub(crate) fn runtime_probe_guards(&self) -> Result<Vec<ProjectionGuard>> {
        self.liveness.validate().map_err(persistence)?;
        let execution = current_execution(self.store, &self.session)?;
        let service = WorkspaceLifecycleService::new(self.store);
        let state = service.snapshot()?;
        let record = service
            .operation(self.operation_id())?
            .ok_or_else(integrity)?;
        let active = state
            .active
            .get(&self.operation_id())
            .ok_or_else(integrity)?;
        if self.record.kind != LifecycleKind::RuntimeProbe
            || !self.used.load(Ordering::Acquire)
            || record.kind != self.record.kind
            || record.phase != LifecyclePhase::Started
            || record.claim_id != self.record.claim_id
            || record.origin != self.record.origin
            || record.core_instance != self.session.instance()
            || record.core_generation != self.session.generation()
            || record.observation_only
            || active.target != record.target
            || active.scope.is_none()
        {
            return Err(denied("Runtime probe lifecycle authority changed"));
        }
        ensure_no_writer(&execution, active.scope.as_ref())?;
        Ok(vec![
            ProjectionGuard {
                key: operation_key(record.operation_id),
                expected_revision: record.revision,
            },
            ProjectionGuard {
                key: KEY.into(),
                expected_revision: state.revision,
            },
            ProjectionGuard {
                key: execution::KEY.into(),
                expected_revision: execution.revision,
            },
        ])
    }

    /// Correlated terminal evidence does not establish descendant quiescence.
    /// Keep the durable fence even when the inspection sequence completed.
    pub(crate) fn finish_runtime_probe_uncertain(&self, evidence_digest: &str) -> Result<()> {
        self.liveness.validate().map_err(persistence)?;
        current_execution(self.store, &self.session)?;
        if !valid_hash(evidence_digest) || self.record.kind != LifecycleKind::RuntimeProbe {
            return Err(integrity());
        }
        let record = WorkspaceLifecycleService::new(self.store)
            .operation(self.operation_id())?
            .ok_or_else(integrity)?;
        if record.phase == LifecyclePhase::Uncertain {
            let command = format!(
                "lifecycle-{}-{}-Uncertain",
                record.operation_id, record.claim_id
            );
            let original = self
                .store
                .load_command_projection(&operation_key(record.operation_id), &command)
                .map_err(persistence)?;
            if record.claim_id != self.record.claim_id
                || record.origin != self.record.origin
                || record.kind != self.record.kind
                || record.core_instance != self.session.instance()
                || record.core_generation != self.session.generation()
                || record.evidence_digest.as_deref() != Some(evidence_digest)
                || original != Some(value(&record)?)
            {
                return Err(integrity());
            }
            return Ok(());
        }
        self.runtime_probe_guards()?;
        self.persist_phase(LifecyclePhase::Uncertain, Some(evidence_digest.into()))
    }

    /// Begin one retained read-only observation. An uncertain start never reissues its IO.
    pub(crate) fn start_observation(&mut self) -> Result<()> {
        self.check_observation_kind()?;
        if self.used.swap(true, Ordering::AcqRel) {
            return Err(denied("Observation permit was already started"));
        }
        self.persist_phase(LifecyclePhase::Started, None)
    }

    /// Local checks only: no native helper or dispatch-gate acquisition. The caller keeps its
    /// short dispatch guard through the guarded evidence commit; this permit retains ownership.
    pub(crate) fn observation_guards(&self) -> Result<Vec<ProjectionGuard>> {
        self.check_observation_kind()?;
        self.liveness.validate().map_err(persistence)?;
        let service = WorkspaceLifecycleService::new(self.store);
        let state = service.snapshot()?;
        let execution = current_execution(self.store, &self.session)?;
        let record = service
            .operation(self.operation_id())?
            .ok_or_else(integrity)?;
        let active = state
            .active
            .get(&self.operation_id())
            .ok_or_else(|| denied("Observation fence is no longer current"))?;
        if !self.used.load(Ordering::Acquire)
            || record.phase != LifecyclePhase::Started
            || record.claim_id != self.record.claim_id
            || record.core_instance != self.session.instance()
            || record.core_generation != self.session.generation()
            || record.origin != self.record.origin
            || record.kind != LifecycleKind::ObserveWorkspace
            || record.requires_quiescence
            || active.target != record.target
            || active.scope.is_none()
        {
            return Err(denied("Observation claim is not current"));
        }
        ensure_no_writer(&execution, active.scope.as_ref())?;
        Ok(vec![
            ProjectionGuard {
                key: operation_key(record.operation_id),
                expected_revision: record.revision,
            },
            ProjectionGuard {
                key: KEY.into(),
                expected_revision: state.revision,
            },
            ProjectionGuard {
                key: execution::KEY.into(),
                expected_revision: execution.revision,
            },
        ])
    }

    /// Settle only after exact observation evidence has committed. Exact same-claim/evidence
    /// retries may acknowledge a committed settlement; they never recreate a permit or read IO.
    pub(crate) fn finish_observation(&self, evidence_digest: &str) -> Result<()> {
        self.check_observation_kind()?;
        self.liveness.validate().map_err(persistence)?;
        current_execution(self.store, &self.session)?;
        if !valid_hash(evidence_digest) {
            return Err(integrity());
        }
        let record = WorkspaceLifecycleService::new(self.store)
            .operation(self.operation_id())?
            .ok_or_else(integrity)?;
        if record.phase == LifecyclePhase::Settled {
            let command = format!(
                "lifecycle-{}-{}-Settled",
                record.operation_id, record.claim_id
            );
            let receipt = self
                .store
                .load_command_projection(&operation_key(record.operation_id), &command)
                .map_err(persistence)?;
            if record.claim_id != self.record.claim_id
                || record.core_instance != self.session.instance()
                || record.core_generation != self.session.generation()
                || record.evidence_digest.as_deref() != Some(evidence_digest)
                || record.origin != self.record.origin
                || receipt != Some(value(&record)?)
            {
                return Err(denied(
                    "Observation settlement differs from the retained claim",
                ));
            }
            return Ok(());
        }
        self.observation_guards()?;
        self.persist_phase(LifecyclePhase::Settled, Some(evidence_digest.into()))
    }

    fn check_observation_kind(&self) -> Result<()> {
        if self.record.kind != LifecycleKind::ObserveWorkspace
            || !self.record.observation_only
            || self.record.requires_quiescence
            || !matches!(
                self.record.origin,
                Some(LifecycleOrigin::ObservationOnly { .. })
            )
        {
            return Err(denied(
                "Only a new read-only workspace observation can retain this permit",
            ));
        }
        Ok(())
    }

    /// Only trusted service wrappers call this. The opaque permit is consumed even if claim fails;
    /// accepted/uncertain effect attempts cannot invoke the callback twice.
    pub(crate) fn perform<T>(
        self,
        operation: impl FnOnce(bool) -> Result<(T, bool, String)>,
    ) -> Result<T> {
        if self.record.kind == LifecycleKind::RuntimeProbe {
            return Err(denied(
                "Runtime probes require their retained owner and cannot settle lifecycle effects",
            ));
        }
        if self.used.swap(true, Ordering::AcqRel) {
            return Err(denied("Lifecycle permit was already consumed"));
        }
        self.persist_phase(LifecyclePhase::Started, None)?;
        self.liveness.validate().map_err(persistence)?;
        let (result, settled, evidence) = operation(self.observation_only())?;
        let settled = settled && !self.record.requires_quiescence;
        if !valid_hash(&evidence) {
            return Err(integrity());
        }
        self.persist_phase(
            if settled {
                LifecyclePhase::Settled
            } else {
                LifecyclePhase::Uncertain
            },
            Some(evidence),
        )?;
        Ok(result)
    }

    fn persist_phase(&self, phase: LifecyclePhase, evidence: Option<String>) -> Result<()> {
        if self.record.kind == LifecycleKind::RuntimeProbe && phase == LifecyclePhase::Settled {
            return Err(denied(
                "Runtime terminal evidence cannot release lifecycle uncertainty",
            ));
        }
        self.liveness.validate().map_err(persistence)?;
        let service = WorkspaceLifecycleService::new(self.store);
        let mut state = service.snapshot()?;
        let execution = current_execution(self.store, &self.session)?;
        let active = state
            .active
            .get(&self.record.operation_id)
            .ok_or_else(|| denied("Lifecycle fence is no longer current"))?;
        ensure_no_writer(&execution, active.scope.as_ref())?;
        let mut record = service
            .operation(self.record.operation_id)?
            .ok_or_else(integrity)?;
        if record.claim_id != self.record.claim_id
            || record.core_instance != self.session.instance()
            || record.core_generation != self.session.generation()
            || record.origin != self.record.origin
            || (phase == LifecyclePhase::Started && record.phase != LifecyclePhase::Intent)
            || (phase != LifecyclePhase::Started && record.phase != LifecyclePhase::Started)
        {
            return Err(denied(
                "Lifecycle operation authority changed or was already consumed",
            ));
        }
        if phase == LifecyclePhase::Started && !record.observation_only {
            let Some(LifecycleOrigin::Mutation(origin)) = &record.origin else {
                return Err(integrity());
            };
            if origin.boot != BootSession::observe()? {
                return Err(denied("The original mutation boot is no longer current"));
            }
        }
        let previous = record.revision;
        record.revision = next_revision(record.revision)?;
        record.phase = phase;
        record.evidence_digest = evidence;
        let mut updates = Vec::new();
        let mut guards = vec![ProjectionGuard {
            key: execution::KEY.into(),
            expected_revision: execution.revision,
        }];
        if phase == LifecyclePhase::Settled {
            state.active.remove(&record.operation_id);
            let revision = state.revision;
            state.revision = next_revision(state.revision)?;
            updates.push(ProjectionUpdate {
                key: KEY.into(),
                expected_revision: revision,
                value: value(&state)?,
            });
        } else {
            guards.push(ProjectionGuard {
                key: KEY.into(),
                expected_revision: state.revision,
            });
        }
        let inventory = operation_inventory(
            &record,
            original_attribution(self.store, &record)?,
            &state,
            &updates,
        )?;
        self.store
            .commit_with_inventory(
                &operation_key(record.operation_id),
                previous,
                &format!(
                    "lifecycle-{}-{}-{phase:?}",
                    record.operation_id, record.claim_id
                ),
                &value(&record)?,
                &[event("lifecycleObserved", &record)?],
                &updates,
                &guards,
                &inventory,
            )
            .map_err(persistence)?;
        Ok(())
    }
}

fn application_attribution() -> InventoryAttribution {
    InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    }
}
fn native_reference(identity: String) -> InventoryResource {
    InventoryResource {
        kind: InventoryResourceKind::ManagedResource,
        identity,
        bytes: None,
    }
}
// The global registry spans up to 256 allocations. It remains application-owned
// and protected; project ownership's 64-project limit must not constrain it.
fn aggregate_attribution(state: &WorkspaceLifecycleSnapshot) -> Result<InventoryAttribution> {
    if state.allocations.len() > MAX_ALLOCATIONS {
        return Err(integrity());
    }
    let mut attribution = application_attribution();
    for (id, allocation) in &state.allocations {
        if id.is_nil() || allocation.binding.workspace_id != *id {
            return Err(integrity());
        }
        attribution.resources.push(native_reference(format!(
            "workspace.managed.repository.v1:{id}"
        )));
    }
    Ok(attribution)
}
fn aggregate_inventory(state: &WorkspaceLifecycleSnapshot) -> Result<CommitInventory> {
    let attribution = aggregate_attribution(state)?;
    Ok(CommitInventory {
        primary: attribution.clone(),
        command: attribution,
        events: vec![application_attribution()],
        companions: Default::default(),
    })
}
fn shared_operation_attribution(record: &LifecycleRecord) -> InventoryAttribution {
    let mut attribution = application_attribution();
    let target = match record.target {
        LifecycleTarget::Workspace { workspace_id } => {
            format!("workspace.managed.repository.v1:{workspace_id}")
        }
        LifecycleTarget::Volume { volume_id } => format!("workspace.storage.volume.v1:{volume_id}"),
    };
    attribution.resources.push(native_reference(target));
    if let Some(LifecycleOrigin::Mutation(origin)) = &record.origin {
        for reference in &origin.target_records {
            if !attribution
                .resources
                .iter()
                .any(|r| r.identity == reference.key)
            {
                attribution
                    .resources
                    .push(native_reference(reference.key.clone()));
            }
        }
    }
    attribution
}
fn fresh_attribution(store: &Store, record: &LifecycleRecord) -> Result<InventoryAttribution> {
    let mut attribution = shared_operation_attribution(record);
    let (LifecycleTarget::Workspace { workspace_id }, Some(LifecycleOrigin::Mutation(origin))) =
        (&record.target, &record.origin)
    else {
        return Ok(attribution);
    };
    let name = format!("workspace.managed.repository.v1:{workspace_id}");
    let Some(reference) = origin.target_records.iter().find(|r| r.key == name) else {
        return Ok(attribution);
    };
    // The locator alone proves nothing. Only an authenticated exact original
    // matching the retained first-target revision and digest supplies scope.
    let original = match store.authenticated_latest_projection(&name) {
        Ok(Some(original)) => original,
        Ok(None) | Err(codeswitch_storage::Error::IntegrityFailed) => return Ok(attribution),
        Err(error) => return Err(persistence(error)),
    };
    if original.result.revision != reference.revision
        || digest(&original.projection)? != reference.digest
    {
        return Ok(attribution);
    }
    attribution.ownership = store
        .read_workspace_lifecycle_repository_origin(
            *workspace_id,
            &original.command_id,
            reference.revision,
            &reference.digest,
        )
        .map_err(persistence)?;
    Ok(attribution)
}
fn original_attribution(store: &Store, record: &LifecycleRecord) -> Result<InventoryAttribution> {
    let command = match record.origin.as_ref().ok_or_else(integrity)? {
        LifecycleOrigin::Mutation(origin) => &origin.command_id,
        LifecycleOrigin::LegacyQuarantined { command_id, .. }
        | LifecycleOrigin::ObservationOnly { command_id, .. } => command_id,
    };
    let original = store
        .read_workspace_lifecycle_original_inventory(record.operation_id, command)
        .map_err(persistence)?
        .ok_or_else(integrity)?;
    let first: LifecycleRecord =
        serde_json::from_value(original.evidence.projection).map_err(persistence)?;
    if first.origin != record.origin
        || first.target != record.target
        || first.inventory_version != record.inventory_version
    {
        return Err(integrity());
    }
    match original.inventory {
        Some(inventory) => {
            let mut expected = shared_operation_attribution(&first);
            expected.ownership = inventory.primary.ownership.clone();
            if inventory.primary != expected
                || (expected.ownership.application && !expected.ownership.projects.is_empty())
                || (!expected.ownership.application && expected.ownership.projects.len() != 1)
                || (matches!(first.target, LifecycleTarget::Volume { .. })
                    && !expected.ownership.application)
            {
                return Err(integrity());
            }
            Ok(expected)
        }
        None if record.inventory_version.is_none() => Ok(shared_operation_attribution(&first)),
        None => Err(integrity()),
    }
}
fn operation_inventory(
    record: &LifecycleRecord,
    attribution: InventoryAttribution,
    state: &WorkspaceLifecycleSnapshot,
    updates: &[ProjectionUpdate],
) -> Result<CommitInventory> {
    let mut inventory = CommitInventory {
        primary: attribution.clone(),
        command: attribution.clone(),
        events: vec![attribution.clone()],
        companions: Default::default(),
    };
    for update in updates {
        let owner = if update.key == KEY {
            aggregate_attribution(state)?
        } else if update.key == operation_key(record.operation_id)
            || update.key == format!("workspace.lifecycle-origin.v1.{}", record.operation_id)
        {
            attribution.clone()
        } else {
            let binding: ServiceCommandBinding =
                serde_json::from_value(update.value.clone()).map_err(persistence)?;
            if update.key != service_binding_key(&binding.outer_command_id)
                || binding.operation_id != record.operation_id
                || binding.target != record.target
            {
                return Err(integrity());
            }
            let identity = match binding.target {
                LifecycleTarget::Workspace { workspace_id } => {
                    format!("workspace.managed.repository.v1:{workspace_id}")
                }
                LifecycleTarget::Volume { volume_id } => {
                    format!("workspace.storage.volume.v1:{volume_id}")
                }
            };
            InventoryAttribution {
                ownership: attribution.ownership.clone(),
                resources: vec![native_reference(identity)],
            }
        };
        inventory.companions.insert(update.key.clone(), owner);
    }
    Ok(inventory)
}

/// Stable metadata correlation for one trusted service command; it is never a replay permit.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServiceCommandBinding {
    revision: u64,
    outer_command_id: String,
    operation_id: Uuid,
    target: LifecycleTarget,
    kind: LifecycleKind,
    operation_digest: String,
}

/// Initial operation ID for a service command. A recovery may instead attach to an existing
/// uncertain operation; `service_operation` resolves that durable mapping after intent commit.
pub fn service_operation_id(
    target: &LifecycleTarget,
    kind: LifecycleKind,
    service_command_id: &str,
) -> Result<Uuid> {
    Ok(operation_id(&service_command_id_for(
        target,
        kind,
        service_command_id,
    )?))
}
impl WorkspaceLifecycleService<'_> {
    /// Historical/current correlation only. Returning a record does not authorize a helper call.
    pub fn service_operation(
        &self,
        target: &LifecycleTarget,
        kind: LifecycleKind,
        service_command_id: &str,
    ) -> Result<Option<LifecycleRecord>> {
        let Some(binding) = self.service_binding(target, kind, service_command_id)? else {
            return Ok(None);
        };
        self.operation(binding.operation_id)?
            .ok_or_else(integrity)
            .map(Some)
    }
    fn service_binding(
        &self,
        target: &LifecycleTarget,
        kind: LifecycleKind,
        service_command_id: &str,
    ) -> Result<Option<ServiceCommandBinding>> {
        let outer_command_id = service_command_id_for(target, kind, service_command_id)?;
        let Some(stored) = self
            .store
            .load_projection(&service_binding_key(&outer_command_id))
            .map_err(persistence)?
        else {
            return Ok(None);
        };
        let binding: ServiceCommandBinding =
            serde_json::from_value(stored.value).map_err(persistence)?;
        if stored.revision != 1
            || binding.revision != 1
            || binding.outer_command_id != outer_command_id
            || binding.target != *target
            || binding.kind != kind
            || binding.operation_id.is_nil()
            || !valid_hash(&binding.operation_digest)
        {
            return Err(integrity());
        }
        let receipt = self
            .store
            .load_command_projection(&operation_key(binding.operation_id), &outer_command_id)
            .map_err(persistence)?
            .ok_or_else(integrity)?;
        let initial: LifecycleRecord = serde_json::from_value(receipt).map_err(persistence)?;
        if initial.operation_id != binding.operation_id
            || initial.target != binding.target
            || initial.kind != binding.kind
            || initial.operation_digest != binding.operation_digest
            || initial.phase != LifecyclePhase::Intent
        {
            return Err(integrity());
        }
        // Also require the live projection's original immutable anchor to remain intact.
        let current = self
            .operation(binding.operation_id)?
            .ok_or_else(integrity)?;
        if current.target != binding.target {
            return Err(integrity());
        }
        Ok(Some(binding))
    }
}

/// Stable replacement for the legacy randomly correlated wrapper. An exact settled receipt retry
/// gets a separate read-only verification permit; unresolved retries only recover observation.
/// The stable binding always retains the original outer operation, including after settlement.
#[cfg(test)]
pub(crate) fn service_permit_for_command<'a>(
    store: &'a Store,
    session: &CoreSession,
    target: LifecycleTarget,
    kind: LifecycleKind,
    service_command_id: &str,
    operation: &impl Serialize,
    legacy_uncertainty: bool,
) -> Result<LifecyclePermit<'a>> {
    service_permit_bound(
        store,
        session,
        target,
        kind,
        service_command_id,
        operation,
        legacy_uncertainty,
        None,
    )
}

/// The context is known trusted-wrapper metadata; an observed UUID may become known after the
/// original command, so only stable configured root/volume ID participate in command identity.
#[allow(clippy::too_many_arguments)]
pub(crate) fn service_permit_for_command_with_target<'a>(
    store: &'a Store,
    session: &CoreSession,
    target: LifecycleTarget,
    kind: LifecycleKind,
    service_command_id: &str,
    operation: &impl Serialize,
    legacy_uncertainty: bool,
    context: &ServiceTargetContext,
) -> Result<LifecyclePermit<'a>> {
    service_permit_bound(
        store,
        session,
        target,
        kind,
        service_command_id,
        operation,
        legacy_uncertainty,
        Some(context),
    )
}

#[allow(clippy::too_many_arguments)]
fn service_permit_bound<'a>(
    store: &'a Store,
    session: &CoreSession,
    target: LifecycleTarget,
    kind: LifecycleKind,
    service_command_id: &str,
    operation: &impl Serialize,
    legacy_uncertainty: bool,
    target_context: Option<&ServiceTargetContext>,
) -> Result<LifecyclePermit<'a>> {
    let service = WorkspaceLifecycleService::new(store);
    current_execution(store, session)?;
    let operation_digest = match target_context {
        Some(context) => {
            origin::validate_target_context(context)?;
            if matches!(&target, LifecycleTarget::Volume { volume_id } if *volume_id != context.volume_id)
            {
                return Err(denied(
                    "Lifecycle target differs from its configured volume",
                ));
            }
            digest(&(operation, context.volume_id, &context.app_root))?
        }
        None => digest(operation)?,
    };
    let state = service.snapshot()?;
    if let Some(binding) = service.service_binding(&target, kind, service_command_id)? {
        if binding.operation_digest != operation_digest {
            return Err(denied(
                "Service command changed its exact operation/configuration",
            ));
        }
        let original = service
            .operation(binding.operation_id)?
            .ok_or_else(integrity)?;
        origin::validate_repeated_target(&original, target_context)?;
        let request = LifecycleRequest {
            command_id: format!("lifecycle-observe-{}", Uuid::new_v4()),
            expected_revision: state.revision,
            target,
            kind: recovery_kind(kind),
            operation_digest,
        };
        return if original.phase == LifecyclePhase::Settled && !original.requires_quiescence {
            // Completed native effects remain historical. The new permit can only re-observe;
            // the original binding and settled operation cannot be overwritten by this attempt.
            service.begin_inner(session, &request, None, false, None, target_context)
        } else {
            service.begin_inner(
                session,
                &request,
                Some(original.operation_id),
                false,
                None,
                target_context,
            )
        };
    }
    let outer_command_id = service_command_id_for(&target, kind, service_command_id)?;
    let recovering = if is_recovery(kind) {
        state
            .active
            .values()
            .find(|active| active.target == target)
            .map(|active| active.operation_id)
    } else {
        None
    };
    let id = recovering.unwrap_or_else(|| operation_id(&outer_command_id));
    let request = LifecycleRequest {
        command_id: outer_command_id.clone(),
        expected_revision: state.revision,
        target: target.clone(),
        kind,
        operation_digest: operation_digest.clone(),
    };
    let binding = ServiceCommandBinding {
        revision: 1,
        outer_command_id,
        operation_id: id,
        target,
        kind,
        operation_digest,
    };
    service.begin_inner(
        session,
        &request,
        recovering,
        legacy_uncertainty,
        Some(binding),
        target_context,
    )
}
fn service_command_id_for(
    target: &LifecycleTarget,
    kind: LifecycleKind,
    command: &str,
) -> Result<String> {
    validate_command(command)?;
    if matches!(target, LifecycleTarget::Volume { volume_id } if volume_id.is_nil())
        || matches!(target, LifecycleTarget::Workspace { workspace_id } if workspace_id.is_nil())
    {
        return Err(integrity());
    }
    // Recover/provision share a family so reusing an inner command with a changed kind conflicts.
    let family = match kind {
        LifecycleKind::Provision | LifecycleKind::RecoverStorage => "storage",
        LifecycleKind::Mount | LifecycleKind::Detach | LifecycleKind::RecoverMount => "mount",
        LifecycleKind::Prepare | LifecycleKind::RecoverWorkspace => "prepare",
        LifecycleKind::ObserveWorkspace => "observation",
        LifecycleKind::RuntimeProbe => "runtime-probe",
    };
    Ok(format!(
        "lifecycle-service-{}",
        digest(&(family, target, command))?
    ))
}
fn service_binding_key(command: &str) -> String {
    format!("workspace.lifecycle-command.v1.{}", operation_id(command))
}
fn recovery_kind(kind: LifecycleKind) -> LifecycleKind {
    match kind {
        LifecycleKind::Provision | LifecycleKind::RecoverStorage => LifecycleKind::RecoverStorage,
        LifecycleKind::Mount | LifecycleKind::Detach | LifecycleKind::RecoverMount => {
            LifecycleKind::RecoverMount
        }
        LifecycleKind::Prepare | LifecycleKind::RecoverWorkspace => LifecycleKind::RecoverWorkspace,
        LifecycleKind::ObserveWorkspace => LifecycleKind::ObserveWorkspace,
        LifecycleKind::RuntimeProbe => LifecycleKind::RuntimeProbe,
    }
}

fn is_recovery(kind: LifecycleKind) -> bool {
    matches!(
        kind,
        LifecycleKind::RecoverStorage
            | LifecycleKind::RecoverMount
            | LifecycleKind::RecoverWorkspace
            | LifecycleKind::ObserveWorkspace
    )
}
fn compatible_recovery(original: LifecycleKind, recovery: LifecycleKind) -> bool {
    matches!(
        (original, recovery),
        (
            LifecycleKind::Provision | LifecycleKind::RecoverStorage,
            LifecycleKind::RecoverStorage
        ) | (
            LifecycleKind::Mount | LifecycleKind::Detach | LifecycleKind::RecoverMount,
            LifecycleKind::RecoverMount
        ) | (
            LifecycleKind::Prepare | LifecycleKind::RecoverWorkspace,
            LifecycleKind::RecoverWorkspace
        ) | (
            LifecycleKind::ObserveWorkspace,
            LifecycleKind::ObserveWorkspace
        )
    )
}

pub(crate) fn writer_guard(store: &Store, scope: &PhysicalScope) -> Result<ProjectionGuard> {
    let state = load(store)?;
    ensure_unfenced(&state, scope)?;
    Ok(ProjectionGuard {
        key: KEY.into(),
        expected_revision: state.revision,
    })
}
fn ensure_unfenced(state: &WorkspaceLifecycleSnapshot, scope: &PhysicalScope) -> Result<()> {
    for active in state.active.values() {
        if let Some(held) = &active.scope {
            held.verify()?;
        }
        if scopes_overlap(active.scope.as_ref(), Some(scope)) {
            return Err(denied("Workspace lifecycle intent excludes this writer"));
        }
    }
    Ok(())
}
fn ensure_no_writer(
    execution: &execution::ExecutionSnapshot,
    scope: Option<&PhysicalScope>,
) -> Result<()> {
    for lease in execution.unreleased_writer_leases() {
        lease.scope.verify()?;
        if scopes_overlap(scope, Some(&lease.scope)) {
            return Err(denied(
                "An unreleased writer excludes this lifecycle operation",
            ));
        }
    }
    Ok(())
}
fn scopes_overlap(a: Option<&PhysicalScope>, b: Option<&PhysicalScope>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => {
            a.canonical_path.starts_with(&b.canonical_path)
                || b.canonical_path.starts_with(&a.canonical_path)
                || a.ancestors.contains(&b.identity)
                || b.ancestors.contains(&a.identity)
        }
        _ => true,
    }
}
fn target_scope(
    state: &WorkspaceLifecycleSnapshot,
    target: &LifecycleTarget,
) -> Result<Option<PhysicalScope>> {
    let scope = match target {
        LifecycleTarget::Workspace { workspace_id } if !workspace_id.is_nil() => state
            .allocations
            .get(workspace_id)
            .map(|a| a.workspace_scope.clone()),
        LifecycleTarget::Volume { volume_id } if !volume_id.is_nil() => {
            let mut found = state
                .allocations
                .values()
                .filter(|a| a.volume_id == *volume_id);
            let scope = found.next().map(|a| a.volume_scope.clone());
            if found.any(|a| Some(&a.volume_scope) != scope.as_ref()) {
                return Err(integrity());
            }
            scope
        }
        _ => return Err(denied("Lifecycle identity is missing")),
    };
    if let Some(scope) = &scope {
        scope.verify()?;
    }
    Ok(scope)
}
fn load(store: &Store) -> Result<WorkspaceLifecycleSnapshot> {
    let Some(record) = store.load_projection(KEY).map_err(persistence)? else {
        return Ok(WorkspaceLifecycleSnapshot::default());
    };
    let state: WorkspaceLifecycleSnapshot =
        serde_json::from_value(record.value).map_err(persistence)?;
    if state.revision != record.revision
        || state.allocations.len() > MAX_ALLOCATIONS
        || state.active.len() > MAX_ACTIVE
        || state
            .active
            .iter()
            .any(|(id, active)| id.is_nil() || *id != active.operation_id)
        || state
            .allocations
            .iter()
            .any(|(id, allocation)| id.is_nil() || *id != allocation.binding.workspace_id)
    {
        return Err(integrity());
    }
    Ok(state)
}
fn current_execution(store: &Store, session: &CoreSession) -> Result<execution::ExecutionSnapshot> {
    let state = ExecutionAuthority::new(store).snapshot()?;
    if state.core_instance != Some(session.instance())
        || state.core_generation != session.generation()
    {
        return Err(denied("Lifecycle core was superseded"));
    }
    Ok(state)
}
pub(crate) fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persistence)?)
    ))
}
pub(crate) fn operation_id(command: &str) -> Uuid {
    let hash = Sha256::digest(format!("CodeSwitchOS/lifecycle/v1/{command}"));
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash[..16]);
    Uuid::from_bytes(bytes)
}
fn operation_key(id: Uuid) -> String {
    format!("workspace.lifecycle-operation.v1.{id}")
}
fn value(value: &impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(persistence)
}
fn event(kind: &str, value_: &impl Serialize) -> Result<NewEvent> {
    Ok(NewEvent::new("application:workspace", kind, value(value_)?))
}
fn validate_command(command: &str) -> Result<()> {
    if command.is_empty()
        || command.len() > 128
        || !command
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.:".contains(&c))
    {
        return Err(denied("Invalid lifecycle command identity"));
    }
    Ok(())
}
fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
fn check_revision(expected: u64, actual: u64) -> Result<()> {
    if expected != actual {
        return Err(Error::StaleRevision { expected, actual });
    }
    Ok(())
}
fn denied(message: &str) -> Error {
    Error::Permission(message.into())
}
fn integrity() -> Error {
    Error::Persistence("Workspace lifecycle records are inconsistent".into())
}
fn persistence(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}

#[cfg(test)]
#[path = "workspace_lifecycle_tests.rs"]
mod tests;

fn next_revision(revision: u64) -> Result<u64> {
    revision.checked_add(1).ok_or_else(integrity)
}
