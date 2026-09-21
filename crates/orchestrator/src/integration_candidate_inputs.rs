use super::*;
use crate::workspace_jobs::{
    WorkspacePreparationStage, WorkspacePreparationStatus, WorkspacePreparationView,
};

pub(super) struct Inputs {
    pub capture: CaptureRecord,
    pub proofs: IntegrationInputProofs,
    pub source_scopes: [crate::execution::PhysicalScope; 2],
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TeamBaseline {
    revision: u64,
    project_id: Uuid,
    team_id: Uuid,
    plan_hash: String,
    capture_id: Uuid,
    snapshot_id: String,
    capture_digest: String,
}

pub(super) fn current_inputs(
    service: &CoordinatorService,
    session: &CoreSession,
    request: &IntegrationCandidateRequest,
) -> Result<(Inputs, Vec<ProjectionGuard>)> {
    let mut guards = vec![registered(
        service,
        session,
        request.selection.expected_project_id,
    )?];
    let (selection, selected) = service.selected_plan_bounded(&request.selection)?;
    if selected
        .iter()
        .find(|g| g.key == PROJECTION_KEY)
        .is_none_or(|g| g.expected_revision != request.expected_project_revision)
    {
        return Err(invalid());
    }
    guards.extend(selected);
    let team = PlanRegistry::new(&service.store)
        .snapshot(selection.team_id)?
        .ok_or_else(invalid)?;
    let plan = team
        .approved
        .as_ref()
        .filter(|_| team.status == TeamPlanStatus::Approved)
        .ok_or_else(invalid)?;
    if team.revision != request.expected_team_revision
        || team.project_id != selection.project_id
        || team.conversation_id != selection.conversation_id
        || team.supervisor_id != selection.supervisor_id
        || team.supervisor_provider != selection.supervisor_provider
        || plan.revision != request.approved_plan_revision
        || plan.content_hash != request.approved_plan_hash
        || plan.assignments.len() != 2
    {
        return Err(invalid());
    }
    guards.push(ProjectionGuard {
        key: plans::projection_key(team.team_id),
        expected_revision: team.revision,
    });
    let (inputs, artifacts, source_guards) = source_inputs(&service.store, request)?;
    guards.extend(source_guards);
    for artifact in &artifacts {
        let assignment = plan
            .assignments
            .iter()
            .find(|a| {
                a.id == artifact.source.job.request.assignment_id
                    && a.generation == artifact.source.job.request.assignment_generation
            })
            .ok_or_else(invalid)?;
        let input = crate::worker_repository_input::require_assignment(
            &service.store,
            &artifact.source.allocation,
            Some(&artifact.source.job),
            assignment,
        )?;
        if input.pin()? != artifact.source.consumption {
            return Err(invalid());
        }
        if let Some(consumed) = &input.consumption {
            if !request.artifacts.iter().any(|p| {
                p.assignment_id == consumed.input.scope.producer_assignment_id
                    && p.assignment_generation
                        == consumed.input.scope.producer_assignment_generation
                    && p.artifact == consumed.input.selected.artifact
            }) {
                return Err(Error::InvalidState("Integration must include the exact producer version actually consumed by its dependent worker".into()));
            }
        }
        guards.extend(input.require_current(&service.store)?);
        let (job, guard) = service
            .assignment_workspaces()
            .artifact_binding(session, artifact.source.job.job_id)?;
        if immutable_job(&job)? != immutable_job(&artifact.source.job)? {
            return Err(invalid());
        }
        guards.push(guard);
    }
    Ok((
        inputs,
        crate::worker_repository_input::unique_guards(guards)?,
    ))
}
fn immutable_job(job: &WorkspacePreparationView) -> Result<Value> {
    let mut job = job.clone();
    job.revision = 1;
    job.stage = WorkspacePreparationStage::Journaled;
    job.status = WorkspacePreparationStatus::Pending;
    json(&job)
}
pub(super) fn historical_inputs(
    service: &CoordinatorService,
    record: &IntegrationCandidateRecord,
) -> Result<Inputs> {
    let (inputs, _, _) = source_inputs(&service.store, &record.request)?;
    if inputs.proofs != record.inputs {
        return Err(invalid());
    }
    Ok(inputs)
}
pub(super) fn source_inputs(
    store: &Store,
    request: &IntegrationCandidateRequest,
) -> Result<(Inputs, [WorkerArtifactRecord; 2], Vec<ProjectionGuard>)> {
    let left = authenticated_check_input(store, request.artifacts[0].artifact.artifact_id)?;
    let right = authenticated_check_input(store, request.artifacts[1].artifact.artifact_id)?;
    let mut guards = left.guards.clone();
    guards.extend(right.guards.clone());
    let sources = [&left, &right];
    for (input, pin) in sources.iter().zip(&request.artifacts) {
        let r = &input.record;
        let job = &r.source.job;
        let allocation = &r.source.allocation;
        let repository_input =
            crate::worker_repository_input::authenticate(store, allocation, Some(job))?;
        if repository_input.pin()? != r.source.consumption {
            return Err(invalid());
        }
        guards.extend(repository_input.guards);
        if ArtifactCheckPin::from_record(r) != pin.artifact
            || job.project_id != request.selection.expected_project_id
            || job.team_id != request.selection.expected_team_id
            || job.request.selection.expected_selection_revision
                != request.selection.expected_selection_revision
            || job.request.assignment_id != pin.assignment_id
            || job.request.assignment_generation != pin.assignment_generation
            || job.request.approved_plan_revision != request.approved_plan_revision
            || job.request.approved_plan_hash != request.approved_plan_hash
            || allocation.binding.workspace_id != job.workspace_id
            || allocation.binding.kind != crate::managed_workspace::WorkspaceKind::Worker
            || allocation.binding.project_id != job.project_id.to_string()
            || allocation.binding.assignment_id.as_deref()
                != Some(pin.assignment_id.to_string().as_str())
            || allocation.capture_id != job.capture_id
            || r.source.observation.conflicted_path_count != 0
            || r.execution_available
            || r.raw_bytes() > SnapshotMergeLimits::default().snapshot.max_total_bytes
            || r.file_count() > SnapshotMergeLimits::default().snapshot.max_files
        {
            return Err(invalid());
        }
    }
    let l = &left.record.source;
    let r = &right.record.source;
    if l.job.job_id == r.job.job_id
        || l.job.workspace_id == r.job.workspace_id
        || l.job.capture_id != r.job.capture_id
        || l.job.snapshot_id != r.job.snapshot_id
        || l.job.capture_digest != r.job.capture_digest
        || overlaps(&l.allocation.workspace_scope, &r.allocation.workspace_scope)
    {
        return Err(invalid());
    }
    // Both original authenticated jobs agree on this immutable per-plan pin.
    // A later project-wide baseline selection neither replaces nor invents it.
    let team_key = format!(
        "workspace.team-baseline.v1.{}.{}",
        request.selection.expected_team_id, request.approved_plan_hash
    );
    let team_pin = projection(store, &team_key)?.ok_or_else(invalid)?;
    let expected = TeamBaseline {
        revision: 1,
        project_id: request.selection.expected_project_id,
        team_id: request.selection.expected_team_id,
        plan_hash: request.approved_plan_hash.clone(),
        capture_id: l.job.capture_id,
        snapshot_id: l.job.snapshot_id.clone(),
        capture_digest: l.job.capture_digest.clone(),
    };
    if team_pin.revision != 1 || team_pin.value != json(&expected)? {
        return Err(invalid());
    }
    guards.push(ProjectionGuard {
        key: team_key,
        expected_revision: 1,
    });
    let capture_key = format!("workspace.capture.v1.{}", l.job.capture_id);
    let capture = CaptureArchiveService::new(store)
        .record(l.job.capture_id)?
        .ok_or_else(invalid)?;
    let capture_projection = projection(store, &capture_key)?.ok_or_else(invalid)?;
    let command_id = store
        .latest_command_id(&capture_key)
        .map_err(persist)?
        .ok_or_else(invalid)?;
    let evidence = store
        .load_command_evidence(&capture_key, &command_id)
        .map_err(persist)?
        .ok_or_else(invalid)?;
    // record() validates encoded archive constraints; the original command
    // authenticates metadata rather than trusting a mutable capture projection.
    let event = evidence.events.first().ok_or_else(invalid)?;
    if capture_projection.revision != 1
        || evidence.result.revision != 1
        || evidence.result.duplicate
        || evidence.events.len() != 1
        || evidence.projection != capture_projection.value
        || evidence.projection.get("capture") != Some(&json(&capture)?)
        || event.project_id != request.selection.expected_project_id.to_string()
        || event.kind != "baselineCaptured"
        || event.payload["captureId"] != json(&capture.capture_id)?
        || event.payload["snapshotId"] != capture.snapshot_id
        || event.payload["captureDigest"] != capture.capture_digest
        || capture.project_id != request.selection.expected_project_id
        || capture.snapshot_id != l.job.snapshot_id
        || capture.capture_digest != l.job.capture_digest
    {
        return Err(invalid());
    }
    let limits = SnapshotMergeLimits::default().snapshot;
    if capture.limits.max_file_bytes > limits.max_file_bytes
        || capture.limits.max_total_bytes > limits.max_total_bytes
        || capture.limits.max_files > limits.max_files
    {
        return Err(Error::InvalidState(
            "Integration baseline archive exceeds the bounded merge decoder limits".into(),
        ));
    }
    guards.push(ProjectionGuard {
        key: capture_key,
        expected_revision: 1,
    });
    let proof =
        |r: &WorkerArtifactRecord, e: &CommandEvidence| -> Result<IntegrationArtifactSource> {
            Ok(IntegrationArtifactSource {
                job_id: r.source.job.job_id,
                workspace_id: r.source.job.workspace_id,
                record_digest: digest(r)?,
                publication: source(&format!("artifact:{}:4", r.artifact_id), e)?,
            })
        };
    let proofs = IntegrationInputProofs {
        baseline: IntegrationBaselinePin {
            capture_id: capture.capture_id,
            snapshot_id: capture.snapshot_id.clone(),
            capture_digest: capture.capture_digest.clone(),
            archive_digest: capture.archive_digest.clone(),
            record_digest: digest(&capture)?,
            publication: source(&command_id, &evidence)?,
        },
        artifacts: [
            proof(&left.record, &left.publication)?,
            proof(&right.record, &right.publication)?,
        ],
        team_baseline_digest: digest(&expected)?,
    };
    Ok((
        Inputs {
            capture,
            proofs,
            source_scopes: [
                left.record.source.allocation.workspace_scope.clone(),
                right.record.source.allocation.workspace_scope.clone(),
            ],
        },
        [left.record, right.record],
        guards,
    ))
}
fn overlaps(
    left: &crate::execution::PhysicalScope,
    right: &crate::execution::PhysicalScope,
) -> bool {
    left.canonical_path.starts_with(&right.canonical_path)
        || right.canonical_path.starts_with(&left.canonical_path)
        || left.ancestors.contains(&right.identity)
        || right.ancestors.contains(&left.identity)
}
pub(super) fn source(command: &str, evidence: &CommandEvidence) -> Result<CheckSource> {
    let event = evidence.events.first().ok_or_else(invalid)?;
    let id = Uuid::parse_str(&event.id).map_err(|_| invalid())?;
    if id.is_nil()
        || id.to_string() != event.id
        || event.sequence == 0
        || evidence.result.revision == 0
    {
        return Err(invalid());
    }
    Ok(CheckSource {
        command_id: command.into(),
        event_id: event.id.clone(),
        event_sequence: event.sequence,
        revision: evidence.result.revision,
    })
}
