//! Passive publication readiness: exact immutable check evidence plus complete
//! Git/merge file equality. This never issues publication or check authority.
use super::{journal, persistence, publication, unavailable, Result};
use crate::{
    execution::CoreSession,
    integration_candidate::authenticated_preparation_source,
    integration_check_evidence::{
        exact_observation_under_dispatch, NativeCheckEvidenceReadResult, NativeCheckEvidenceRef,
    },
    integration_checks::{self, CheckCommandOutcome},
    project_lifecycle::active_project_fence,
    service::CoordinatorService,
};
use codeswitch_storage::{BlobStore, DispatchGuard, ProjectionGuard};
use codeswitch_workspace::{
    source_control::{GitLaunchObservation, NativeGitRead},
    VolumeCancellation,
};
use serde::Serialize;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PublicationCheckBlocker {
    TreeMismatch,
    SyntheticCheckRuntime,
    CheckDidNotExitZero,
    IncompleteOutput,
    CheckTreeChanged,
    StaleCheckInputs,
    DescendantsUnverified,
    WorkspaceUnreconciled,
    CandidateUnvalidated,
    RequiredSelectionMissing,
    RequiredChecksIncomplete,
    RequiredCheckFailed,
    RequiredChecksUnverified,
    PublicationReviewRequired,
    PublicationApprovalRequired,
    QualifiedPublicationRuntimeRequired,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RequiredCheckStatus {
    Incomplete,
    Failed,
    Unverified,
    Verified,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicationCheckEvidence {
    pub project: Uuid,
    pub original: Uuid,
    pub preview_digest: String,
    pub commit: String,
    pub tree: String,
    pub candidate: Uuid,
    pub merge_digest: String,
    pub tree_matches: bool,
    pub required_check_count: usize,
    pub observed_check_count: usize,
    pub required_check_status: RequiredCheckStatus,
    pub native_check: NativeCheckEvidenceReadResult,
    pub blockers: Vec<PublicationCheckBlocker>,
}
fn source_guards(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    core: &CoreSession,
    project: Uuid,
) -> Result<(Vec<ProjectionGuard>, u64)> {
    let core_guard = journal::current_core(service, gate, core)?;
    let catalog = service.project_catalog(core)?;
    if !catalog.projects.iter().any(|p| p.id == project.to_string()) {
        return Err(unavailable());
    }
    let lifecycle = active_project_fence(&service.store, project)?;
    Ok((
        vec![
            core_guard,
            lifecycle.projection_guard,
            ProjectionGuard {
                key: crate::service::PROJECTION_KEY.into(),
                expected_revision: catalog.project_revision,
            },
            ProjectionGuard {
                key: crate::service::projects::KEY.into(),
                expected_revision: catalog.revision,
            },
        ],
        lifecycle.generation,
    ))
}
fn stopped(stop: &VolumeCancellation) -> Result<()> {
    if stop.is_cancelled() {
        Err(unavailable())
    } else {
        Ok(())
    }
}
/// Read-only selection and actual native sources; not renderer-issued approval.
pub(super) struct Selection<'a> {
    pub(super) project: Uuid,
    pub(super) original: Uuid,
    pub(super) check: &'a NativeCheckEvidenceRef,
}
pub(super) fn publish<T>(
    service: &CoordinatorService,
    core: &CoreSession,
    blobs: &BlobStore,
    stop: &VolumeCancellation,
    selected: Selection<'_>,
    publish: impl FnOnce(PublicationCheckEvidence) -> T,
) -> Result<T> {
    let Selection {
        project,
        original,
        check,
    } = selected;
    stopped(stop)?;
    if project != check.project_id {
        return Err(unavailable());
    }
    let (guards, lifecycle, preview, observation) = {
        let gate = service.store.dispatch_guard().map_err(persistence)?;
        let (guards, lifecycle) = source_guards(service, &gate, core, project)?;
        let preview = publication::read(service, &gate, project, original)?;
        exact_observation_under_dispatch(service, check, lifecycle)?;
        let observation =
            integration_checks::authenticated_observation(&service.store, check.batch_id, 0)?
                .ok_or_else(unavailable)?;
        if observation
            .record()
            .preparation
            .command
            .selection
            .expected_project_id
            != project
        {
            return Err(unavailable());
        }
        (guards, lifecycle, preview, observation)
    };
    // Archive decode obtains its own Store gates; never call it under the gate
    // above. Original source proofs are reauthenticated before publication below.
    let candidate_id = observation
        .record()
        .preparation
        .source_candidate
        .candidate_id;
    let candidate =
        service
            .integration_candidates()
            .open(core, project, candidate_id, blobs, stop)?;
    let merged = candidate.merge().candidate().ok_or_else(unavailable)?;
    if serde_json::to_value(&candidate.receipt().record).map_err(persistence)?
        != serde_json::to_value(&observation.record().preparation.source_candidate)
            .map_err(persistence)?
    {
        return Err(unavailable());
    }
    stopped(stop)?;
    let launches = GitLaunchObservation::begin();
    let root = service.verify_working_copy_process_free(core, &preview.working_copy)?;
    let repository = NativeGitRead.open(&root).map_err(persistence)?;
    let capture = NativeGitRead
        .capture_publication(&repository, &preview.snapshot.base_commit)
        .map_err(persistence)?;
    if capture.snapshot() != &preview.snapshot {
        return Err(unavailable());
    }
    let matches = capture.matches_merged_tree(merged).map_err(persistence)?;
    stopped(stop)?;
    let gate = service.store.dispatch_guard().map_err(persistence)?;
    if source_guards(service, &gate, core, project)? != (guards, lifecycle)
        || publication::read(service, &gate, project, original)? != preview
        || service.verify_working_copy_process_free(core, &preview.working_copy)? != root
    {
        return Err(unavailable());
    }
    let after = integration_checks::authenticated_observation(&service.store, check.batch_id, 0)?
        .ok_or_else(unavailable)?;
    if after.proof() != observation.proof() {
        return Err(unavailable());
    }
    let exact_candidate = authenticated_preparation_source(&service.store, project, candidate_id)?;
    if serde_json::to_value(&exact_candidate.record).map_err(persistence)?
        != serde_json::to_value(&candidate.receipt().record).map_err(persistence)?
    {
        return Err(unavailable());
    }
    let native_check = exact_observation_under_dispatch(service, check, lifecycle)?;
    capture.revalidate().map_err(persistence)?;
    stopped(stop)?;
    if launches.finish().is_none() {
        return Err(unavailable());
    }
    let record = after.record();
    let blockers = blockers(matches, record, &native_check);
    Ok(publish(PublicationCheckEvidence {
        project,
        original,
        preview_digest: preview.content_digest,
        commit: preview.snapshot.commit,
        tree: preview.snapshot.tree,
        candidate: candidate_id,
        merge_digest: candidate.receipt().record.merge_digest.clone(),
        tree_matches: matches,
        required_check_count: record.definitions.len(),
        observed_check_count: record.results.len(),
        required_check_status: required_status(record),
        native_check,
        blockers,
    }))
}
fn blockers(
    matches: bool,
    record: &integration_checks::IntegrationCheckRecord,
    check: &NativeCheckEvidenceReadResult,
) -> Vec<PublicationCheckBlocker> {
    use PublicationCheckBlocker::*;
    let result = &check.result;
    let mut values = Vec::new();
    for (blocked, why) in [
        (!matches, TreeMismatch),
        (check.synthetic_runtime, SyntheticCheckRuntime),
        (
            result.outcome != CheckCommandOutcome::ExitZero,
            CheckDidNotExitZero,
        ),
        (!result.output_complete, IncompleteOutput),
        (!result.tree_unchanged, CheckTreeChanged),
        (!result.current_inputs, StaleCheckInputs),
        (
            !result.descendant_quiescence_verified,
            DescendantsUnverified,
        ),
        (!result.workspace_reconciled, WorkspaceUnreconciled),
        (!result.candidate_validated, CandidateUnvalidated),
        (
            record.required_selection.is_none(),
            RequiredSelectionMissing,
        ),
        (
            record.results.len() != record.definitions.len(),
            RequiredChecksIncomplete,
        ),
    ] {
        if blocked {
            values.push(why);
        }
    }
    match required_status(record) {
        RequiredCheckStatus::Failed => values.push(RequiredCheckFailed),
        RequiredCheckStatus::Unverified => values.push(RequiredChecksUnverified),
        _ => {}
    }
    // These data readers cannot attest review/approval or a qualified remote
    // runtime. Even exact content and ExitZero never create an outbound permit.
    values.extend([
        PublicationReviewRequired,
        PublicationApprovalRequired,
        QualifiedPublicationRuntimeRequired,
    ]);
    values
}

/// Aggregate every fixed selected definition/result, not just the displayed
/// immutable observation. Caller authenticates the complete ledger first.
pub(crate) fn required_status(
    record: &integration_checks::IntegrationCheckRecord,
) -> RequiredCheckStatus {
    if record.results.iter().any(|result| {
        result.outcome != CheckCommandOutcome::ExitZero
            || result.reason != Some(codeswitch_runner::StopReason::ProcessExited)
            || result.exit_code != Some(0)
            || result.signal.is_some()
    }) {
        return RequiredCheckStatus::Failed;
    }
    if record.definitions.is_empty()
        || record.results.len() != record.definitions.len()
        || record.definitions.len() != record.request.checks.len()
    {
        return RequiredCheckStatus::Incomplete;
    }
    if record.synthetic_runtime
        || record.required_selection.is_none()
        || record
            .definitions
            .iter()
            .zip(&record.request.checks)
            .any(|(definition, pin)| &definition.pin != pin)
        || record.results.iter().enumerate().any(|(index, result)| {
            result.index != index
                || !result.output_complete
                || !result.tree_unchanged
                || !result.current_inputs
                || !result.descendant_quiescence_verified
                || !result.workspace_reconciled
                || !result.candidate_validated
        })
    {
        return RequiredCheckStatus::Unverified;
    }
    RequiredCheckStatus::Verified
}
