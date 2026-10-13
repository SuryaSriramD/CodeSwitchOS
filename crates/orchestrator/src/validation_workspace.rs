//! Artifact-derived prepared input on an original held encrypted volume.
//! No capture allocation, worker identity, validation result or execution grant.
use super::preparation::{authenticate_settlement, enrollment_snapshot, Budget};
use super::*;
use crate::{
    execution::{CoreSession, ExecutionAuthority},
    project_checks::{
        artifact_requests::{
            authenticated_preparation_source, ArtifactCheckRecord, CurrentArtifactCheck,
        },
        CheckSource,
    },
    worker_artifact::AuthenticatedArtifactSnapshot,
    workspace_lifecycle::{
        self, LifecycleKind, LifecyclePhase, LifecycleRecord, LifecycleTarget,
        WorkspaceLifecycleService,
    },
};
use codeswitch_storage::{BlobStore, ProjectionUpdate, WorkspaceLifecycleGuard};
use codeswitch_workspace::{
    RetainedSnapshotMaterializer, SnapshotMaterializationObservation,
    SnapshotMaterializationPolicy, SnapshotMaterializationRetention,
};
use std::sync::Arc;

const MAX_JOURNAL_REVISION: u64 = 5;
const MAX_RECORD_BYTES: usize = 131_072;
const MIN_FREE_RESERVE: u64 = 64 * 1024 * 1024;
const DEFAULT_CHARGE_CAP: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BeginValidationWorkspace {
    pub command_id: Uuid,
    pub check_request_id: Uuid,
    pub expected_request_revision: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ValidationPreparationPhase {
    Intent,
    SourceAuthenticated,
    PreparationEntering,
    PreparedEvidence,
    Prepared,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ValidationSpacePolicy {
    pub max_charged_bytes: u64,
    pub minimum_available_reserve_bytes: u64,
}
impl ValidationSpacePolicy {
    fn native(&self) -> SnapshotMaterializationPolicy {
        SnapshotMaterializationPolicy {
            max_charged_bytes: self.max_charged_bytes,
            minimum_available_reserve_bytes: self.minimum_available_reserve_bytes,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ValidationWorkspaceRecord {
    pub revision: u64,
    pub workspace_id: Uuid,
    pub command: BeginValidationWorkspace,
    pub source_request: ArtifactCheckRecord,
    pub source_receipt: CheckSource,
    pub source_volume_id: Uuid,
    pub destination_volume: MountSnapshot,
    pub volume_size_mib: u64,
    pub policy: ValidationSpacePolicy,
    pub lifecycle_operation_id: Uuid,
    pub phase: ValidationPreparationPhase,
    pub observation: Option<SnapshotMaterializationObservation>,
    pub lifecycle_settlement: Option<LifecycleRecord>,
    pub execution_available: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidationWorkspaceHistory {
    pub record: ValidationWorkspaceRecord,
    pub source: CheckSource,
    pub history_only: bool,
    pub execution_available: bool,
}
/// Original-owner status; a saved phase does not prove this owner exists.
#[derive(Debug)]
pub struct ValidationWorkspaceProgress {
    pub record: Option<ValidationWorkspaceRecord>,
    pub historical_only: bool,
    pub persistence_pending: bool,
    pub reconciliation_required: bool,
    pub retention: Option<SnapshotMaterializationRetention>,
    pub execution_available: bool,
}
/// Borrowed prepared-input evidence only. No FD, writer, allocation or dispatch
/// interface; it cannot outlive the original owner and mounted volume borrow.
pub struct HeldValidationRepository<'owner> {
    record: &'owner ValidationWorkspaceRecord,
}
impl HeldValidationRepository<'_> {
    pub fn record(&self) -> &ValidationWorkspaceRecord {
        self.record
    }
    pub fn observation(&self) -> &SnapshotMaterializationObservation {
        self.record
            .observation
            .as_ref()
            .expect("prepared observation")
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Journal {
    owner_nonce: Uuid,
    immutable_digest: String,
    record: ValidationWorkspaceRecord,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RequestBinding {
    revision: u64,
    request_id: Uuid,
    command_id: Uuid,
    workspace_id: Uuid,
}
struct Pending {
    journal: Journal,
    guards: Vec<ProjectionGuard>,
    request_binding: Option<RequestBinding>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum OwnerState {
    New,
    Active,
    Failed,
    History,
    Complete,
}
/// One original retained owner. No Clone/Deserialize; history cannot construct it.
/// The keepalive is lifetime retention only, not an authenticated authority token.
/// The desktop host must pass its actual process-lifetime app-lock Arc.
pub struct ValidationWorkspaceOwner<'store, 'volume, M: HeldWorkspaceMount> {
    coordinator: &'store CoordinatorService,
    core: CoreSession,
    command: BeginValidationWorkspace,
    workspace_id: Uuid,
    nonce: Uuid,
    volume: &'volume ManagedVolume<'store, M>,
    blobs: &'store BlobStore,
    _keepalive: Arc<dyn Send + Sync>,
    _operation: Option<WorkspaceLifecycleGuard<'store>>,
    budget: Budget,
    state: OwnerState,
    journal: Option<Journal>,
    pending: Option<Pending>,
    decoded: Option<AuthenticatedArtifactSnapshot>,
    materializer: Option<RetainedSnapshotMaterializer>,
    effect_attempted: bool,
    project_lifecycle: Option<crate::project_lifecycle::ActiveProjectFence>,
    request_current: Option<codeswitch_storage::NativeNamespaceCurrent>,
}
impl CoordinatorService {
    /// Trusted Rust preparation boundary. The destination is an original held
    /// volume, never a path/history record. This does not provision/unlock it.
    pub fn begin_artifact_validation_workspace<'store, 'volume, M: HeldWorkspaceMount>(
        &'store self,
        session: &CoreSession,
        command: &BeginValidationWorkspace,
        volume: &'volume ManagedVolume<'store, M>,
        blobs: &'store BlobStore,
        options: VolumeOperationOptions,
        keepalive: Arc<dyn Send + Sync>,
    ) -> Result<ValidationWorkspaceOwner<'store, 'volume, M>> {
        validate_command(command)?;
        if !std::ptr::eq(&self.store, volume.store) {
            return Err(integrity());
        }
        Ok(ValidationWorkspaceOwner {
            coordinator: self,
            core: session.clone(),
            command: command.clone(),
            workspace_id: workspace_id(command.check_request_id),
            nonce: Uuid::new_v4(),
            volume,
            blobs,
            _keepalive: keepalive,
            _operation: None,
            budget: Budget::new(options)?,
            state: OwnerState::New,
            journal: None,
            pending: None,
            decoded: None,
            materializer: None,
            effect_attempted: false,
            project_lifecycle: None,
            request_current: None,
        })
    }
    /// Original bounded history only, including after core restart. Reading does
    /// not acquire a mount, consume a pending command, or resume preparation.
    pub fn artifact_validation_workspace_history(
        &self,
        session: &CoreSession,
        check_request_id: Uuid,
    ) -> Result<Option<ValidationWorkspaceHistory>> {
        if check_request_id.is_nil() {
            return Err(integrity());
        }
        let _gate = self.store.dispatch_guard().map_err(persistence)?;
        current_core(&self.store, session)?;
        let Some(binding) = read_request_binding(&self.store, check_request_id)? else {
            return Ok(None);
        };
        let (journal, source) =
            read_journal(&self.store, binding.workspace_id)?.ok_or_else(integrity)?;
        Ok(Some(ValidationWorkspaceHistory {
            record: journal.record,
            source,
            history_only: true,
            execution_available: false,
        }))
    }
}
impl<M: HeldWorkspaceMount> ValidationWorkspaceOwner<'_, '_, M> {
    pub fn progress(&self) -> ValidationWorkspaceProgress {
        ValidationWorkspaceProgress {
            record: self.journal.as_ref().map(|j| j.record.clone()),
            historical_only: self.state == OwnerState::History,
            persistence_pending: self.pending.is_some(),
            reconciliation_required: self.state == OwnerState::Failed
                || (self.state == OwnerState::History
                    && self
                        .journal
                        .as_ref()
                        .is_some_and(|j| j.record.phase != ValidationPreparationPhase::Prepared)),
            retention: self
                .materializer
                .as_ref()
                .map(RetainedSnapshotMaterializer::retention),
            execution_available: false,
        }
    }
    pub fn advance(&mut self) -> Result<ValidationWorkspaceProgress> {
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.advance_inner()))
                .unwrap_or_else(|_| Err(unavailable("Validation preparation was interrupted")));
        if let Err(error) = result {
            // A retained SQL transition before effects, or the exact final
            // transition after acknowledged lifecycle settlement, may recover
            // its ACK. Every other failure permanently consumes this owner.
            let sql_only = matches!(&error, Error::Persistence(_))
                && self.state != OwnerState::Failed
                && self.pending.as_ref().is_some_and(|p| {
                    (!self.effect_attempted && p.journal.record.revision <= 3)
                        || (p.journal.record.revision == 5
                            && p.journal.record.lifecycle_settlement.is_some())
                });
            if !sql_only {
                self.state = OwnerState::Failed;
                self.budget.options.cancellation.cancel();
            }
            return Err(error);
        }
        Ok(self.progress())
    }
    fn advance_inner(&mut self) -> Result<()> {
        if self.pending.is_some() {
            // Exact already-committed ACK recovery is allowed even after Stop;
            // no source read or disk mutation is ever replayed by this branch.
            self.flush_pending()?;
        }
        if matches!(self.state, OwnerState::History | OwnerState::Complete) {
            return Ok(());
        }
        if self.state == OwnerState::Failed {
            return Err(unavailable("Original preparation requires reconciliation"));
        }
        self.budget.check()?;
        match self.journal.as_ref().map(|j| j.record.phase) {
            None => self.reserve(),
            Some(ValidationPreparationPhase::Intent) => self.decode(),
            Some(ValidationPreparationPhase::SourceAuthenticated) => self.materialize(),
            Some(ValidationPreparationPhase::PreparationEntering) if !self.effect_attempted => {
                self.materialize()
            }
            Some(
                ValidationPreparationPhase::PreparationEntering
                | ValidationPreparationPhase::PreparedEvidence,
            ) => Err(unavailable(
                "Original materialization outcome requires reconciliation",
            )),
            Some(ValidationPreparationPhase::Prepared) => {
                self.verify_retained_prepared()?;
                self.state = OwnerState::Complete;
                Ok(())
            }
        }
    }
    pub fn prepared(&self) -> Result<HeldValidationRepository<'_>> {
        if self.state != OwnerState::Complete || self.pending.is_some() {
            return Err(unavailable(
                "No retained prepared validation input is available",
            ));
        }
        self.verify_retained_prepared()?;
        Ok(HeldValidationRepository {
            record: &self.journal.as_ref().ok_or_else(integrity)?.record,
        })
    }
    fn verify_retained_prepared(&self) -> Result<()> {
        self.budget.check()?;
        self.volume.verify(&self.budget.options()?)?;
        self.materializer
            .as_ref()
            .ok_or_else(integrity)?
            .verify(
                self.decoded.as_ref().ok_or_else(integrity)?.snapshot(),
                &self.budget.options()?,
            )
            .map_err(workspace_error)?;
        let _gate = self
            .coordinator
            .store
            .dispatch_guard()
            .map_err(persistence)?;
        self.current_binding()?;
        let journal = self.journal.as_ref().ok_or_else(integrity)?;
        self.require_settlement(journal)
    }
    fn reserve(&mut self) -> Result<()> {
        let store = &self.coordinator.store;
        let _gate = store.dispatch_guard().map_err(persistence)?;
        current_core(store, &self.core)?;
        if let Some(binding) = read_request_binding(store, self.command.check_request_id)? {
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
        // Original journal/ACK recovery above is independent of positive
        // currentness. Fresh preparation inspects at most one bounded page on
        // each original advance; no hidden full scan or filesystem work here.
        if self.request_current.is_none() {
            let (record, _) =
                authenticated_preparation_source(store, self.command.check_request_id)?;
            self.request_current = Some(
                store
                    .prepare_native_namespace_current_with_dispatch(
                        &_gate,
                        codeswitch_storage::NativeNamespaceSelection::ArtifactCheckRequests {
                            project: record.request.selection.expected_project_id,
                        },
                    )
                    .map_err(persistence)?
                    .ok_or_else(integrity)?,
            );
            self.budget.check()?;
            if !self
                .request_current
                .as_ref()
                .ok_or_else(integrity)?
                .progress()
                .complete
            {
                return Ok(());
            }
        }
        let request_current = self.request_current.as_mut().ok_or_else(integrity)?;
        if !request_current.progress().complete {
            store
                .advance_native_namespace_current_with_dispatch(&_gate, request_current)
                .map_err(persistence)?;
            self.budget.check()?;
            return Ok(());
        }
        store
            .read_native_artifact_check_current_owner_with_dispatch(&_gate, request_current)
            .map_err(persistence)?;
        // Mount/path identity checks are local and bounded. No native helper,
        // archive decode or repository write occurs under this dispatch gate.
        self.volume.verify_current(&self.budget.options()?)?;
        let proof = self
            .coordinator
            .artifact_check_requests()
            .preparation_binding(&self.core, self.command.check_request_id)?;
        let lifecycle = crate::project_lifecycle::active_project_fence(
            store,
            proof.record.request.selection.expected_project_id,
        )?;
        if self.project_lifecycle.is_some() {
            return Err(integrity());
        }
        self.project_lifecycle = Some(lifecycle.clone());
        if proof.source_volume_id == self.volume.snapshot.volume_id {
            return Err(unavailable(
                "Validation requires a different destination volume from the artifact source",
            ));
        }
        let enrollment = enrollment_snapshot(self.volume)?;
        let enrolled_bytes = enrollment
            .size_mib
            .checked_mul(1024 * 1024)
            .ok_or_else(integrity)?;
        let max_charged_bytes = enrolled_bytes
            .checked_sub(MIN_FREE_RESERVE)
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
        let record = ValidationWorkspaceRecord {
            revision: 1,
            workspace_id: self.workspace_id,
            command: self.command.clone(),
            source_request: proof.record,
            source_receipt: proof.source,
            source_volume_id: proof.source_volume_id,
            destination_volume: self.volume.snapshot.clone(),
            volume_size_mib: enrollment.size_mib,
            policy: ValidationSpacePolicy {
                max_charged_bytes,
                minimum_available_reserve_bytes: MIN_FREE_RESERVE,
            },
            lifecycle_operation_id,
            phase: ValidationPreparationPhase::Intent,
            observation: None,
            lifecycle_settlement: None,
            execution_available: false,
        };
        let journal = Journal {
            owner_nonce: self.nonce,
            immutable_digest: immutable_digest(&record)?,
            record,
        };
        let mut guards = proof.guards;
        guards.push(lifecycle.projection_guard);
        guards.extend(self.volume.guards());
        self._operation = Some(
            store
                .workspace_lifecycle_guard(&self.workspace_id.to_string())
                .map_err(persistence)?,
        );
        self.pending = Some(Pending {
            journal,
            guards,
            request_binding: Some(RequestBinding {
                revision: 1,
                request_id: self.command.check_request_id,
                command_id: self.command.command_id,
                workspace_id: self.workspace_id,
            }),
        });
        drop(_gate);
        self.flush_pending()?;
        self.state = OwnerState::Active;
        Ok(())
    }
    fn decode(&mut self) -> Result<()> {
        // Mark this source read consumed before attempting it. A failed read is
        // terminal for this original owner; only pending SQL can be retried.
        self.volume.verify(&self.budget.options()?)?;
        {
            let _gate = self
                .coordinator
                .store
                .dispatch_guard()
                .map_err(persistence)?;
            self.current_binding()?;
        }
        let pin = self
            .journal
            .as_ref()
            .ok_or_else(integrity)?
            .record
            .source_request
            .request
            .artifact
            .clone();
        self.decoded = Some(self.coordinator.worker_artifacts().decode_check_input(
            &self.core,
            &pin,
            self.blobs,
            &self.budget.options.cancellation,
            &|| self.budget.check(),
        )?);
        self.stage(ValidationPreparationPhase::SourceAuthenticated, None, None)?;
        self.flush_pending()
    }
    fn materialize(&mut self) -> Result<()> {
        if self.effect_attempted {
            return Err(unavailable("Materialization cannot be repeated"));
        }
        self.volume.verify(&self.budget.options()?)?;
        if self.journal.as_ref().ok_or_else(integrity)?.record.phase
            == ValidationPreparationPhase::SourceAuthenticated
        {
            self.stage(ValidationPreparationPhase::PreparationEntering, None, None)?;
            self.flush_pending()?;
        }
        let journal = self.journal.as_ref().ok_or_else(integrity)?.clone();
        self.materializer = Some(
            RetainedSnapshotMaterializer::from_held_parent(
                &self.volume.root.path,
                self.volume.root.file.as_fd(),
                self.workspace_id,
                journal.record.policy.native(),
            )
            .map_err(workspace_error)?,
        );
        // One original invocation, including failure to acquire/acknowledge the
        // lifecycle permit. A new owner cannot replay this preparation entry.
        self.effect_attempted = true;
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
        permit.perform(|observation_only| {
            if observation_only {
                return Err(integrity());
            }
            {
                let _gate = self
                    .coordinator
                    .store
                    .dispatch_guard()
                    .map_err(persistence)?;
                self.current_binding()?;
            }
            self.budget.check()?;
            let options = self.budget.options()?;
            let decoded = self.decoded.as_ref().ok_or_else(integrity)?;
            if decoded.pin() != &journal.record.source_request.request.artifact {
                return Err(integrity());
            }
            let snapshot = decoded.snapshot();
            let mutation_gate =
                crate::project_lifecycle::materialization::ProjectMaterializationGate::from_original(
                    self.coordinator,
                    &self.core,
                    journal
                        .record
                        .source_request
                        .request
                        .selection
                        .expected_project_id,
                    self.project_lifecycle.as_ref().ok_or_else(integrity)?,
                )?;
            let observed = self
                .materializer
                .as_mut()
                .ok_or_else(integrity)?
                .materialize_with_gate(snapshot, &options, &mutation_gate)
                .map_err(workspace_error)?
                .clone();
            #[cfg(test)]
            hooks::after_materialize();
            self.materializer
                .as_ref()
                .ok_or_else(integrity)?
                .verify(snapshot, &self.budget.options()?)
                .map_err(workspace_error)?;
            self.volume.verify(&self.budget.options()?)?;
            self.stage(
                ValidationPreparationPhase::PreparedEvidence,
                Some(observed.clone()),
                None,
            )?;
            self.flush_pending()?;
            Ok(((), true, hash(&observed)?))
        })?;
        let settlement = self.read_settlement()?;
        self.stage(ValidationPreparationPhase::Prepared, None, Some(settlement))?;
        self.flush_pending()?;
        self.verify_retained_prepared()?;
        self.state = OwnerState::Complete;
        Ok(())
    }
    fn current_binding(&self) -> Result<Vec<ProjectionGuard>> {
        self.budget.check()?;
        self._operation
            .as_ref()
            .ok_or_else(integrity)?
            .validate()
            .map_err(persistence)?;
        self.volume.verify_current(&self.budget.options()?)?;
        enrollment_snapshot(self.volume)?;
        let proof: CurrentArtifactCheck = self
            .coordinator
            .artifact_check_requests()
            .preparation_binding(&self.core, self.command.check_request_id)?;
        let saved = self
            .journal
            .as_ref()
            .or_else(|| self.pending.as_ref().map(|p| &p.journal))
            .ok_or_else(integrity)?;
        if saved.owner_nonce != self.nonce
            || value(&proof.record)? != value(&saved.record.source_request)?
            || proof.source != saved.record.source_receipt
            || proof.source_volume_id != saved.record.source_volume_id
            || self.volume.snapshot != saved.record.destination_volume
        {
            return Err(integrity());
        }
        let current = crate::project_lifecycle::active_project_fence(
            &self.coordinator.store,
            proof.record.request.selection.expected_project_id,
        )?;
        let original = self.project_lifecycle.as_ref().ok_or_else(integrity)?;
        if current.generation != original.generation
            || current.projection_guard.key != original.projection_guard.key
            || current.projection_guard.expected_revision
                != original.projection_guard.expected_revision
        {
            return Err(integrity());
        }
        let mut guards = proof.guards;
        guards.push(current.projection_guard);
        guards.extend(self.volume.guards());
        Ok(guards)
    }
    fn stage(
        &mut self,
        phase: ValidationPreparationPhase,
        observation: Option<SnapshotMaterializationObservation>,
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
        let guards = self.current_binding()?;
        let mut next = self.journal.as_ref().ok_or_else(integrity)?.clone();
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
            request_binding: None,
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
            .load_command_evidence(&journal_key(id), &command)
            .map_err(persistence)?
        {
            let (actual, _) = read_journal(store, id)?.ok_or_else(integrity)?;
            if value(&actual)? != value(&pending.journal)?
                || e.projection != value(&pending.journal)?
            {
                return Err(integrity());
            }
        } else {
            self.budget.check()?;
            self.current_binding()?;
            validate_journal(&pending.journal)?;
            let mut events = vec![NewEvent::new(
                journal_domain(id),
                "validationWorkspaceProgress",
                value(&pending.journal)?,
            )];
            let updates = if let Some(binding) = &pending.request_binding {
                if read_request_binding(store, binding.request_id)?.is_some() {
                    return Err(integrity());
                }
                events.push(NewEvent::new(
                    binding_domain(binding.request_id),
                    "validationWorkspaceBound",
                    value(binding)?,
                ));
                vec![ProjectionUpdate {
                    key: binding_key(binding.request_id),
                    expected_revision: 0,
                    value: value(binding)?,
                }]
            } else {
                vec![]
            };
            #[cfg(test)]
            hooks::before_commit(revision)?;
            store
                .commit_with_updates_with_dispatch(
                    &_gate,
                    &journal_key(id),
                    revision - 1,
                    &command,
                    &value(&pending.journal)?,
                    &events,
                    &updates,
                    &pending.guards,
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
    fn require_settlement(&self, journal: &Journal) -> Result<()> {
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
}
fn validate_command(c: &BeginValidationWorkspace) -> Result<()> {
    if c.command_id.is_nil() || c.check_request_id.is_nil() || c.expected_request_revision != 1 {
        return Err(integrity());
    }
    Ok(())
}
fn immutable_digest(r: &ValidationWorkspaceRecord) -> Result<String> {
    hash(&(
        &r.workspace_id,
        &r.command,
        &r.source_request,
        &r.source_receipt,
        &r.source_volume_id,
        &r.destination_volume,
        &r.volume_size_mib,
        &r.policy,
        &r.lifecycle_operation_id,
    ))
}
fn validate_journal(j: &Journal) -> Result<()> {
    let r = &j.record;
    validate_command(&r.command)?;
    let phases = [
        ValidationPreparationPhase::Intent,
        ValidationPreparationPhase::SourceAuthenticated,
        ValidationPreparationPhase::PreparationEntering,
        ValidationPreparationPhase::PreparedEvidence,
        ValidationPreparationPhase::Prepared,
    ];
    if value_bytes(j)? > MAX_RECORD_BYTES
        || j.owner_nonce.is_nil()
        || r.revision == 0
        || r.revision > MAX_JOURNAL_REVISION
        || phases[(r.revision - 1) as usize] != r.phase
        || j.immutable_digest != immutable_digest(r)?
        || r.workspace_id != workspace_id(r.command.check_request_id)
        || r.execution_available
        || r.source_request.execution_available
        || r.source_request.revision != 1
        || r.source_request.request_id != r.command.check_request_id
        || r.source_volume_id.is_nil()
        || r.source_volume_id == r.destination_volume.volume_id
        || r.destination_volume.volume_id.is_nil()
        || r.destination_volume.phase != MountPhase::ObservedMounted
        || r.destination_volume.execution_eligible
        || r.policy.minimum_available_reserve_bytes != MIN_FREE_RESERVE
        || r.policy.max_charged_bytes == 0
        || r.policy.max_charged_bytes > DEFAULT_CHARGE_CAP
        || r.policy
            .max_charged_bytes
            .checked_add(MIN_FREE_RESERVE)
            .is_none_or(|n| n > r.volume_size_mib.saturating_mul(1024 * 1024))
        || (r.revision >= 4) != r.observation.is_some()
        || (r.revision == 5) != r.lifecycle_settlement.is_some()
        || r.lifecycle_operation_id
            != workspace_lifecycle::service_operation_id(
                &LifecycleTarget::Workspace {
                    workspace_id: r.workspace_id,
                },
                LifecycleKind::Prepare,
                &effect_command(r.workspace_id),
            )?
    {
        return Err(integrity());
    }
    if let Some(o) = &r.observation {
        let pin = &r.source_request.request.artifact;
        if o.execution_available
            || o.snapshot_id != pin.snapshot_id
            || o.capture_digest != pin.capture_digest
            || o.repository.snapshot_id != pin.snapshot_id
            || o.repository.root
                != r.destination_volume
                    .mount_path
                    .as_ref()
                    .ok_or_else(integrity)?
                    .join(format!("validation-{}", r.workspace_id))
            || o.parent_identity.device == 0
            || o.parent_identity.inode == 0
            || o.root_identity.device != o.parent_identity.device
            || o.root_identity.inode == 0
            || o.root_identity.inode == o.parent_identity.inode
            || o.charged_bytes > r.policy.max_charged_bytes
            || o.estimated_charged_bytes > r.policy.max_charged_bytes
            || o.worktree_files > 50_000
            || o.directory_count == 0
            || o.file_count < o.worktree_files
        {
            return Err(integrity());
        }
    }
    if let Some(s) = &r.lifecycle_settlement {
        if s.operation_id != r.lifecycle_operation_id
            || s.kind != LifecycleKind::Prepare
            || s.phase != LifecyclePhase::Settled
            || s.requires_quiescence
            || s.observation_only
            || s.target
                != (LifecycleTarget::Workspace {
                    workspace_id: r.workspace_id,
                })
            || s.core_instance != r.source_request.requested_by.core_instance
            || s.core_generation != r.source_request.requested_by.core_generation
            || s.evidence_digest.as_deref()
                != Some(hash(r.observation.as_ref().ok_or_else(integrity)?)?.as_str())
        {
            return Err(integrity());
        }
    }
    Ok(())
}
fn read_journal(store: &Store, id: Uuid) -> Result<Option<(Journal, CheckSource)>> {
    if id.is_nil() {
        return Err(integrity());
    }
    let p = load_projection(store, &journal_key(id))?;
    let commands = store
        .command_ids_with_prefix(&journal_prefix(id), 6)
        .map_err(persistence)?;
    let events = store
        .replay(&journal_domain(id), 0, 6)
        .map_err(persistence)?;
    let Some(p) = p else {
        if !commands.is_empty() || !events.is_empty() {
            return Err(integrity());
        }
        return Ok(None);
    };
    if p.revision == 0
        || p.revision > MAX_JOURNAL_REVISION
        || value_bytes(&p.value)? > MAX_RECORD_BYTES
        || commands
            != (1..=p.revision)
                .map(|r| journal_command(id, r))
                .collect::<Vec<_>>()
        || events.len() != p.revision as usize
    {
        return Err(integrity());
    }
    let mut original = None;
    let mut observation = None;
    let mut last = None;
    for revision in 1..=p.revision {
        let e = store
            .load_command_evidence(&journal_key(id), &journal_command(id, revision))
            .map_err(persistence)?
            .ok_or_else(integrity)?;
        if value_bytes(&e.projection)? > MAX_RECORD_BYTES {
            return Err(integrity());
        }
        let j: Journal = serde_json::from_value(e.projection.clone()).map_err(persistence)?;
        validate_journal(&j)?;
        if let Some(settlement) = &j.record.lifecycle_settlement {
            let sequence = authenticate_settlement(store, settlement)?;
            if sequence <= events.get(3).ok_or_else(integrity)?.sequence
                || sequence >= events.get(4).ok_or_else(integrity)?.sequence
            {
                return Err(integrity());
            }
        }
        if j.record.workspace_id != id
            || j.record.revision != revision
            || e.result.revision != revision
            || e.result.duplicate
            || e.events.len() != if revision == 1 { 2 } else { 1 }
            || e.events[0] != events[(revision - 1) as usize]
            || e.events[0].project_id != journal_domain(id)
            || e.events[0].kind != "validationWorkspaceProgress"
            || e.events[0].payload != e.projection
            || original
                .as_ref()
                .is_some_and(|v| v != &(j.owner_nonce, j.immutable_digest.clone()))
        {
            return Err(integrity());
        }
        original = Some((j.owner_nonce, j.immutable_digest.clone()));
        if let Some(o) = &j.record.observation {
            let v = value(o)?;
            if observation.as_ref().is_some_and(|old| old != &v) {
                return Err(integrity());
            }
            observation = Some(v);
        }
        if revision == 1 {
            let (source_record, source_receipt) =
                authenticated_preparation_source(store, j.record.command.check_request_id)?;
            if value(&source_record)? != value(&j.record.source_request)?
                || source_receipt != j.record.source_receipt
                || source_receipt.event_sequence >= events[0].sequence
            {
                return Err(integrity());
            }
            let expected = RequestBinding {
                revision: 1,
                request_id: j.record.command.check_request_id,
                command_id: j.record.command.command_id,
                workspace_id: id,
            };
            if e.events[1].project_id != binding_domain(expected.request_id)
                || e.events[1].kind != "validationWorkspaceBound"
                || e.events[1].payload != value(&expected)?
            {
                return Err(integrity());
            }
        }
        if revision == p.revision {
            if p.value != e.projection {
                return Err(integrity());
            }
            let event = &e.events[0];
            last = Some((
                j,
                CheckSource {
                    command_id: journal_command(id, revision),
                    event_id: event.id.clone(),
                    event_sequence: event.sequence,
                    revision,
                },
            ));
        }
    }
    Ok(last)
}
fn read_request_binding(store: &Store, request: Uuid) -> Result<Option<RequestBinding>> {
    let p = load_projection(store, &binding_key(request))?;
    let events = store
        .replay(&binding_domain(request), 0, 2)
        .map_err(persistence)?;
    let Some(p) = p else {
        // Destination identity is derived from this immutable request, so lost
        // binding projections/events cannot hide a prior journal or receipt.
        if !events.is_empty() || read_journal(store, workspace_id(request))?.is_some() {
            return Err(integrity());
        }
        return Ok(None);
    };
    if p.revision != 1 || value_bytes(&p.value)? > 1024 || events.len() != 1 {
        return Err(integrity());
    }
    let b: RequestBinding = serde_json::from_value(p.value.clone()).map_err(persistence)?;
    if b.revision != 1
        || b.request_id != request
        || b.command_id.is_nil()
        || b.workspace_id != workspace_id(b.request_id)
    {
        return Err(integrity());
    }
    let (j, _) = read_journal(store, b.workspace_id)?.ok_or_else(integrity)?;
    let e = store
        .load_command_evidence(
            &journal_key(b.workspace_id),
            &journal_command(b.workspace_id, 1),
        )
        .map_err(persistence)?
        .ok_or_else(integrity)?;
    if j.record.command.check_request_id != request
        || j.record.command.command_id != b.command_id
        || e.events[1] != events[0]
        || e.events[1].payload != p.value
    {
        return Err(integrity());
    }
    Ok(Some(b))
}
fn value(value: &impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(persistence)
}
fn workspace_id(command: Uuid) -> Uuid {
    let bytes = Sha256::digest(format!("CodeSwitchOS/validation-workspace/v1/{command}"));
    let mut id = [0; 16];
    id.copy_from_slice(&bytes[..16]);
    Uuid::from_bytes(id)
}
fn journal_key(id: Uuid) -> String {
    format!("validation.workspace.v1.{id}")
}
fn journal_domain(id: Uuid) -> String {
    format!("validation-workspace:{id}")
}
fn journal_prefix(id: Uuid) -> String {
    format!("validation-workspace:{id}:")
}
fn journal_command(id: Uuid, revision: u64) -> String {
    format!("{}{revision}", journal_prefix(id))
}
fn effect_command(id: Uuid) -> String {
    format!("validation-prepare-{id}")
}
fn binding_key(id: Uuid) -> String {
    format!("validation.workspace.request.v1.{id}")
}
fn binding_domain(id: Uuid) -> String {
    format!("validation-workspace-request:{id}")
}
fn load_projection(store: &Store, key: &str) -> Result<Option<codeswitch_storage::Projection>> {
    #[cfg(test)]
    if let Some((expected, value)) = hooks::PROJECTION.with(|v| v.borrow().clone()) {
        if key == expected {
            return Ok(value);
        }
    }
    store.load_projection(key).map_err(persistence)
}
fn current_core(store: &Store, core: &CoreSession) -> Result<()> {
    let s = ExecutionAuthority::new(store).snapshot()?;
    if s.core_instance != Some(core.instance()) || s.core_generation != core.generation() {
        return Err(unavailable("Validation reader core changed"));
    }
    Ok(())
}
fn hash(v: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&value(v)?).map_err(persistence)?)
    ))
}
fn value_bytes(v: &impl Serialize) -> Result<usize> {
    Ok(serde_json::to_vec(v).map_err(persistence)?.len())
}
fn integrity() -> Error {
    unavailable("Validation workspace evidence or retained binding is inconsistent")
}
fn unavailable(message: &str) -> Error {
    Error::InvalidState(message.into())
}
#[cfg(test)]
pub(crate) mod hooks {
    use super::*;
    use std::cell::Cell;
    thread_local! {
        pub static LOST_ACK: Cell<u64> = const { Cell::new(0) };
        pub static BEFORE_COMMIT_FAILURE: Cell<u64> = const { Cell::new(0) };
        pub static AFTER_MATERIALIZE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
        pub static PROJECTION: std::cell::RefCell<Option<(String, Option<codeswitch_storage::Projection>)>> = const { std::cell::RefCell::new(None) };
    }
    pub(super) fn after_materialize() {
        let hook = AFTER_MATERIALIZE.take();
        if let Some(hook) = hook {
            hook();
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
                "Synthetic validation preparation acknowledgment loss".into(),
            ))
        } else {
            Ok(())
        }
    }
}
