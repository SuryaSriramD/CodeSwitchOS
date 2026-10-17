//! Original-owner preparation of an authenticated clean integration candidate.
//! Prepared input is neither a captured Snapshot nor execution/review authority.
use super::preparation::{authenticate_settlement, enrollment_snapshot, Budget};
use super::*;
use crate::{
    execution::{CoreSession, ExecutionAuthority, PhysicalScope},
    integration_candidate::{
        self, AuthenticatedIntegrationCandidate, CurrentIntegrationCandidate,
        IntegrationCandidateRecord, IntegrationCandidateRequest,
    },
    plan_desktop::ProductionSelectionRequest,
    project_checks::{CheckProvenance, CheckProvenanceActor, CheckSource},
    workspace_lifecycle::{
        self, LifecycleKind, LifecyclePhase, LifecycleRecord, LifecycleTarget,
        WorkspaceLifecycleService,
    },
};
use codeswitch_storage::{
    BlobStore, CommitInventory, InventoryAttribution, InventoryResource, InventoryResourceKind,
    ProjectionUpdate, WorkspaceLifecycleGuard,
};
use codeswitch_workspace::{
    MergedCheckPhase, MergedSnapshotMaterializationObservation, RetainedMergedSnapshotMaterializer,
    SnapshotMaterializationPolicy, SnapshotMaterializationRetention,
};
use std::sync::Arc;

#[path = "integration_checks.rs"]
pub mod checks;
#[path = "integration_workspace_ledger.rs"]
mod ledger;
use ledger::*;
const MAX_JOURNAL_REVISION: u64 = 5;
const MAX_RECORD_BYTES: usize = 131_072;
const MIN_FREE_RESERVE: u64 = 64 * 1024 * 1024;
const DEFAULT_CHARGE_CAP: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BeginIntegrationWorkspace {
    pub command_id: Uuid,
    pub selection: ProductionSelectionRequest,
    pub expected_project_revision: u64,
    pub expected_team_revision: u64,
    pub candidate_id: Uuid,
    pub expected_candidate_revision: u64,
    pub expected_merge_digest: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IntegrationPreparationPhase {
    Intent,
    SourceAuthenticated,
    PreparationEntering,
    PreparedEvidence,
    Prepared,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IntegrationSpacePolicy {
    pub max_charged_bytes: u64,
    pub minimum_available_reserve_bytes: u64,
}
impl IntegrationSpacePolicy {
    fn native(&self) -> SnapshotMaterializationPolicy {
        SnapshotMaterializationPolicy {
            max_charged_bytes: self.max_charged_bytes,
            minimum_available_reserve_bytes: self.minimum_available_reserve_bytes,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IntegrationWorkspaceRecord {
    pub revision: u64,
    pub workspace_id: Uuid,
    pub command: BeginIntegrationWorkspace,
    pub requested_by: CheckProvenance,
    pub source_candidate: IntegrationCandidateRecord,
    pub source_receipt: CheckSource,
    pub source_scopes: [PhysicalScope; 2],
    pub destination_volume: MountSnapshot,
    pub volume_size_mib: u64,
    pub policy: IntegrationSpacePolicy,
    pub lifecycle_operation_id: Uuid,
    pub phase: IntegrationPreparationPhase,
    pub observation: Option<MergedSnapshotMaterializationObservation>,
    pub lifecycle_settlement: Option<LifecycleRecord>,
    pub execution_available: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationWorkspaceHistory {
    pub record: IntegrationWorkspaceRecord,
    pub source: CheckSource,
    pub history_only: bool,
    pub execution_available: bool,
}
#[derive(Debug)]
pub struct IntegrationWorkspaceProgress {
    pub record: Option<IntegrationWorkspaceRecord>,
    pub historical_only: bool,
    pub persistence_pending: bool,
    pub reconciliation_required: bool,
    pub retention: Option<SnapshotMaterializationRetention>,
    pub execution_available: bool,
}
/// Borrowed input evidence only; no FD, allocation, writer or execution interface.
pub struct HeldIntegrationRepository<'owner> {
    record: &'owner IntegrationWorkspaceRecord,
}
impl HeldIntegrationRepository<'_> {
    pub fn record(&self) -> &IntegrationWorkspaceRecord {
        self.record
    }
    pub fn observation(&self) -> &MergedSnapshotMaterializationObservation {
        self.record
            .observation
            .as_ref()
            .expect("prepared observation")
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Journal {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inventory_version: Option<u32>,
    owner_nonce: Uuid,
    immutable_digest: String,
    record: IntegrationWorkspaceRecord,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CandidateBinding {
    revision: u64,
    project_id: Uuid,
    candidate_id: Uuid,
    command_id: Uuid,
    workspace_id: Uuid,
}
struct Pending {
    journal: Journal,
    guards: Vec<ProjectionGuard>,
    binding: Option<CandidateBinding>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum OwnerState {
    New,
    Active,
    Failed,
    History,
    Complete,
    Checking,
}

/// Original volume, app-lock lifetime, sealed merge, pending records and partial
/// materializer remain held through failures. Drop never cleans or detaches.
pub struct IntegrationWorkspaceOwner<'store, 'volume, M: HeldWorkspaceMount> {
    coordinator: &'store CoordinatorService,
    core: CoreSession,
    command: BeginIntegrationWorkspace,
    workspace_id: Uuid,
    nonce: Uuid,
    volume: &'volume ManagedVolume<'store, M>,
    blobs: &'store BlobStore,
    _keepalive: Arc<dyn Send + Sync>,
    _operation: Option<WorkspaceLifecycleGuard<'store>>,
    budget: Option<Budget>,
    check_phase: Option<MergedCheckPhase>,
    state: OwnerState,
    journal: Option<Journal>,
    pending: Option<Pending>,
    decoded: Option<AuthenticatedIntegrationCandidate>,
    materializer: Option<RetainedMergedSnapshotMaterializer>,
    effect_attempted: bool,
}
impl CoordinatorService {
    /// Separate trusted Rust user action. Does not allocate, unlock or recover a
    /// volume; the caller passes its actual original app-lock keepalive.
    pub fn begin_integration_workspace<'store, 'volume, M: HeldWorkspaceMount>(
        &'store self,
        core: &CoreSession,
        command: &BeginIntegrationWorkspace,
        volume: &'volume ManagedVolume<'store, M>,
        blobs: &'store BlobStore,
        options: VolumeOperationOptions,
        keepalive: Arc<dyn Send + Sync>,
    ) -> Result<IntegrationWorkspaceOwner<'store, 'volume, M>> {
        validate_command(command)?;
        if !std::ptr::eq(&self.store, volume.store) {
            return Err(integrity());
        }
        Ok(IntegrationWorkspaceOwner {
            coordinator: self,
            core: core.clone(),
            command: command.clone(),
            workspace_id: workspace_id(command.selection.expected_project_id, command.candidate_id),
            nonce: Uuid::new_v4(),
            volume,
            blobs,
            _keepalive: keepalive,
            _operation: None,
            budget: Some(Budget::new(options)?),
            check_phase: None,
            state: OwnerState::New,
            journal: None,
            pending: None,
            decoded: None,
            materializer: None,
            effect_attempted: false,
        })
    }
    pub fn integration_workspace_history(
        &self,
        core: &CoreSession,
        project: Uuid,
        candidate: Uuid,
    ) -> Result<Option<IntegrationWorkspaceHistory>> {
        if project.is_nil() || candidate.is_nil() {
            return Err(integrity());
        }
        let _gate = self.store.dispatch_guard().map_err(persistence)?;
        current_core(&self.store, core)?;
        // This also authenticates the originating registered project's candidate.
        self.integration_candidates()
            .preparation_history(core, project, candidate)?;
        let Some(binding) = read_binding(&self.store, project, candidate)? else {
            return Ok(None);
        };
        let (journal, source) =
            read_journal(&self.store, binding.workspace_id)?.ok_or_else(integrity)?;
        Ok(Some(IntegrationWorkspaceHistory {
            record: journal.record,
            source,
            history_only: true,
            execution_available: false,
        }))
    }
}
impl<M: HeldWorkspaceMount> IntegrationWorkspaceOwner<'_, '_, M> {
    fn control_check(&self) -> Result<()> {
        if let Some(phase) = &self.check_phase {
            phase.check().map_err(workspace_error)
        } else {
            self.budget.as_ref().ok_or_else(integrity)?.check()
        }
    }
    fn control_options(&self) -> Result<VolumeOperationOptions> {
        if let Some(phase) = &self.check_phase {
            phase.options().map_err(workspace_error)
        } else {
            self.budget.as_ref().ok_or_else(integrity)?.options()
        }
    }
    fn stop_control(&self) -> codeswitch_workspace::VolumeCancellation {
        if let Some(phase) = &self.check_phase {
            phase.cancellation()
        } else {
            self.budget
                .as_ref()
                .expect("original preparation budget")
                .options
                .cancellation
                .clone()
        }
    }
    pub fn progress(&self) -> IntegrationWorkspaceProgress {
        IntegrationWorkspaceProgress {
            record: self.journal.as_ref().map(|j| j.record.clone()),
            historical_only: self.state == OwnerState::History,
            persistence_pending: self.pending.is_some(),
            reconciliation_required: (self.state == OwnerState::Failed && self.effect_attempted)
                || (self.state == OwnerState::History
                    && self
                        .journal
                        .as_ref()
                        .is_some_and(|j| j.record.phase != IntegrationPreparationPhase::Prepared)),
            retention: self
                .materializer
                .as_ref()
                .map(RetainedMergedSnapshotMaterializer::retention),
            execution_available: false,
        }
    }
    pub fn advance(&mut self) -> Result<IntegrationWorkspaceProgress> {
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.advance_inner()))
                .unwrap_or_else(|_| Err(unavailable("Integration preparation was interrupted")));
        if let Err(error) = result {
            let sql_only = matches!(&error, Error::Persistence(_))
                && self.state != OwnerState::Failed
                && self.pending.as_ref().is_some_and(|p| {
                    (!self.effect_attempted && p.journal.record.revision <= 3)
                        || (p.journal.record.revision == 5
                            && p.journal.record.lifecycle_settlement.is_some())
                });
            if !sql_only {
                self.state = OwnerState::Failed;
                self.stop_control().cancel();
            }
            return Err(error);
        }
        Ok(self.progress())
    }
    fn advance_inner(&mut self) -> Result<()> {
        if self.pending.is_some() {
            self.flush_pending()?;
        }
        if matches!(self.state, OwnerState::History | OwnerState::Complete) {
            return Ok(());
        }
        if matches!(self.state, OwnerState::Failed | OwnerState::Checking) {
            return Err(unavailable("Original preparation requires reconciliation"));
        }
        self.control_check()?;
        match self.journal.as_ref().map(|j| j.record.phase) {
            None => self.reserve(),
            Some(IntegrationPreparationPhase::Intent) => self.decode(),
            Some(IntegrationPreparationPhase::SourceAuthenticated) => self.materialize(),
            Some(IntegrationPreparationPhase::PreparationEntering) if !self.effect_attempted => {
                self.materialize()
            }
            Some(
                IntegrationPreparationPhase::PreparationEntering
                | IntegrationPreparationPhase::PreparedEvidence,
            ) => Err(unavailable(
                "Original materialization outcome requires reconciliation",
            )),
            Some(IntegrationPreparationPhase::Prepared) => {
                self.verify_retained_prepared()?;
                self.state = OwnerState::Complete;
                Ok(())
            }
        }
    }
    pub fn prepared(&self) -> Result<HeldIntegrationRepository<'_>> {
        if self.state != OwnerState::Complete || self.pending.is_some() {
            return Err(unavailable(
                "No retained prepared integration input is available",
            ));
        }
        self.verify_retained_prepared()?;
        Ok(HeldIntegrationRepository {
            record: &self.journal.as_ref().ok_or_else(integrity)?.record,
        })
    }
    fn verify_retained_prepared(&self) -> Result<()> {
        self.control_check()?;
        self.volume.verify(&self.control_options()?)?;
        self.materializer
            .as_ref()
            .ok_or_else(integrity)?
            .verify(
                self.decoded.as_ref().ok_or_else(integrity)?.merge(),
                &self.control_options()?,
            )
            .map_err(workspace_error)?;
        self.check_destination(true)?;
        let _gate = self
            .coordinator
            .store
            .dispatch_guard()
            .map_err(persistence)?;
        self.current_binding(&_gate)?;
        let journal = self.journal.as_ref().ok_or_else(integrity)?;
        if value(&self.read_settlement()?)?
            != value(
                journal
                    .record
                    .lifecycle_settlement
                    .as_ref()
                    .ok_or_else(integrity)?,
            )?
        {
            return Err(integrity());
        }
        Ok(())
    }
    fn reserve(&mut self) -> Result<()> {
        let store = &self.coordinator.store;
        let _gate = store.dispatch_guard().map_err(persistence)?;
        current_core(store, &self.core)?;
        let project = self.command.selection.expected_project_id;
        self.coordinator
            .integration_candidates()
            .preparation_history(&self.core, project, self.command.candidate_id)?;
        if let Some(binding) = read_binding(store, project, self.command.candidate_id)? {
            let (prior, _) = read_journal(store, binding.workspace_id)?.ok_or_else(integrity)?;
            if value(&prior.record.command)? != value(&self.command)?
                || prior.record.destination_volume != self.volume.snapshot
            {
                return Err(integrity());
            }
            self.journal = Some(prior);
            self.state = OwnerState::History;
            return Ok(());
        }
        if read_journal(store, self.workspace_id)?.is_some() {
            return Err(integrity());
        }
        self.volume.verify_current(&self.control_options()?)?;
        let source = integration_candidate::authenticated_preparation_source(
            store,
            project,
            self.command.candidate_id,
        )?;
        let proof = self.proof(&source.record)?;
        let enrollment = enrollment_snapshot(self.volume)?;
        let max_charged_bytes = enrollment
            .size_mib
            .checked_mul(1024 * 1024)
            .and_then(|n| n.checked_sub(MIN_FREE_RESERVE))
            .ok_or_else(integrity)?
            .min(DEFAULT_CHARGE_CAP);
        if max_charged_bytes == 0 {
            return Err(integrity());
        }
        let lifecycle_operation_id = workspace_lifecycle::service_operation_id(
            &LifecycleTarget::Workspace {
                workspace_id: self.workspace_id,
            },
            LifecycleKind::Prepare,
            &effect_command(self.workspace_id),
        )?;
        let record = IntegrationWorkspaceRecord {
            revision: 1,
            workspace_id: self.workspace_id,
            command: self.command.clone(),
            requested_by: CheckProvenance {
                actor: CheckProvenanceActor::User,
                core_instance: self.core.instance(),
                core_generation: self.core.generation(),
            },
            source_candidate: proof.receipt.record,
            source_receipt: proof.receipt.source,
            source_scopes: proof.source_scopes,
            destination_volume: self.volume.snapshot.clone(),
            volume_size_mib: enrollment.size_mib,
            policy: IntegrationSpacePolicy {
                max_charged_bytes,
                minimum_available_reserve_bytes: MIN_FREE_RESERVE,
            },
            lifecycle_operation_id,
            phase: IntegrationPreparationPhase::Intent,
            observation: None,
            lifecycle_settlement: None,
            execution_available: false,
        };
        let journal = Journal {
            inventory_version: Some(1),
            owner_nonce: self.nonce,
            immutable_digest: immutable_digest(&record)?,
            record,
        };
        validate_journal(&journal)?;
        let mut guards = proof.guards;
        guards.extend(self.volume.guards());
        self._operation = Some(
            store
                .workspace_lifecycle_guard(&self.workspace_id.to_string())
                .map_err(persistence)?,
        );
        self.pending = Some(Pending {
            journal,
            guards,
            binding: Some(CandidateBinding {
                revision: 1,
                project_id: project,
                candidate_id: self.command.candidate_id,
                command_id: self.command.command_id,
                workspace_id: self.workspace_id,
            }),
        });
        self.check_destination(false)?;
        drop(_gate);
        self.flush_pending()?;
        self.state = OwnerState::Active;
        Ok(())
    }
    fn proof(&self, record: &IntegrationCandidateRecord) -> Result<CurrentIntegrationCandidate> {
        if record.revision != self.command.expected_candidate_revision
            || record.candidate_id != self.command.candidate_id
            || record.merge_digest != self.command.expected_merge_digest
            || value(&record.request.selection)? != value(&self.command.selection)?
        {
            return Err(integrity());
        }
        let mut current: IntegrationCandidateRequest = record.request.clone();
        current.expected_project_revision = self.command.expected_project_revision;
        current.expected_team_revision = self.command.expected_team_revision;
        self.coordinator
            .integration_candidates()
            .preparation_binding(&self.core, self.command.candidate_id, &current)
    }
    fn decode(&mut self) -> Result<()> {
        self.control_check()?;
        self.volume.verify(&self.control_options()?)?;
        {
            let _gate = self
                .coordinator
                .store
                .dispatch_guard()
                .map_err(persistence)?;
            self.current_binding(&_gate)?;
        }
        let decoded = self.coordinator.integration_candidates().open(
            &self.core,
            self.command.selection.expected_project_id,
            self.command.candidate_id,
            self.blobs,
            &self.stop_control(),
        )?;
        self.control_check()?;
        if value(&decoded.receipt().record)?
            != value(
                &self
                    .journal
                    .as_ref()
                    .ok_or_else(integrity)?
                    .record
                    .source_candidate,
            )?
        {
            return Err(integrity());
        }
        self.decoded = Some(decoded);
        self.stage(IntegrationPreparationPhase::SourceAuthenticated, None, None)?;
        self.flush_pending()
    }
    fn materialize(&mut self) -> Result<()> {
        if self.effect_attempted {
            return Err(unavailable("Materialization cannot be repeated"));
        }
        self.volume.verify(&self.control_options()?)?;
        if self.journal.as_ref().ok_or_else(integrity)?.record.phase
            == IntegrationPreparationPhase::SourceAuthenticated
        {
            self.stage(IntegrationPreparationPhase::PreparationEntering, None, None)?;
            self.flush_pending()?;
        }
        let journal = self.journal.as_ref().ok_or_else(integrity)?.clone();
        self.materializer = Some(
            RetainedMergedSnapshotMaterializer::from_held_parent(
                &self.volume.root.path,
                self.volume.root.file.as_fd(),
                self.workspace_id,
                journal.record.policy.native(),
            )
            .map_err(workspace_error)?,
        );
        self.effect_attempted = true;
        #[cfg(test)]
        hooks::after_entering();
        let permit = workspace_lifecycle::service_permit_for_command_with_target(
            &self.coordinator.store,
            &self.core,
            LifecycleTarget::Workspace {
                workspace_id: self.workspace_id,
            },
            LifecycleKind::Prepare,
            &effect_command(self.workspace_id),
            &(&journal.immutable_digest, &journal.record.policy),
            false,
            &workspace_lifecycle::ServiceTargetContext {
                volume_id: self.volume.snapshot.volume_id,
                volume_uuid: self.volume.snapshot.volume_uuid.clone(),
                app_root: self.volume.snapshot.app_owned_root.clone(),
            },
        )?;
        if permit.operation_id() != journal.record.lifecycle_operation_id
            || permit.observation_only()
        {
            return Err(integrity());
        }
        #[cfg(test)]
        hooks::intent_ack()?;
        permit.perform(|observation_only| {
            if observation_only {
                return Err(integrity());
            }
            #[cfg(test)]
            hooks::effect_entry()?;
            let observed = {
                // Keep current core/plan/source fencing across filesystem-only IO.
                // No Store/native helper callback occurs inside the materializer.
                // Atomic Stop remains independently usable; dispatch waits here.
                let _gate = self
                    .coordinator
                    .store
                    .dispatch_guard()
                    .map_err(persistence)?;
                self.current_binding(&_gate)?;
                self.check_destination(false)?;
                let options = self.control_options()?;
                let merge = self.decoded.as_ref().ok_or_else(integrity)?.merge();
                let observed = self
                    .materializer
                    .as_mut()
                    .ok_or_else(integrity)?
                    .materialize(merge, &options)
                    .map_err(workspace_error)?
                    .clone();
                self.materializer
                    .as_ref()
                    .ok_or_else(integrity)?
                    .verify(merge, &self.control_options()?)
                    .map_err(workspace_error)?;
                self.check_destination(true)?;
                observed
            };
            #[cfg(test)]
            hooks::after_materialize();
            self.volume.verify(&self.control_options()?)?;
            self.stage(
                IntegrationPreparationPhase::PreparedEvidence,
                Some(observed.clone()),
                None,
            )?;
            self.flush_pending()?;
            Ok(((), true, hash(&observed)?))
        })?;
        let settlement = self.read_settlement()?;
        self.stage(
            IntegrationPreparationPhase::Prepared,
            None,
            Some(settlement),
        )?;
        self.flush_pending()?;
        self.verify_retained_prepared()?;
        self.state = OwnerState::Complete;
        Ok(())
    }
    fn current_binding(
        &self,
        gate: &codeswitch_storage::DispatchGuard<'_>,
    ) -> Result<Vec<ProjectionGuard>> {
        Ok(self.current_binding_with_journal(gate)?.0)
    }
    fn current_binding_with_journal<'gate, 'store>(
        &self,
        gate: &'gate codeswitch_storage::DispatchGuard<'store>,
    ) -> Result<(Vec<ProjectionGuard>, Option<BindingReadPass<'gate, 'store>>)> {
        self.control_check()?;
        // Recheck this operation's own durable head and companion before any
        // fresh transition/effect. Retained memory cannot hide projection loss
        // or intact older heads with preserved newer immutable receipts.
        let project = self.command.selection.expected_project_id;
        let binding = read_binding_with_journal(
            &self.coordinator.store,
            gate,
            project,
            self.command.candidate_id,
        )?;
        match (&self.journal, binding.as_ref()) {
            (None, None) => {}
            (Some(expected), Some(binding)) => {
                let (current, _) = binding.history();
                if binding.binding().workspace_id != self.workspace_id
                    || binding.binding().command_id != self.command.command_id
                    || value(current)? != value(expected)?
                {
                    return Err(integrity());
                }
            }
            _ => return Err(integrity()),
        }
        self._operation
            .as_ref()
            .ok_or_else(integrity)?
            .validate()
            .map_err(persistence)?;
        self.volume.verify_current(&self.control_options()?)?;
        enrollment_snapshot(self.volume)?;
        let saved = self
            .journal
            .as_ref()
            .or_else(|| self.pending.as_ref().map(|p| &p.journal))
            .ok_or_else(integrity)?;
        let proof = self.proof(&saved.record.source_candidate)?;
        if saved.owner_nonce != self.nonce
            || value(&proof.receipt.record)? != value(&saved.record.source_candidate)?
            || proof.receipt.source != saved.record.source_receipt
            || proof.source_scopes != saved.record.source_scopes
            || self.volume.snapshot != saved.record.destination_volume
            || saved.record.requested_by.core_instance != self.core.instance()
            || saved.record.requested_by.core_generation != self.core.generation()
        {
            return Err(integrity());
        }
        let mut guards = proof.guards;
        guards.extend(self.volume.guards());
        if binding.is_some() {
            guards.push(ProjectionGuard {
                key: binding_key(project, self.command.candidate_id),
                expected_revision: 1,
            });
        }
        Ok((guards, binding))
    }
    fn check_destination(&self, created: bool) -> Result<()> {
        self.control_check()?;
        let saved = self
            .journal
            .as_ref()
            .or_else(|| self.pending.as_ref().map(|p| &p.journal))
            .ok_or_else(integrity)?;
        let path = self
            .volume
            .root
            .path
            .join(format!("integration-{}", self.workspace_id));
        let parent = PhysicalScope::observe(&self.volume.root.path)?;
        for source in &saved.record.source_scopes {
            // Common ancestors, including one mount parent, are allowed.
            if path.starts_with(&source.canonical_path)
                || source.canonical_path.starts_with(&path)
                || parent.ancestors.contains(&source.identity)
            {
                return Err(integrity());
            }
        }
        if created {
            let actual = PhysicalScope::observe(&path)?;
            let observed = self
                .materializer
                .as_ref()
                .and_then(|m| m.observation())
                .ok_or_else(integrity)?;
            if actual.identity.device != observed.root_identity.device
                || actual.identity.inode != observed.root_identity.inode
            {
                return Err(integrity());
            }
            for source in &saved.record.source_scopes {
                if actual.ancestors.contains(&source.identity)
                    || source.ancestors.contains(&actual.identity)
                {
                    return Err(integrity());
                }
            }
        }
        self.control_check()
    }
    fn stage(
        &mut self,
        phase: IntegrationPreparationPhase,
        observation: Option<MergedSnapshotMaterializationObservation>,
        settlement: Option<LifecycleRecord>,
    ) -> Result<()> {
        if self.pending.is_some() {
            return Err(integrity());
        }
        let _gate = self
            .coordinator
            .store
            .dispatch_guard()
            .map_err(persistence)?;
        let guards = self.current_binding(&_gate)?;
        let mut next = self.journal.as_ref().ok_or_else(integrity)?.clone();
        next.inventory_version = Some(1);
        next.record.revision = next.record.revision.checked_add(1).ok_or_else(integrity)?;
        next.record.phase = phase;
        if observation.is_some() {
            next.record.observation = observation;
        }
        if settlement.is_some() {
            next.record.lifecycle_settlement = settlement;
        }
        validate_journal(&next)?;
        self.pending = Some(Pending {
            journal: next,
            guards,
            binding: None,
        });
        Ok(())
    }
    fn flush_pending(&mut self) -> Result<()> {
        let Some(pending) = self.pending.as_ref() else {
            return Ok(());
        };
        let store = &self.coordinator.store;
        let _gate = store.dispatch_guard().map_err(persistence)?;
        current_core(store, &self.core)?;
        let id = self.workspace_id;
        let revision = pending.journal.record.revision;
        let command = journal_command(id, revision);
        if let Some(e) = store
            .read_native_integration_workspace_original(id, revision)
            .map_err(persistence)?
        {
            let binding = read_binding(
                store,
                self.command.selection.expected_project_id,
                self.command.candidate_id,
            )?
            .ok_or_else(integrity)?;
            if binding.workspace_id != id || binding.command_id != self.command.command_id {
                return Err(integrity());
            }
            let (actual, _) = read_journal(store, id)?.ok_or_else(integrity)?;
            if value(&actual)? != value(&pending.journal)?
                || e.projection != value(&pending.journal)?
            {
                return Err(integrity());
            }
        } else {
            self.control_check()?;
            self.current_binding(&_gate)?;
            validate_journal(&pending.journal)?;
            let mut events = vec![NewEvent::new(
                journal_domain(id),
                "integrationWorkspaceProgress",
                value(&pending.journal)?,
            )];
            let updates = if let Some(b) = &pending.binding {
                if read_binding(store, b.project_id, b.candidate_id)?.is_some() {
                    return Err(integrity());
                }
                events.push(NewEvent::new(
                    binding_domain(b.project_id, b.candidate_id),
                    "integrationWorkspaceBound",
                    value(b)?,
                ));
                vec![ProjectionUpdate {
                    key: binding_key(b.project_id, b.candidate_id),
                    expected_revision: 0,
                    value: value(b)?,
                }]
            } else {
                vec![]
            };
            #[cfg(test)]
            hooks::before_commit(revision)?;
            store
                .commit_with_inventory_with_dispatch(
                    &_gate,
                    &journal_key(id),
                    revision - 1,
                    &command,
                    &value(&pending.journal)?,
                    &events,
                    &updates,
                    &pending.guards,
                    &journal_inventory(&pending.journal)?,
                )
                .map_err(persistence)?;
            #[cfg(test)]
            hooks::after_commit(revision)?;
        }
        self.journal = Some(self.pending.take().ok_or_else(integrity)?.journal);
        Ok(())
    }
    fn read_settlement(&self) -> Result<LifecycleRecord> {
        let record = WorkspaceLifecycleService::new(&self.coordinator.store)
            .service_operation(
                &LifecycleTarget::Workspace {
                    workspace_id: self.workspace_id,
                },
                LifecycleKind::Prepare,
                &effect_command(self.workspace_id),
            )?
            .ok_or_else(integrity)?;
        let expected = self.journal.as_ref().ok_or_else(integrity)?;
        if record.phase != LifecyclePhase::Settled
            || record.requires_quiescence
            || record.observation_only
            || record.operation_id != expected.record.lifecycle_operation_id
            || record.core_instance != self.core.instance()
            || record.core_generation != self.core.generation()
            || record.evidence_digest.as_deref()
                != Some(hash(expected.record.observation.as_ref().ok_or_else(integrity)?)?.as_str())
            || WorkspaceLifecycleService::new(&self.coordinator.store)
                .snapshot()?
                .active
                .contains_key(&record.operation_id)
        {
            return Err(integrity());
        }
        authenticate_settlement(&self.coordinator.store, &record)?;
        Ok(record)
    }
}

#[cfg(test)]
pub(crate) mod hooks {
    use super::*;
    use std::cell::Cell;
    thread_local! {
        pub static JOURNAL_READS: Cell<Option<usize>> = const { Cell::new(None) };
        pub static LOST_ACK: Cell<u64> = const { Cell::new(0) };
        pub static BEFORE_COMMIT_FAILURE: Cell<u64> = const { Cell::new(0) };
        pub static INTENT_ACK_FAILURE: Cell<bool> = const { Cell::new(false) };
        pub static ENTERING_FAILURE: Cell<bool> = const { Cell::new(false) };
        pub static AFTER_ENTERING: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
        pub static AFTER_MATERIALIZE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
        pub static PROJECTION: std::cell::RefCell<Option<(String, Option<codeswitch_storage::Projection>)>> = const { std::cell::RefCell::new(None) };
    }
    pub(super) fn journal_read() {
        JOURNAL_READS.set(JOURNAL_READS.get().map(|n| n.saturating_add(1)));
    }
    pub(super) fn after_entering() {
        if let Some(hook) = AFTER_ENTERING.take() {
            hook();
        }
    }
    pub(super) fn after_materialize() {
        if let Some(hook) = AFTER_MATERIALIZE.take() {
            hook();
        }
    }
    pub(super) fn intent_ack() -> Result<()> {
        if INTENT_ACK_FAILURE.replace(false) {
            Err(Error::Persistence(
                "Synthetic intent acknowledgment unavailable".into(),
            ))
        } else {
            Ok(())
        }
    }
    pub(super) fn effect_entry() -> Result<()> {
        if ENTERING_FAILURE.replace(false) {
            Err(Error::Persistence(
                "Synthetic started acknowledgment unavailable".into(),
            ))
        } else {
            Ok(())
        }
    }
    pub(super) fn before_commit(revision: u64) -> Result<()> {
        if BEFORE_COMMIT_FAILURE.get() == revision {
            BEFORE_COMMIT_FAILURE.set(0);
            Err(Error::Persistence("Synthetic pre-commit failure".into()))
        } else {
            Ok(())
        }
    }
    pub(super) fn after_commit(revision: u64) -> Result<()> {
        if LOST_ACK.get() == revision {
            LOST_ACK.set(0);
            Err(Error::Persistence(
                "Synthetic integration preparation acknowledgment loss".into(),
            ))
        } else {
            Ok(())
        }
    }
}
