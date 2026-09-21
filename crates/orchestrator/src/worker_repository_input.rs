//! Authenticated separation of common project capture lineage from the exact
//! artifact-derived initial worker tree. Neither is reconstructed as the other.
use crate::{
    artifact_dependencies,
    capture_archive::CaptureRecord,
    managed_workspace::consumption::{self, ArtifactConsumptionPin, ArtifactConsumptionRecord},
    workspace_jobs::{self, WorkspacePreparationView},
    workspace_lifecycle::WorkspaceAllocation,
    Error, Result,
};
use codeswitch_storage::{BlobStore, ProjectionGuard, Store};
use codeswitch_workspace::{Snapshot, VolumeCancellation};

pub(crate) struct RepositoryInput {
    pub capture: CaptureRecord,
    pub consumption: Option<ArtifactConsumptionRecord>,
    pub guards: Vec<ProjectionGuard>,
}
impl RepositoryInput {
    pub fn snapshot_id(&self) -> &str {
        self.consumption
            .as_ref()
            .map_or(&self.capture.snapshot_id, |r| {
                &r.input.selected.artifact.snapshot_id
            })
    }
    pub fn capture_digest(&self) -> &str {
        self.consumption
            .as_ref()
            .map_or(&self.capture.capture_digest, |r| {
                &r.input.selected.artifact.capture_digest
            })
    }
    pub fn pin(&self) -> Result<Option<ArtifactConsumptionPin>> {
        self.consumption.as_ref().map(consumption::pin).transpose()
    }
    pub fn open(
        &self,
        store: &Store,
        blobs: &BlobStore,
        stop: &VolumeCancellation,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Snapshot> {
        check()?;
        let snapshot = if let Some(consumed) = &self.consumption {
            crate::worker_artifact::open_authenticated_input(
                store,
                &consumed.input.selected.artifact,
                blobs,
                stop,
                check,
            )?
        } else {
            self.capture.open_with_cancellation(blobs, stop)?
        };
        check()?;
        Ok(snapshot)
    }
    pub fn require_current(&self, store: &Store) -> Result<Vec<ProjectionGuard>> {
        let Some(consumed) = &self.consumption else {
            return Ok(self.guards.clone());
        };
        let (current, mut guards) = artifact_dependencies::current_selection(
            store,
            &consumed.input.scope,
            &consumed.input.selected,
        )?;
        if artifact_dependencies::json(&current)? != artifact_dependencies::json(&consumed.input)? {
            return Err(invalid());
        }
        guards.extend(self.guards.clone());
        Ok(guards)
    }
}
pub(crate) fn authenticate(
    store: &Store,
    allocation: &WorkspaceAllocation,
    job: Option<&WorkspacePreparationView>,
) -> Result<RepositoryInput> {
    let (capture, _) = artifact_dependencies::baseline(store, allocation.capture_id)?;
    if capture.project_id.to_string() != allocation.binding.project_id {
        return Err(invalid());
    }
    let mut guards = vec![ProjectionGuard {
        key: format!("workspace.capture.v1.{}", capture.capture_id),
        expected_revision: capture.revision,
    }];
    let pointed = workspace_jobs::dependency_input(store, allocation.binding.workspace_id)?;
    if let Some(job) = job {
        if job.capture_id != capture.capture_id
            || job.snapshot_id != capture.snapshot_id
            || job.capture_digest != capture.capture_digest
            || job.workspace_id != allocation.binding.workspace_id
            || job.volume_id != allocation.volume_id
        {
            return Err(invalid());
        }
        let original = workspace_jobs::authenticated_job_input(store, job)?;
        if artifact_dependencies::json(&original)?
            != artifact_dependencies::json(&pointed.as_ref().map(|(_, input, _)| input))?
        {
            return Err(invalid());
        }
    }
    let consumption = if let Some((job, input, more)) = pointed {
        let (record, _, proof) = consumption::authenticate(store, allocation.binding.workspace_id)?;
        let repo = record.repository.as_ref().ok_or_else(invalid)?;
        if record.job_id != job.job_id
            || artifact_dependencies::json(&record.input)? != artifact_dependencies::json(&input)?
            || record.original_capture_id != capture.capture_id
            || record.original_snapshot_id != capture.snapshot_id
            || record.original_capture_digest != capture.capture_digest
            || repo.binding != allocation.binding
            || repo.volume_id != allocation.volume_id
            || repo.volume_uuid != allocation.volume_uuid
            || repo.root != allocation.workspace_scope.canonical_path
            || record.destination.mount_path.as_ref()
                != Some(&allocation.volume_scope.canonical_path)
        {
            return Err(invalid());
        }
        let observed = record.observation.as_ref().ok_or_else(invalid)?;
        if observed.root_identity.device != allocation.workspace_scope.identity.device
            || observed.root_identity.inode != allocation.workspace_scope.identity.inode
        {
            return Err(invalid());
        }
        guards.extend(more);
        guards.extend(proof);
        Some(record)
    } else {
        None
    };
    let input = RepositoryInput {
        capture,
        consumption,
        guards,
    };
    if input.snapshot_id() != allocation.snapshot_id
        || input.capture_digest() != allocation.capture_digest
    {
        return Err(invalid());
    }
    Ok(input)
}
/// Requires a real consumption when the approved assignment has a dependency.
/// Called under the same dispatch gate as writer/model/input/tool authority.
pub(crate) fn require_assignment(
    store: &Store,
    allocation: &WorkspaceAllocation,
    job: Option<&WorkspacePreparationView>,
    assignment: &crate::plans::ApprovedAssignment,
) -> Result<RepositoryInput> {
    let input = authenticate(store, allocation, job)?;
    match &input.consumption {
        None if assignment.depends_on.is_empty() => {}
        Some(record)
            if assignment.id == record.input.scope.consumer_assignment_id
                && assignment.generation == record.input.scope.consumer_assignment_generation
                && assignment.depends_on == [record.input.scope.producer_assignment_id] => {}
        _ => return Err(artifact_dependencies::stale()),
    }
    // Each caller collects require_current's guards immediately before its
    // transaction; do not authenticate the same dependency a second time here.
    Ok(input)
}
fn invalid() -> Error {
    Error::InvalidState("Exact worker repository input provenance is inconsistent".into())
}

pub(crate) fn unique_guards(guards: Vec<ProjectionGuard>) -> Result<Vec<ProjectionGuard>> {
    let mut values = std::collections::BTreeMap::new();
    for guard in guards {
        if values
            .insert(guard.key.clone(), guard.expected_revision)
            .is_some_and(|old| old != guard.expected_revision)
        {
            return Err(invalid());
        }
    }
    Ok(values
        .into_iter()
        .map(|(key, expected_revision)| ProjectionGuard {
            key,
            expected_revision,
        })
        .collect())
}
