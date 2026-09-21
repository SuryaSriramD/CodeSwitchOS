//! Immutable worker output publication. No execution, adoption, baseline selection,
//! writer release, quiescence proof or renderer-supplied file authority.
use crate::{
    capture_archive::codec::{self, ArchiveDescriptor},
    execution::{self, CoreSession, ExecutionAuthority},
    managed_workspace::{
        observation_preflight, verify_observation_scope_current, WorkspaceKind,
        WorkspaceObservationAccess,
    },
    service::CoordinatorService,
    workspace_jobs::WorkspacePreparationView,
    workspace_lifecycle::{
        self, LifecycleKind, LifecyclePermit, LifecycleRequest, LifecycleTarget,
        WorkspaceAllocation, WorkspaceLifecycleService,
    },
    workspace_observation::{
        ObservationCommand, WorkspaceObservationRecord, WorkspaceObservationService,
    },
    Error, Result,
};
use codeswitch_storage::{BlobStore, NewEvent, ProjectionGuard, ProjectionUpdate, Store};
use codeswitch_workspace::{
    capture_worker_output, observe_worker_output_tree, CapturedWorkerOutput, EditedTreeLimits,
    Snapshot, VolumeOperationOptions,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

mod inventory;
mod ledger;
use ledger::*;

pub const MAX_ARTIFACT_VERSIONS: u64 = 64;
pub const MAX_PENDING_ARTIFACTS: usize = 16;
const MAX_METADATA: usize = 64 * 1024;
const MAX_JOURNAL_REVISION: u64 = 6;

/// Rust-only logical input. Identities and bytes are authenticated by the service.
#[derive(Clone, Debug, Serialize)]
pub struct WorkerArtifactCommand {
    pub command_id: String,
    pub job_id: Uuid,
    pub observation: ObservationCommand,
    pub expected_artifact_revision: u64,
    pub expected_lifecycle_revision: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerArtifactSource {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consumption: Option<crate::managed_workspace::consumption::ArtifactConsumptionPin>,
    pub job: WorkspacePreparationView,
    pub observation: WorkspaceObservationRecord,
    pub allocation: WorkspaceAllocation,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub lifecycle_operation_id: Uuid,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerArtifactRecord {
    pub artifact_id: Uuid,
    pub revision: u64,
    pub source: WorkerArtifactSource,
    pub working_tree_digest: String,
    archive: ArchiveDescriptor,
    pub execution_available: bool,
}
impl WorkerArtifactRecord {
    pub fn snapshot_id(&self) -> &str {
        &self.archive.snapshot_id
    }
    pub fn archive_digest(&self) -> &str {
        &self.archive.archive_digest
    }
    pub fn capture_digest(&self) -> &str {
        &self.archive.capture_digest
    }
    pub fn raw_bytes(&self) -> u64 {
        self.archive.raw_bytes
    }
    pub fn file_count(&self) -> usize {
        self.archive.file_count
    }
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerArtifactReceipt {
    pub record: WorkerArtifactRecord,
    pub lifecycle_settled: bool,
    pub duplicate: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArtifactPhase {
    NotStarted,
    Reserved,
    Reading,
    ManifestStaged,
    Committed,
    Settled,
    Interrupted,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerArtifactProgress {
    pub artifact_id: Uuid,
    pub phase: ArtifactPhase,
    pub receipt: Option<WorkerArtifactReceipt>,
    pub reconciliation_required: bool,
    pub persistence_pending: bool,
    pub has_committed_record: bool,
    pub lifecycle_claim_may_exist: bool,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerArtifactPage {
    pub items: Vec<WorkerArtifactReceipt>,
    pub next_before_revision: Option<u64>,
}

pub struct WorkerArtifactService<'a> {
    coordinator: &'a CoordinatorService,
}
impl CoordinatorService {
    pub fn worker_artifacts(&self) -> WorkerArtifactService<'_> {
        WorkerArtifactService { coordinator: self }
    }
}
impl<'a> WorkerArtifactService<'a> {
    /// Constructs only an inert retained Rust owner. No IO or claim is made here.
    pub fn owner<'w>(
        &self,
        session: &CoreSession,
        command: &WorkerArtifactCommand,
        workspace: &'w dyn WorkspaceObservationAccess,
        blobs: &'w BlobStore,
        options: &VolumeOperationOptions,
    ) -> Result<WorkerArtifactOwner<'a, 'w>> {
        validate_command(command)?;
        Ok(WorkerArtifactOwner {
            coordinator: self.coordinator,
            core: session.clone(),
            command: command.clone(),
            workspace,
            blobs,
            options: options.clone(),
            journal: None,
            permit: None,
            captured: None,
            pending: None,
            state: OwnerState::New,
            lifecycle_attempted: false,
            owner_nonce: Uuid::new_v4(),
            historical_owner: false,
            #[cfg(test)]
            fail_ack_revision: None,
            #[cfg(test)]
            fail_lifecycle_ack: None,
        })
    }
    pub fn receipt(
        &self,
        session: &CoreSession,
        command: &WorkerArtifactCommand,
    ) -> Result<Option<WorkerArtifactReceipt>> {
        validate_command(command)?;
        let store = &self.coordinator.store;
        let _gate = store.dispatch_guard().map_err(persist)?;
        current(store, session)?;
        let journal = read_journal(store, artifact_id(command))?;
        if let Some(j) = &journal {
            if j.request != json(command)? {
                return Err(invalid());
            }
        }
        current(store, session)?;
        Ok(journal.and_then(|j| j.receipt(true)))
    }
    /// Saved progress only. A nonterminal record cannot prove its owner is live.
    pub fn status(
        &self,
        session: &CoreSession,
        command: &WorkerArtifactCommand,
    ) -> Result<Option<WorkerArtifactProgress>> {
        validate_command(command)?;
        let store = &self.coordinator.store;
        let _gate = store.dispatch_guard().map_err(persist)?;
        current(store, session)?;
        let journal = read_journal(store, artifact_id(command))?;
        let result = journal
            .map(|j| -> Result<_> {
                if j.request != json(command)? {
                    return Err(invalid());
                }
                let receipt = j.receipt(true);
                Ok(WorkerArtifactProgress {
                    artifact_id: j.artifact_id,
                    phase: j.phase,
                    has_committed_record: receipt.is_some(),
                    receipt,
                    reconciliation_required: j.phase != ArtifactPhase::Settled,
                    persistence_pending: false,
                    lifecycle_claim_may_exist: j.phase != ArtifactPhase::Settled,
                })
            })
            .transpose()?;
        current(store, session)?;
        Ok(result)
    }

    pub fn record(&self, session: &CoreSession, id: Uuid) -> Result<Option<WorkerArtifactReceipt>> {
        let store = &self.coordinator.store;
        let _gate = store.dispatch_guard().map_err(persist)?;
        current(store, session)?;
        let result = read_journal(store, id)?.and_then(|j| j.receipt(true));
        current(store, session)?;
        Ok(result)
    }
    pub fn list(
        &self,
        session: &CoreSession,
        workspace_id: Uuid,
        before_revision: Option<u64>,
        limit: usize,
    ) -> Result<WorkerArtifactPage> {
        if workspace_id.is_nil() || limit == 0 || limit > 16 {
            return Err(invalid());
        }
        let store = &self.coordinator.store;
        let _gate = store.dispatch_guard().map_err(persist)?;
        current(store, session)?;
        let head = read_head(store, workspace_id)?;
        let before = before_revision.unwrap_or(head.revision + 1);
        if before == 0 || before > head.revision + 1 {
            return Err(invalid());
        }
        let mut cursor = before;
        let mut items = Vec::new();
        while cursor > 1 && items.len() < limit {
            cursor -= 1;
            let id = *head
                .artifacts
                .get((cursor - 1) as usize)
                .ok_or_else(integrity)?;
            let item = read_journal(store, id)?
                .and_then(|j| j.receipt(true))
                .ok_or_else(integrity)?;
            if item.record.revision != cursor
                || item.record.source.allocation.binding.workspace_id != workspace_id
            {
                return Err(integrity());
            }
            items.push(item);
        }
        current(store, session)?;
        Ok(WorkerArtifactPage {
            items,
            next_before_revision: (cursor > 1).then_some(cursor),
        })
    }
    /// Authenticate immutable data with current reader-core fencing; no source IO.
    pub fn open(&self, session: &CoreSession, id: Uuid, blobs: &BlobStore) -> Result<Snapshot> {
        let receipt = self.record(session, id)?.ok_or_else(invalid)?;
        let snapshot = receipt.record.archive.open(blobs)?;
        current(&self.coordinator.store, session)?;
        Ok(snapshot)
    }
}

/// Internal metadata-only pin. The caller holds the dispatch gate and current
/// core proof; this never opens archive bytes or recreates an observation owner.
pub(crate) struct ArtifactCheckInput {
    pub record: WorkerArtifactRecord,
    pub publication: codeswitch_storage::CommandEvidence,
    pub guards: Vec<ProjectionGuard>,
}
pub(crate) fn authenticated_check_input(store: &Store, id: Uuid) -> Result<ArtifactCheckInput> {
    let journal = read_journal(store, id)?.ok_or_else(integrity)?;
    let receipt = journal
        .receipt(true)
        .filter(|r| r.lifecycle_settled)
        .ok_or_else(|| {
            Error::InvalidState("Check request requires settled artifact publication".into())
        })?;
    let workspace = receipt.record.source.allocation.binding.workspace_id;
    let head = read_head(store, workspace)?;
    if head.artifacts.get((receipt.record.revision - 1) as usize) != Some(&id) {
        return Err(integrity());
    }
    Ok(ArtifactCheckInput {
        record: receipt.record,
        publication: publication_evidence(store, id)?,
        guards: vec![
            ProjectionGuard {
                key: journal_key(id),
                expected_revision: journal.revision,
            },
            ProjectionGuard {
                key: head_key(workspace),
                expected_revision: head.revision,
            },
        ],
    })
}

/// Authenticated immutable bytes only. No Clone/Deserialize or owner conversion.
pub(crate) struct AuthenticatedArtifactSnapshot {
    snapshot: Snapshot,
    pin: crate::project_checks::artifact_requests::ArtifactCheckPin,
}
impl AuthenticatedArtifactSnapshot {
    pub(crate) fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }
    pub(crate) fn pin(&self) -> &crate::project_checks::artifact_requests::ArtifactCheckPin {
        &self.pin
    }
}
impl WorkerArtifactService<'_> {
    pub(crate) fn decode_check_input(
        &self,
        session: &CoreSession,
        expected: &crate::project_checks::artifact_requests::ArtifactCheckPin,
        blobs: &BlobStore,
        stop: &codeswitch_workspace::VolumeCancellation,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<AuthenticatedArtifactSnapshot> {
        check()?;
        let original = self
            .record(session, expected.artifact_id)?
            .filter(|r| r.lifecycle_settled)
            .ok_or_else(integrity)?;
        if crate::project_checks::artifact_requests::ArtifactCheckPin::from_record(&original.record)
            != *expected
        {
            return Err(integrity());
        }
        let snapshot = original
            .record
            .archive
            .open_controlled(blobs, Some(stop), check)?;
        check()?;
        let after = self
            .record(session, expected.artifact_id)?
            .filter(|r| r.lifecycle_settled)
            .ok_or_else(integrity)?;
        if json(&original.record)? != json(&after.record)? {
            return Err(integrity());
        }
        Ok(AuthenticatedArtifactSnapshot {
            snapshot,
            pin: expected.clone(),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OwnerState {
    New,
    Reserved,
    Fenced,
    Captured,
    Staged,
    Published,
    Committed,
    Done,
    Interrupted,
}
/// Retains the original access borrow, claim, exact staged bytes and pending SQL
/// payload. Drop has no settlement, cleanup, capacity-refill or release behavior.
pub struct WorkerArtifactOwner<'a, 'w> {
    coordinator: &'a CoordinatorService,
    core: CoreSession,
    command: WorkerArtifactCommand,
    workspace: &'w dyn WorkspaceObservationAccess,
    blobs: &'w BlobStore,
    options: VolumeOperationOptions,
    journal: Option<Journal>,
    permit: Option<LifecyclePermit<'a>>,
    captured: Option<CapturedWorkerOutput>,
    pending: Option<PendingCommit>,
    state: OwnerState,
    lifecycle_attempted: bool,
    owner_nonce: Uuid,
    historical_owner: bool,
    #[cfg(test)]
    fail_ack_revision: Option<u64>,
    #[cfg(test)]
    fail_lifecycle_ack: Option<bool>,
}
impl WorkerArtifactOwner<'_, '_> {
    pub fn progress(&self) -> WorkerArtifactProgress {
        let phase = match &self.journal {
            None => ArtifactPhase::NotStarted,
            Some(_) if self.state == OwnerState::Interrupted => ArtifactPhase::Interrupted,
            Some(j) => j.phase,
        };
        let receipt = self
            .journal
            .as_ref()
            .and_then(|j| j.receipt(self.historical_owner));
        WorkerArtifactProgress {
            artifact_id: artifact_id(&self.command),
            phase,
            has_committed_record: receipt.is_some(),
            receipt,
            reconciliation_required: self.state == OwnerState::Interrupted
                && (self.journal.is_some() || self.pending.is_some() || self.lifecycle_attempted),
            persistence_pending: self.pending.is_some(),
            lifecycle_claim_may_exist: self.lifecycle_attempted
                || (self.historical_owner && self.journal.is_some()),
        }
    }
    pub fn advance(&mut self) -> Result<WorkerArtifactProgress> {
        let result = self.advance_inner();
        if let Err(error) = &result {
            // Operational storage errors retry the immutable pending record/bytes.
            // Early lifecycle attempt failure and source-read failure set Interrupted
            // before returning and can never be restarted by this or another owner.
            if !matches!(error, Error::Persistence(_)) {
                self.state = OwnerState::Interrupted;
            }
        }
        result.map(|_| self.progress())
    }
    fn advance_inner(&mut self) -> Result<()> {
        let store = &self.coordinator.store;
        current(store, &self.core)?;
        if self.state == OwnerState::Interrupted {
            return Err(interrupted());
        }
        if self.state == OwnerState::Done {
            return Ok(());
        }
        // A pending committed receipt may be acknowledged despite a later Stop;
        // no further source/publication work follows a cancellation.
        if self.pending.is_some() {
            self.flush_pending()?;
            return Ok(());
        }
        if self.options.cancellation.is_cancelled() {
            self.state = OwnerState::Interrupted;
            return Err(interrupted());
        }
        match self.state {
            OwnerState::New => self.reserve(),
            OwnerState::Reserved => self.fence(),
            OwnerState::Fenced => self.capture(),
            OwnerState::Captured => self.stage_manifest(),
            OwnerState::Staged => {
                self.validate_live()?;
                let record = self
                    .journal
                    .as_ref()
                    .and_then(|j| j.artifact.as_ref())
                    .ok_or_else(integrity)?;
                codec::publish(
                    self.captured.as_ref().ok_or_else(integrity)?.snapshot(),
                    &record.archive,
                    self.blobs,
                    &self.options.cancellation,
                )?;
                self.validate_live()?;
                self.state = OwnerState::Published;
                Ok(())
            }
            OwnerState::Published => self.commit_artifact(),
            OwnerState::Committed => self.settle(),
            OwnerState::Done | OwnerState::Interrupted => unreachable!(),
        }
    }
    fn reserve(&mut self) -> Result<()> {
        // Authenticate the immutable old command before any native preflight.
        {
            let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
            current(&self.coordinator.store, &self.core)?;
            if let Some(j) = read_journal(&self.coordinator.store, artifact_id(&self.command))? {
                if j.request != json(&self.command)? {
                    return Err(invalid());
                }
                let committed = j.receipt(true).is_some();
                self.journal = Some(j);
                self.historical_owner = true;
                self.state = if committed {
                    OwnerState::Done
                } else {
                    OwnerState::Interrupted
                };
                return if committed {
                    Ok(())
                } else {
                    Err(interrupted())
                };
            }
        }
        let preflight = observation_preflight(self.workspace, &self.options)?;
        let store = &self.coordinator.store;
        let _gate = store.dispatch_guard().map_err(persist)?;
        let execution = current(store, &self.core)?;
        if read_journal(store, artifact_id(&self.command))?.is_some() {
            return Err(interrupted());
        }
        let (job, job_guard) = self
            .coordinator
            .assignment_workspaces()
            .artifact_binding(&self.core, self.command.job_id)?;
        let lifecycle = WorkspaceLifecycleService::new(store);
        let registry = lifecycle.snapshot()?;
        if registry.revision != self.command.expected_lifecycle_revision {
            return Err(stale(
                self.command.expected_lifecycle_revision,
                registry.revision,
            ));
        }
        let allocation = registry
            .allocations
            .get(&self.command.observation.workspace_id)
            .cloned()
            .ok_or_else(invalid)?;
        match_scope(self.workspace, &job, &allocation)?;
        let repository_input =
            crate::worker_repository_input::authenticate(store, &allocation, Some(&job))?;
        verify_observation_scope_current(
            self.workspace,
            &preflight,
            store,
            &allocation.binding,
            &allocation.workspace_scope,
            &self.options,
        )?;
        allocation.volume_scope.verify()?;
        let observation = WorkspaceObservationService::new(store)
            .receipt(&self.command.observation)?
            .ok_or_else(invalid)?
            .record;
        if json(&observation.binding.allocation)? != json(&allocation)?
            || observation.conflicted_path_count != 0
        {
            return Err(invalid());
        }
        // Pin the exact currently recorded observation, not a caller-supplied digest.
        let latest = WorkspaceObservationService::new(store)
            .record(allocation.binding.workspace_id)?
            .ok_or_else(invalid)?;
        if json(&latest)? != json(&observation)? {
            return Err(invalid());
        }
        let head = read_head(store, allocation.binding.workspace_id)?;
        if head.revision != self.command.expected_artifact_revision {
            return Err(stale(
                self.command.expected_artifact_revision,
                head.revision,
            ));
        }
        if head.revision >= MAX_ARTIFACT_VERSIONS {
            return Err(invalid());
        }
        let mut index = read_pending(store)?;
        if index.artifacts.len() >= MAX_PENDING_ARTIFACTS {
            return Err(invalid());
        }
        let id = artifact_id(&self.command);
        let mut guards = self.workspace.projection_guards().to_vec();
        guards.push(job_guard);
        guards.push(ProjectionGuard {
            key: execution::KEY.into(),
            expected_revision: execution.revision,
        });
        guards.push(ProjectionGuard {
            key: observation_key(allocation.binding.workspace_id),
            expected_revision: observation.binding.revision,
        });
        guards.push(ProjectionGuard {
            key: "workspace.lifecycle.v1".into(),
            expected_revision: registry.revision,
        });
        guards.push(ProjectionGuard {
            key: head_key(allocation.binding.workspace_id),
            expected_revision: head.revision,
        });
        guards.extend(repository_input.guards.clone());
        guards = crate::worker_repository_input::unique_guards(guards)?;
        let consumption = repository_input.pin()?;
        let journal = Journal {
            owner_nonce: self.owner_nonce,
            revision: 1,
            artifact_id: id,
            request: json(&self.command)?,
            request_digest: digest(&self.command)?,
            source: WorkerArtifactSource {
                consumption,
                job,
                observation,
                allocation,
                core_instance: self.core.instance(),
                core_generation: self.core.generation(),
                lifecycle_operation_id: workspace_lifecycle::operation_id(&fence_command(id)),
            },
            phase: ArtifactPhase::Reserved,
            artifact: None,
            guards,
            fence_guards: Vec::new(),
        };
        index.revision = index.revision.checked_add(1).ok_or_else(integrity)?;
        index.artifacts.push(id);
        index.source = Some((id, 1));
        self.pending = Some(PendingCommit {
            journal,
            index: Some(index),
            head: None,
            next: OwnerState::Reserved,
        });
        drop(_gate);
        self.flush_pending()
    }
    fn fence(&mut self) -> Result<()> {
        if self.lifecycle_attempted {
            self.state = OwnerState::Interrupted;
            return Err(interrupted());
        }
        self.lifecycle_attempted = true;
        let j = self.journal.as_ref().ok_or_else(integrity)?;
        let request = LifecycleRequest {
            command_id: fence_command(j.artifact_id),
            expected_revision: self.command.expected_lifecycle_revision,
            target: LifecycleTarget::Workspace {
                workspace_id: j.source.allocation.binding.workspace_id,
            },
            kind: LifecycleKind::ObserveWorkspace,
            operation_digest: j.request_digest.clone(),
        };
        let result =
            WorkspaceLifecycleService::new(&self.coordinator.store).begin(&self.core, &request);
        match result {
            Ok(permit) => self.permit = Some(permit),
            Err(e) => {
                self.state = OwnerState::Interrupted;
                return Err(e);
            }
        }
        #[cfg(test)]
        if self.fail_lifecycle_ack == Some(false) {
            self.state = OwnerState::Interrupted;
            return Err(persist("Synthetic lost lifecycle Intent acknowledgment"));
        }
        if let Err(e) = self
            .permit
            .as_mut()
            .ok_or_else(integrity)?
            .start_observation()
        {
            self.state = OwnerState::Interrupted;
            return Err(e);
        }
        #[cfg(test)]
        if self.fail_lifecycle_ack == Some(true) {
            self.state = OwnerState::Interrupted;
            return Err(persist("Synthetic lost lifecycle Started acknowledgment"));
        }
        let mut j = j.clone();
        j.revision += 1;
        j.phase = ArtifactPhase::Reading;
        j.fence_guards = self
            .permit
            .as_ref()
            .ok_or_else(integrity)?
            .observation_guards()?;
        // The lifecycle start advances registry/execution fences. All other
        // exact original guards stay pinned; they are never refreshed on retry.
        j.guards
            .retain(|g| !j.fence_guards.iter().any(|f| f.key == g.key));
        j.guards.extend(j.fence_guards.clone());
        self.pending = Some(PendingCommit {
            journal: j,
            index: None,
            head: None,
            next: OwnerState::Fenced,
        });
        self.flush_pending()
    }
    fn capture(&mut self) -> Result<()> {
        self.validate_live()?;
        // Any attempt to read changing source consumes this retained staging step.
        self.state = OwnerState::Interrupted;
        let j = self.journal.as_ref().ok_or_else(integrity)?;
        let input = crate::worker_repository_input::authenticate(
            &self.coordinator.store,
            &j.source.allocation,
            Some(&j.source.job),
        )?;
        if input.pin()? != j.source.consumption {
            return Err(integrity());
        }
        let baseline = input.open(
            &self.coordinator.store,
            self.blobs,
            &self.options.cancellation,
            &|| self.validate_live(),
        )?;
        let authenticated = j.source.observation.open(self.blobs)?;
        let managed = self
            .workspace
            .snapshot()
            .repository
            .as_ref()
            .ok_or_else(integrity)?;
        let fresh = observe_worker_output_tree(
            &baseline,
            managed,
            self.workspace.directory_fd(),
            EditedTreeLimits::default(),
            &self.options.cancellation,
        )
        .map_err(source_error)?;
        if json(&fresh)? != *authenticated.tree() {
            return Err(invalid());
        }
        let captured = capture_worker_output(
            &baseline,
            managed,
            self.workspace.directory_fd(),
            &fresh,
            EditedTreeLimits::default(),
            &self.options.cancellation,
        )
        .map_err(source_error)?;
        self.validate_live()?;
        self.captured = Some(captured);
        self.state = OwnerState::Captured;
        Ok(())
    }
    fn stage_manifest(&mut self) -> Result<()> {
        self.validate_live()?;
        let captured = self.captured.as_ref().ok_or_else(integrity)?;
        let archive = codec::describe(captured.snapshot(), &self.options.cancellation)?;
        let mut j = self.journal.as_ref().ok_or_else(integrity)?.clone();
        j.revision += 1;
        j.phase = ArtifactPhase::ManifestStaged;
        j.artifact = Some(WorkerArtifactRecord {
            artifact_id: j.artifact_id,
            revision: self.command.expected_artifact_revision + 1,
            source: j.source.clone(),
            working_tree_digest: captured.working_tree_digest().to_owned(),
            archive,
            execution_available: false,
        });
        self.pending = Some(PendingCommit {
            journal: j,
            index: None,
            head: None,
            next: OwnerState::Staged,
        });
        self.flush_pending()
    }
    fn commit_artifact(&mut self) -> Result<()> {
        self.validate_live()?;
        let store = &self.coordinator.store;
        let _gate = store.dispatch_guard().map_err(persist)?;
        current(store, &self.core)?;
        let mut j = self.journal.as_ref().ok_or_else(integrity)?.clone();
        j.revision += 1;
        j.phase = ArtifactPhase::Committed;
        let mut head = read_head(store, j.source.allocation.binding.workspace_id)?;
        if head.revision != self.command.expected_artifact_revision {
            return Err(stale(
                self.command.expected_artifact_revision,
                head.revision,
            ));
        }
        head.revision = head.revision.checked_add(1).ok_or_else(integrity)?;
        head.artifacts.push(j.artifact_id);
        head.source = Some((j.artifact_id, j.revision));
        self.pending = Some(PendingCommit {
            journal: j,
            index: None,
            head: Some(head),
            next: OwnerState::Committed,
        });
        drop(_gate);
        self.flush_pending()
    }
    fn settle(&mut self) -> Result<()> {
        let j = self.journal.as_ref().ok_or_else(integrity)?;
        let record = j.artifact.as_ref().ok_or_else(integrity)?;
        self.permit
            .as_ref()
            .ok_or_else(integrity)?
            .finish_observation(&digest(record)?)?;
        let store = &self.coordinator.store;
        let _gate = store.dispatch_guard().map_err(persist)?;
        current(store, &self.core)?;
        let mut index = read_pending(store)?;
        if !index.artifacts.contains(&j.artifact_id) {
            return Err(integrity());
        }
        let mut next = j.clone();
        next.revision += 1;
        next.phase = ArtifactPhase::Settled;
        index.revision = index.revision.checked_add(1).ok_or_else(integrity)?;
        index.artifacts.retain(|id| *id != j.artifact_id);
        index.source = Some((j.artifact_id, next.revision));
        // Settlement already authenticated the original claim. This final index
        // acknowledgment uses current core only, never newly acquired read authority.
        next.guards = vec![core_guard(store, &self.core)?];
        self.pending = Some(PendingCommit {
            journal: next,
            index: Some(index),
            head: None,
            next: OwnerState::Done,
        });
        drop(_gate);
        self.flush_pending()
    }
    fn validate_live(&self) -> Result<()> {
        let j = self.journal.as_ref().ok_or_else(integrity)?;
        let preflight = observation_preflight(self.workspace, &self.options)?;
        let store = &self.coordinator.store;
        let _gate = store.dispatch_guard().map_err(persist)?;
        current(store, &self.core)?;
        verify_observation_scope_current(
            self.workspace,
            &preflight,
            store,
            &j.source.allocation.binding,
            &j.source.allocation.workspace_scope,
            &self.options,
        )?;
        j.source.allocation.volume_scope.verify()?;
        if self
            .permit
            .as_ref()
            .ok_or_else(integrity)?
            .observation_guards()?
            != j.fence_guards
        {
            return Err(invalid());
        }
        for g in &j.guards {
            let actual = store
                .load_projection(&g.key)
                .map_err(persist)?
                .map_or(0, |p| p.revision);
            if actual != g.expected_revision {
                return Err(stale(g.expected_revision, actual));
            }
        }
        Ok(())
    }
    fn flush_pending(&mut self) -> Result<()> {
        let pending = self.pending.as_ref().ok_or_else(integrity)?;
        let store = &self.coordinator.store;
        {
            let _gate = store.dispatch_guard().map_err(persist)?;
            current(store, &self.core)?;
            if acknowledged(store, pending)? {
                self.journal = Some(pending.journal.clone());
                self.state = pending.next;
                self.pending = None;
                return Ok(());
            }
        }
        // Fresh commit retries recheck held physical identity. Exact already-
        // committed acknowledgments above never infer renewed read authority.
        let preflight = if pending.journal.phase != ArtifactPhase::Settled {
            Some(observation_preflight(self.workspace, &self.options)?)
        } else {
            None
        };
        let gate = store.dispatch_guard().map_err(persist)?;
        current(store, &self.core)?;
        if !acknowledged(store, pending)? {
            if let Some(preflight) = &preflight {
                let j = &pending.journal;
                verify_observation_scope_current(
                    self.workspace,
                    preflight,
                    store,
                    &j.source.allocation.binding,
                    &j.source.allocation.workspace_scope,
                    &self.options,
                )?;
                j.source.allocation.volume_scope.verify()?;
                if j.revision > 1
                    && self
                        .permit
                        .as_ref()
                        .ok_or_else(integrity)?
                        .observation_guards()?
                        != j.fence_guards
                {
                    return Err(invalid());
                }
            }
            persist_pending(store, &gate, pending)?;
            #[cfg(test)]
            if self.fail_ack_revision == Some(pending.journal.revision) {
                self.fail_ack_revision = None;
                return Err(persist("Synthetic lost artifact commit acknowledgment"));
            }
        }
        self.journal = Some(pending.journal.clone());
        self.state = pending.next;
        self.pending = None;
        Ok(())
    }
}

fn match_scope(
    workspace: &dyn WorkspaceObservationAccess,
    job: &WorkspacePreparationView,
    allocation: &WorkspaceAllocation,
) -> Result<()> {
    if workspace.binding().kind != WorkspaceKind::Worker
        || workspace.binding() != &allocation.binding
        || job.workspace_id != workspace.binding().workspace_id
        || job.project_id.to_string() != workspace.binding().project_id
        || workspace.binding().assignment_id.as_deref()
            != Some(job.request.assignment_id.to_string().as_str())
        || job.volume_id != allocation.volume_id
        || job.capture_id != allocation.capture_id
        || workspace.volume_id() != allocation.volume_id
        || workspace.volume_uuid() != allocation.volume_uuid
        || workspace.root() != allocation.workspace_scope.canonical_path
        || workspace.volume_root() != allocation.volume_scope.canonical_path
    {
        return Err(invalid());
    }
    Ok(())
}
fn validate_command(c: &WorkerArtifactCommand) -> Result<()> {
    if c.command_id.is_empty()
        || c.command_id.len() > 128
        || !c
            .command_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
        || c.job_id.is_nil()
        || c.observation.workspace_id.is_nil()
        || c.expected_artifact_revision >= MAX_ARTIFACT_VERSIONS
        || c.observation.expected_revision == u64::MAX
        || c.expected_lifecycle_revision == u64::MAX
    {
        return Err(invalid());
    }
    let o = &c.observation;
    if o.command_id.is_empty()
        || o.command_id.len() > 128
        || !o
            .command_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
        || o.expected_lifecycle_revision == u64::MAX
    {
        return Err(invalid());
    }
    bounded(c)?;
    Ok(())
}
fn current(store: &Store, session: &CoreSession) -> Result<crate::execution::ExecutionSnapshot> {
    let state = ExecutionAuthority::new(store).snapshot()?;
    if state.core_instance != Some(session.instance())
        || state.core_generation != session.generation()
    {
        return Err(invalid());
    }
    Ok(state)
}
fn core_guard(store: &Store, session: &CoreSession) -> Result<ProjectionGuard> {
    Ok(ProjectionGuard {
        key: execution::KEY.into(),
        expected_revision: current(store, session)?.revision,
    })
}
fn artifact_id(c: &WorkerArtifactCommand) -> Uuid {
    let hash = Sha256::digest(format!("CodeSwitchOS/worker-artifact/v1/{}", c.command_id));
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash[..16]);
    Uuid::from_bytes(bytes)
}
fn fence_command(id: Uuid) -> String {
    format!("artifact-fence-{id}")
}
fn observation_key(id: Uuid) -> String {
    format!("workspace.observation.v1.{id}")
}
fn json(v: &impl Serialize) -> Result<Value> {
    serde_json::to_value(v).map_err(persist)
}
fn bounded(v: &impl Serialize) -> Result<Value> {
    let bytes = serde_json::to_vec(v).map_err(persist)?;
    if bytes.len() > MAX_METADATA {
        return Err(invalid());
    }
    serde_json::from_slice(&bytes).map_err(persist)
}
fn digest(v: &impl Serialize) -> Result<String> {
    // Canonical Value ordering keeps the live command and its authenticated
    // saved representation byte-identical for hashing.
    Ok(hex_digest(&serde_json::to_vec(&json(v)?).map_err(persist)?))
}
fn hex_digest(v: &[u8]) -> String {
    format!("{:x}", Sha256::digest(v))
}
fn valid_hash(v: &str) -> bool {
    v.len() == 64
        && v.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn persist(e: impl std::fmt::Display) -> Error {
    Error::Persistence(e.to_string())
}
fn invalid() -> Error {
    Error::InvalidState("Worker artifact scope or state is not eligible".into())
}
fn integrity() -> Error {
    Error::InvalidState("Worker artifact evidence could not be authenticated".into())
}
fn interrupted() -> Error {
    Error::InvalidState("Worker artifact staging was interrupted; the read-only lifecycle fence requires reconciliation".into())
}
fn source_error(_: codeswitch_workspace::Error) -> Error {
    Error::InvalidState(
        "Worker output could not be captured within its authenticated observation and limits"
            .into(),
    )
}
fn stale(expected: u64, actual: u64) -> Error {
    Error::StaleRevision { expected, actual }
}

#[cfg(test)]
#[path = "worker_artifact/tests.rs"]
mod tests;

/// Immutable archive bytes for the trusted repository-input producer. No source
/// filesystem access or owner construction; callers retain core/lifecycle fences.
pub(crate) fn open_authenticated_input(
    store: &Store,
    expected: &crate::project_checks::artifact_requests::ArtifactCheckPin,
    blobs: &BlobStore,
    stop: &codeswitch_workspace::VolumeCancellation,
    check: &dyn Fn() -> Result<()>,
) -> Result<Snapshot> {
    check()?;
    let original = authenticated_check_input(store, expected.artifact_id)?;
    if crate::project_checks::artifact_requests::ArtifactCheckPin::from_record(&original.record)
        != *expected
    {
        return Err(integrity());
    }
    let snapshot = original
        .record
        .archive
        .open_controlled(blobs, Some(stop), check)?;
    check()?;
    let after = authenticated_check_input(store, expected.artifact_id)?;
    if json(&original.record)? != json(&after.record)? {
        return Err(integrity());
    }
    Ok(snapshot)
}
