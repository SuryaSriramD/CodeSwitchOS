//! Bounded desktop recovery of authenticated current-assignment preparation jobs.
//! This broker supplies User intent only for the original never-started lifecycle
//! cancellation. It never releases writers, invokes native helpers or restores owners.
use super::*;
use crate::{
    plans::{ApprovedAssignment, TeamPlanSnapshot},
    service::PROJECTION_KEY,
    workspace_lifecycle::{
        CancelUnstartedLifecycleCommand, LifecycleCancellationReceipt, LifecycleRecord,
        LifecycleRecoveryState,
    },
    AppSnapshot,
};

const PAGE_JOBS: usize = 16;
const PAGE_OPERATIONS: usize = PAGE_JOBS * 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceRecoveryScope {
    pub project_id: Uuid,
    pub project_revision: u64,
    pub selection_revision: u64,
    pub team_id: Uuid,
    pub team_revision: u64,
    pub supervisor_generation: u64,
    pub approved_plan_revision: u64,
    pub approved_plan_hash: String,
    pub core_instance: Uuid,
    pub core_generation: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceRecoveryCursor {
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub scope_digest: String,
    pub index_revision: u64,
    pub position: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceRecoveryRequest {
    pub expected_project_id: Uuid,
    pub expected_project_revision: u64,
    pub cursor: Option<WorkspaceRecoveryCursor>,
}
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkspaceRecoveryUnavailable {
    NoSelectedTeam,
    NoApprovedPlan,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceRecoveryPage {
    pub scope: Option<WorkspaceRecoveryScope>,
    pub unavailable_reason: Option<WorkspaceRecoveryUnavailable>,
    pub index_revision: u64,
    pub scanned_jobs: usize,
    pub total_jobs: usize,
    pub omitted_jobs: usize,
    pub missing_operations: usize,
    pub items: Vec<WorkspaceRecoveryItem>,
    pub next_cursor: Option<WorkspaceRecoveryCursor>,
    pub execution_available: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceRecoveryItem {
    pub job_id: Uuid,
    pub job_revision: u64,
    pub assignment_id: Uuid,
    pub assignment_generation: u64,
    pub assignment_title: String,
    pub operation_id: Uuid,
    pub kind: LifecycleKind,
    pub operation_revision: u64,
    pub lifecycle_revision: u64,
    pub originating_core: Uuid,
    pub originating_generation: u64,
    pub state: LifecycleRecoveryState,
    pub cancel_available: bool,
    pub cancellation: Option<WorkspaceRecoveryCancellation>,
    pub execution_available: bool,
}
/// IPC contains expected identities/revisions, never the authoritative actor,
/// command identity, target path or an assertion that native work has stopped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelUnstartedWorkspaceRequest {
    pub scope: WorkspaceRecoveryScope,
    pub job_id: Uuid,
    pub job_revision: u64,
    pub assignment_id: Uuid,
    pub assignment_generation: u64,
    pub operation_id: Uuid,
    pub operation_revision: u64,
    pub lifecycle_revision: u64,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceRecoveryCancellation {
    pub command_id: String,
    pub operation_id: Uuid,
    pub original_revision: u64,
    pub settled_revision: u64,
    pub lifecycle_revision: u64,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub origin_digest: String,
    pub execution_available: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceRecoveryReceiptView {
    pub request: CancelUnstartedWorkspaceRequest,
    pub cancellation: Option<WorkspaceRecoveryCancellation>,
    pub execution_available: bool,
}
struct SelectedScope {
    view: WorkspaceRecoveryScope,
    team: TeamPlanSnapshot,
    guards: Vec<ProjectionGuard>,
}

impl CoordinatorService {
    /// At most sixteen saved job keys and three supported operations per job.
    /// Filtering can produce an empty page with a nonempty next cursor.
    pub fn workspace_recovery(
        &self,
        session: &CoreSession,
        request: &WorkspaceRecoveryRequest,
    ) -> Result<WorkspaceRecoveryPage> {
        let jobs = self.assignment_workspaces();
        let (selected, unavailable) = jobs.recovery_scope(session, request)?;
        let Some(selected) = selected else {
            if request.cursor.is_some() {
                return Err(invalid("Recovery selection changed; refresh"));
            }
            jobs.recovery_scope(session, request)?;
            return Ok(WorkspaceRecoveryPage {
                scope: None,
                unavailable_reason: unavailable,
                index_revision: 0,
                scanned_jobs: 0,
                total_jobs: 0,
                omitted_jobs: 0,
                missing_operations: 0,
                items: vec![],
                next_cursor: None,
                execution_available: false,
            });
        };
        let index = jobs.index()?;
        let scope_digest = digest(&selected.view)?;
        let start = match &request.cursor {
            None => 0,
            Some(cursor)
                if cursor.core_instance == session.instance()
                    && cursor.core_generation == session.generation()
                    && cursor.scope_digest == scope_digest
                    && cursor.index_revision == index.revision
                    && cursor.position > 0
                    && cursor.position < index.jobs.len()
                    && cursor.position % PAGE_JOBS == 0 =>
            {
                cursor.position
            }
            Some(_) => {
                return Err(invalid(
                    "Recovery page is stale; refresh from the first page",
                ))
            }
        };
        let end = (start + PAGE_JOBS).min(index.jobs.len());
        let lifecycle = WorkspaceLifecycleService::new(&self.store);
        let registry = lifecycle.snapshot()?;
        let mut guards = selected.guards.clone();
        guards.push(ProjectionGuard {
            key: INDEX.into(),
            expected_revision: index.revision,
        });
        guards.push(ProjectionGuard {
            key: crate::workspace_lifecycle::KEY.into(),
            expected_revision: registry.revision,
        });
        let mut items = Vec::new();
        let mut omitted_jobs = 0;
        let mut missing_operations = 0;
        for id in &index.jobs[start..end] {
            let record = jobs.required(*id)?;
            guards.push(ProjectionGuard {
                key: key(*id),
                expected_revision: record.view.revision,
            });
            let Some(assignment) = matching_assignment(&selected, &record) else {
                omitted_jobs += 1;
                continue;
            };
            for operation_id in &record.lifecycle_operations {
                let Some(operation) = linked_operation(&lifecycle, &record, *operation_id)? else {
                    missing_operations += 1;
                    continue;
                };
                let assessment = lifecycle.inspect_recovery(session, *operation_id)?;
                if assessment.operation_revision != operation.revision
                    || assessment.lifecycle_revision != registry.revision
                {
                    return Err(invalid(
                        "Lifecycle changed during recovery inspection; refresh",
                    ));
                }
                guards.push(ProjectionGuard {
                    key: format!("workspace.lifecycle-operation.v1.{operation_id}"),
                    expected_revision: operation.revision,
                });
                let command_id = cancellation_command(*id, *operation_id);
                let receipt = lifecycle.cancellation_history(session, &command_id)?;
                let cancellation = receipt
                    .map(|r| cancellation_view(command_id, r, &operation))
                    .transpose()?;
                validate_history(&operation, cancellation.as_ref())?;
                items.push(WorkspaceRecoveryItem {
                    job_id: *id,
                    job_revision: record.view.revision,
                    assignment_id: assignment.id,
                    assignment_generation: assignment.generation,
                    assignment_title: assignment.title.clone(),
                    operation_id: *operation_id,
                    kind: operation.kind,
                    operation_revision: operation.revision,
                    lifecycle_revision: registry.revision,
                    originating_core: record.view.originating_core,
                    originating_generation: record.view.originating_generation,
                    state: assessment.state,
                    cancel_available: assessment.state
                        == LifecycleRecoveryState::OriginalUnstartedIntent
                        && cancellation.is_none(),
                    cancellation,
                    execution_available: false,
                });
            }
        }
        if items.len() > PAGE_OPERATIONS {
            return Err(integrity());
        }
        jobs.validate_recovery_scope(session, &selected.view)?;
        verify_guards(&self.store, &guards)?;
        Ok(WorkspaceRecoveryPage {
            scope: Some(selected.view),
            unavailable_reason: None,
            index_revision: index.revision,
            scanned_jobs: end - start,
            total_jobs: index.jobs.len(),
            omitted_jobs,
            missing_operations,
            items,
            next_cursor: (end < index.jobs.len()).then_some(WorkspaceRecoveryCursor {
                core_instance: session.instance(),
                core_generation: session.generation(),
                scope_digest,
                index_revision: index.revision,
                position: end,
            }),
            execution_available: false,
        })
    }

    pub fn cancel_unstarted_workspace(
        &self,
        session: &CoreSession,
        request: &CancelUnstartedWorkspaceRequest,
    ) -> Result<WorkspaceRecoveryReceiptView> {
        let jobs = self.assignment_workspaces();
        let (record, operation, guards) = jobs.recovery_request(session, request)?;
        let command_id = cancellation_command(request.job_id, request.operation_id);
        let receipt = WorkspaceLifecycleService::new(&self.store).cancel_unstarted_with_guards(
            session,
            &CancelUnstartedLifecycleCommand {
                command_id: command_id.clone(),
                operation_id: operation.operation_id,
                expected_operation_revision: request.operation_revision,
                expected_lifecycle_revision: request.lifecycle_revision,
            },
            &guards,
        )?;
        jobs.validate_recovery_scope(session, &request.scope)?;
        verify_guards(&self.store, &guards)?;
        let settled = linked_operation(
            &WorkspaceLifecycleService::new(&self.store),
            &record,
            request.operation_id,
        )?
        .ok_or_else(integrity)?;
        Ok(WorkspaceRecoveryReceiptView {
            request: request.clone(),
            cancellation: Some(cancellation_view(command_id, receipt, &settled)?),
            execution_available: false,
        })
    }

    /// Resolve an uncertain IPC acknowledgment through immutable evidence only.
    /// Even an existing historical receipt cannot bypass current selected scope.
    pub fn workspace_recovery_receipt(
        &self,
        session: &CoreSession,
        request: &CancelUnstartedWorkspaceRequest,
    ) -> Result<WorkspaceRecoveryReceiptView> {
        let jobs = self.assignment_workspaces();
        let (_, operation, guards) = jobs.recovery_request(session, request)?;
        let command_id = cancellation_command(request.job_id, request.operation_id);
        let cancellation = WorkspaceLifecycleService::new(&self.store)
            .cancellation_history(session, &command_id)?
            .map(|r| cancellation_view(command_id, r, &operation))
            .transpose()?;
        if let Some(receipt) = &cancellation {
            if receipt.original_revision != request.operation_revision
                || receipt.lifecycle_revision.checked_sub(1) != Some(request.lifecycle_revision)
            {
                return Err(invalid(
                    "Saved cancellation belongs to different observed revisions",
                ));
            }
        }
        validate_history(&operation, cancellation.as_ref())?;
        jobs.validate_recovery_scope(session, &request.scope)?;
        verify_guards(&self.store, &guards)?;
        Ok(WorkspaceRecoveryReceiptView {
            request: request.clone(),
            cancellation,
            execution_available: false,
        })
    }
}

impl AssignmentWorkspaceJobs<'_> {
    fn recovery_scope(
        &self,
        session: &CoreSession,
        request: &WorkspaceRecoveryRequest,
    ) -> Result<(Option<SelectedScope>, Option<WorkspaceRecoveryUnavailable>)> {
        self.core_guard(session)?;
        let stored = self
            .coordinator
            .store
            .load_projection(PROJECTION_KEY)
            .map_err(persist)?
            .ok_or_else(integrity)?;
        #[derive(Deserialize)]
        struct Stored {
            snapshot: AppSnapshot,
        }
        let project: Stored = serde_json::from_value(stored.value).map_err(persist)?;
        if stored.revision != project.snapshot.revision {
            return Err(integrity());
        }
        if stored.revision != request.expected_project_revision {
            return Err(Error::StaleRevision {
                expected: request.expected_project_revision,
                actual: stored.revision,
            });
        }
        if project.snapshot.project.as_ref().map(|p| p.id.as_str())
            != Some(request.expected_project_id.to_string().as_str())
        {
            return Err(Error::Permission(
                "The registered current project changed".into(),
            ));
        }
        let Some(selection) = self
            .coordinator
            .load_plan_selection(request.expected_project_id)?
        else {
            return Ok((None, Some(WorkspaceRecoveryUnavailable::NoSelectedTeam)));
        };
        let Some(team) = PlanRegistry::new(&self.coordinator.store).snapshot(selection.team_id)?
        else {
            return Ok((None, Some(WorkspaceRecoveryUnavailable::NoApprovedPlan)));
        };
        if team.project_id != selection.project_id
            || team.conversation_id != selection.conversation_id
            || team.team_id != selection.team_id
        {
            return Err(integrity());
        }
        let Some(approved) = team
            .approved
            .as_ref()
            .filter(|_| team.status == TeamPlanStatus::Approved)
        else {
            return Ok((None, Some(WorkspaceRecoveryUnavailable::NoApprovedPlan)));
        };
        let view = WorkspaceRecoveryScope {
            project_id: selection.project_id,
            project_revision: stored.revision,
            selection_revision: selection.revision,
            team_id: team.team_id,
            team_revision: team.revision,
            supervisor_generation: team.supervisor_generation,
            approved_plan_revision: approved.revision,
            approved_plan_hash: approved.content_hash.clone(),
            core_instance: session.instance(),
            core_generation: session.generation(),
        };
        let guards = vec![
            ProjectionGuard {
                key: PROJECTION_KEY.into(),
                expected_revision: stored.revision,
            },
            ProjectionGuard {
                key: format!("desktop.plan-selection.v1.{}", selection.project_id),
                expected_revision: selection.revision,
            },
            ProjectionGuard {
                key: plans::projection_key(team.team_id),
                expected_revision: team.revision,
            },
        ];
        Ok((Some(SelectedScope { view, team, guards }), None))
    }
    fn validate_recovery_scope(
        &self,
        session: &CoreSession,
        expected: &WorkspaceRecoveryScope,
    ) -> Result<SelectedScope> {
        let (current, _) = self.recovery_scope(
            session,
            &WorkspaceRecoveryRequest {
                expected_project_id: expected.project_id,
                expected_project_revision: expected.project_revision,
                cursor: None,
            },
        )?;
        current.filter(|s| s.view == *expected).ok_or_else(|| {
            Error::Permission(
                "Recovery team or core changed; refresh its current assessment".into(),
            )
        })
    }
    fn recovery_request(
        &self,
        session: &CoreSession,
        request: &CancelUnstartedWorkspaceRequest,
    ) -> Result<(JobRecord, LifecycleRecord, Vec<ProjectionGuard>)> {
        let scope = self.validate_recovery_scope(session, &request.scope)?;
        let index = self.index()?;
        if !index.jobs.contains(&request.job_id) {
            return Err(integrity());
        }
        let record = self.required(request.job_id)?;
        let assignment = matching_assignment(&scope, &record).ok_or_else(|| {
            Error::Permission(
                "Saved workspace does not match the current approved assignment".into(),
            )
        })?;
        if record.view.revision != request.job_revision
            || assignment.id != request.assignment_id
            || assignment.generation != request.assignment_generation
            || request.operation_revision == 0
        {
            return Err(invalid("Workspace recovery revisions changed; refresh"));
        }
        let operation = linked_operation(
            &WorkspaceLifecycleService::new(&self.coordinator.store),
            &record,
            request.operation_id,
        )?
        .ok_or_else(integrity)?;
        let mut guards = scope.guards;
        guards.push(ProjectionGuard {
            key: key(request.job_id),
            expected_revision: record.view.revision,
        });
        guards.push(ProjectionGuard {
            key: INDEX.into(),
            expected_revision: index.revision,
        });
        Ok((record, operation, guards))
    }
}
fn matching_assignment<'a>(
    scope: &'a SelectedScope,
    record: &JobRecord,
) -> Option<&'a ApprovedAssignment> {
    let r = &record.view.request;
    if record.view.project_id != scope.view.project_id
        || record.view.team_id != scope.view.team_id
        || record.conversation_id != scope.team.conversation_id
        || record.supervisor_generation != scope.view.supervisor_generation
        || r.selection.expected_selection_revision != scope.view.selection_revision
        || r.approved_plan_revision != scope.view.approved_plan_revision
        || r.approved_plan_hash != scope.view.approved_plan_hash
    {
        return None;
    }
    scope
        .team
        .approved
        .as_ref()?
        .assignments
        .iter()
        .find(|a| a.id == r.assignment_id && a.generation == r.assignment_generation)
}
fn linked_operation(
    service: &WorkspaceLifecycleService<'_>,
    record: &JobRecord,
    id: Uuid,
) -> Result<Option<LifecycleRecord>> {
    let Some(position) = record
        .lifecycle_operations
        .iter()
        .position(|existing| *existing == id)
    else {
        return Err(Error::Permission(
            "Lifecycle operation does not belong to this workspace job".into(),
        ));
    };
    let (target, kind, command_id, expected_digest) = match position {
        0 => (
            LifecycleTarget::Volume {
                volume_id: record.view.volume_id,
            },
            LifecycleKind::Provision,
            &record.provision.command_id,
            digest(&(
                (&record.app_root, &record.provision),
                record.view.volume_id,
                &record.app_root,
            ))?,
        ),
        1 => {
            let command = record.mount.as_ref().ok_or_else(integrity)?;
            (
                LifecycleTarget::Volume {
                    volume_id: record.view.volume_id,
                },
                LifecycleKind::Mount,
                &command.command_id,
                digest(&(
                    (&record.app_root, command),
                    record.view.volume_id,
                    &record.app_root,
                ))?,
            )
        }
        2 => {
            let command = record.prepare.as_ref().ok_or_else(integrity)?;
            (
                LifecycleTarget::Workspace {
                    workspace_id: record.view.workspace_id,
                },
                LifecycleKind::Prepare,
                &command.command_id,
                digest(&(
                    (record.view.volume_id, command, &record.view.capture_digest),
                    record.view.volume_id,
                    &record.app_root,
                ))?,
            )
        }
        _ => return Err(integrity()),
    };
    let Some(operation) = service.service_operation(&target, kind, command_id)? else {
        // Intent and service mapping are atomic. Do not describe a missing mapping
        // for an existing operation as an operation that never reached intent.
        if service.operation(id)?.is_some() {
            return Err(integrity());
        }
        return Ok(None);
    };
    if operation.operation_id != id
        || operation.target != target
        || operation.operation_digest != expected_digest
    {
        return Err(integrity());
    }
    if let Some(crate::workspace_lifecycle::LifecycleOrigin::Mutation(origin)) = &operation.origin {
        if origin.core_instance != record.view.originating_core
            || origin.core_generation != record.view.originating_generation
            || origin.known_target.as_ref().is_none_or(|target| {
                target.volume_id != record.view.volume_id || target.app_root != record.app_root
            })
        {
            return Err(integrity());
        }
    }
    Ok(Some(operation))
}
fn cancellation_command(job: Uuid, operation: Uuid) -> String {
    format!("desktop-workspace-cancel:{job}:{operation}")
}
fn cancellation_view(
    command_id: String,
    receipt: LifecycleCancellationReceipt,
    operation: &LifecycleRecord,
) -> Result<WorkspaceRecoveryCancellation> {
    let r = receipt.record;
    let Some(crate::workspace_lifecycle::LifecycleOrigin::Mutation(origin)) = &operation.origin
    else {
        return Err(integrity());
    };
    if operation.operation_id != r.operation_id
        || operation.revision != r.settled_revision
        || operation.phase != LifecyclePhase::Settled
        || operation.evidence_digest.as_ref() != Some(&digest(&r)?)
        || r.origin_digest != digest(origin)?
        || r.original_intent_command_id != origin.command_id
    {
        return Err(integrity());
    }
    if r.execution_available
        || !valid_hash(&r.origin_digest)
        || r.core_instance.is_nil()
        || r.core_generation == 0
    {
        return Err(integrity());
    }
    Ok(WorkspaceRecoveryCancellation {
        command_id,
        operation_id: r.operation_id,
        original_revision: r.original_revision,
        settled_revision: r.settled_revision,
        lifecycle_revision: r.lifecycle_revision,
        core_instance: r.core_instance,
        core_generation: r.core_generation,
        origin_digest: r.origin_digest,
        execution_available: false,
    })
}
fn validate_history(
    operation: &LifecycleRecord,
    history: Option<&WorkspaceRecoveryCancellation>,
) -> Result<()> {
    if let Some(history) = history {
        if history.operation_id != operation.operation_id
            || history.settled_revision != operation.revision
            || operation.phase != LifecyclePhase::Settled
        {
            return Err(integrity());
        }
    }
    Ok(())
}
fn verify_guards(store: &codeswitch_storage::Store, guards: &[ProjectionGuard]) -> Result<()> {
    for guard in guards {
        let actual = store
            .load_projection(&guard.key)
            .map_err(persist)?
            .map_or(0, |r| r.revision);
        if actual != guard.expected_revision {
            return Err(Error::StaleRevision {
                expected: guard.expected_revision,
                actual,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "workspace_recovery_desktop_tests.rs"]
mod tests;
