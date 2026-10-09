//! Original first-create reply, never reconstructed from a Pending job or a
//! durable receipt. Existing view APIs remain historical/metadata operations.
use super::*;
use crate::project_lifecycle::{active_project_fence, ActiveProjectFence};
use codeswitch_storage::{CommitResult, DispatchGuard};
use std::sync::Arc;

pub(super) struct Created {
    pub(super) view: WorkspacePreparationView,
    original: Option<Box<JobRecord>>,
}
impl Created {
    pub(super) fn historical(view: WorkspacePreparationView) -> Self {
        Self {
            view,
            original: None,
        }
    }
    pub(super) fn committed(record: JobRecord, receipt: &CommitResult) -> Result<Self> {
        if receipt.duplicate
            || receipt.revision != 1
            || receipt.first_sequence.is_none()
            || receipt.first_sequence != receipt.last_sequence
        {
            return Err(integrity());
        }
        Ok(Self {
            view: record.view.clone(),
            original: Some(Box::new(record)),
        })
    }
}
/// Native-only result of this invocation. Both variants expose metadata, but
/// only Original contains the private one-use first-publication owner.
pub enum WorkspaceCreationOutcome {
    Historical(Box<WorkspacePreparationView>),
    Original(Box<OriginalAssignmentWorkspaceCreation>),
}
/// Retains the actual service/Core allocations plus exact committed original.
/// No Clone/Serde/from-receipt/path constructor exists. It does not grant any
/// workspace, writer, provider, mount, or data access beyond existing validators.
pub struct OriginalAssignmentWorkspaceCreation {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    native_root: PathBuf,
    lifecycle: ActiveProjectFence,
    original: Box<JobRecord>,
}
impl CoordinatorService {
    pub fn create_original_assignment_workspace(
        self: &Arc<Self>,
        session: &Arc<CoreSession>,
        request: &PrepareAssignmentWorkspaceRequest,
        app_root: &Path,
    ) -> Result<WorkspaceCreationOutcome> {
        let dispatch = self.store.dispatch_guard().map_err(persist)?;
        self.create_original_workspace_in(session, request, app_root, None, &dispatch)
    }
    pub fn create_original_assignment_dependency_workspace(
        self: &Arc<Self>,
        session: &Arc<CoreSession>,
        request: &PrepareAssignmentWorkspaceRequest,
        app_root: &Path,
        scope: &DependencyScope,
        selected: &DependencySelectionPin,
    ) -> Result<WorkspaceCreationOutcome> {
        let dispatch = self.store.dispatch_guard().map_err(persist)?;
        artifact_dependencies::selected(self, session, scope)?;
        let (input, _) = artifact_dependencies::current_selection(&self.store, scope, selected)?;
        if request.assignment_id != scope.consumer_assignment_id
            || request.assignment_generation != scope.consumer_assignment_generation
            || request.approved_plan_hash != scope.approved_plan_hash
            || request.approved_plan_revision != scope.approved_plan_revision
            || value(&request.selection)? != value(&scope.selection)?
        {
            return Err(integrity());
        }
        self.create_original_workspace_in(session, request, app_root, Some(input), &dispatch)
    }
    fn create_original_workspace_in(
        self: &Arc<Self>,
        session: &Arc<CoreSession>,
        request: &PrepareAssignmentWorkspaceRequest,
        app_root: &Path,
        dependency: Option<DependencyJobInput>,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<WorkspaceCreationOutcome> {
        self.store
            .validate_dispatch_guard(dispatch)
            .map_err(persist)?;
        let lifecycle = active_project_fence(&self.store, request.selection.expected_project_id)?;
        let created = self.assignment_workspaces().create_inner(
            session,
            request,
            app_root,
            dependency,
            Some(dispatch),
        )?;
        self.store
            .validate_dispatch_guard(dispatch)
            .map_err(persist)?;
        match created.original {
            None => Ok(WorkspaceCreationOutcome::Historical(Box::new(created.view))),
            Some(original) => Ok(WorkspaceCreationOutcome::Original(Box::new(
                OriginalAssignmentWorkspaceCreation {
                    service: Arc::clone(self),
                    session: Arc::clone(session),
                    native_root: app_root.to_owned(),
                    lifecycle,
                    original,
                },
            ))),
        }
    }
}
impl OriginalAssignmentWorkspaceCreation {
    pub fn view(&self) -> &WorkspacePreparationView {
        &self.original.view
    }
    /// Consumes this actual successful reply before entering the original
    /// desktop task-publication callback. The callback runs under dispatch and
    /// must only retain/schedule its native owner, not recursively call Store.
    /// Failed validation or a lost callback reply cannot recreate this token.
    pub fn consume_for_launch<T>(
        self,
        service: &Arc<CoordinatorService>,
        session: &Arc<CoreSession>,
        request: &PrepareAssignmentWorkspaceRequest,
        app_root: &Path,
        launch: impl FnOnce(&WorkspacePreparationView) -> Result<T>,
    ) -> Result<T> {
        if !Arc::ptr_eq(service, &self.service)
            || !Arc::ptr_eq(session, &self.session)
            || app_root != self.native_root
            || value(request)? != value(&self.original.view.request)?
        {
            return Err(integrity());
        }
        let dispatch = service.store.dispatch_guard().map_err(persist)?;
        let jobs = service.assignment_workspaces();
        jobs.core_guard(session)?;
        let lifecycle = active_project_fence(&service.store, self.original.view.project_id)?;
        if lifecycle.generation != self.lifecycle.generation
            || lifecycle.projection_guard.key != self.lifecycle.projection_guard.key
            || lifecycle.projection_guard.expected_revision
                != self.lifecycle.projection_guard.expected_revision
        {
            return Err(integrity());
        }
        let current = jobs.required(self.original.view.job_id)?;
        if value(&current)? != value(self.original.as_ref())?
            || current.view.status != WorkspacePreparationStatus::Pending
            || current.view.revision != 1
        {
            return Err(integrity());
        }
        jobs.authority_guards(session, &current)?;
        service
            .store
            .validate_dispatch_guard(&dispatch)
            .map_err(persist)?;
        let result = launch(&current.view);
        service
            .store
            .validate_dispatch_guard(&dispatch)
            .map_err(persist)?;
        result
    }
}

// Deterministic test-only lost-ACK boundary: the genuine Store commit has
// completed, but its successful result is withheld from the original caller.
#[cfg(test)]
thread_local! { static LOSE_REPLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
#[cfg(test)]
pub(super) fn lose_next_reply() {
    LOSE_REPLY.with(|flag| flag.set(true));
}
#[cfg(test)]
pub(super) fn test_lost_reply(
    result: codeswitch_storage::Result<CommitResult>,
) -> codeswitch_storage::Result<CommitResult> {
    if result.is_ok() && LOSE_REPLY.with(|flag| flag.replace(false)) {
        return Err(codeswitch_storage::Error::IntegrityFailed);
    }
    result
}
