//! One trusted native task per retained workspace owner. IPC supplies only IDs.
//! Configurations enter through Rust qualification, never renderer deserialization.
use crate::{workspace_executor::WorkspaceOwnerPhase, DesktopRuntime, WorkspaceExecutor};
use codeswitch_orchestrator::{
    approval_desktop::ApprovalRegistry,
    qualification::QualifiedWorkerRegistration,
    worker_request::PrepareAssignmentWorkerRequest,
    worker_turn_desktop::{WorkerTurnRegistry, WorkerTurnWaitOptions},
};
use codeswitch_workspace::VolumeOperationOptions;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

const MAX_REQUESTS: usize = 64;
const UNAVAILABLE: &str = "This workspace has no qualified native worker configuration. Provider execution remains unavailable.";
const RECONCILE: &str = "The worker request did not finish with a retained result. Inspect its saved execution and workspace state before continuing.";

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum WorkerRequestPhase {
    Queued,
    Preparing,
    Confirmation,
    Ended,
    ReconciliationRequired,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkerRequestView {
    pub request: PrepareAssignmentWorkerRequest,
    pub phase: WorkerRequestPhase,
    pub dispatch_id: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkerLaunchView {
    pub job_id: String,
    pub expected_job_revision: u64,
    pub preparation_available: bool,
    pub reason: Option<String>,
    pub request: Option<WorkerRequestView>,
}

#[derive(Default)]
struct DispatchState {
    configurations: BTreeMap<String, QualifiedWorkerRegistration>,
    requests: BTreeMap<String, WorkerRequestView>,
}

#[derive(Default)]
pub(crate) struct WorkerDispatch {
    state: Mutex<DispatchState>,
}

/// A queued closure may be dropped before it runs (Stop, owner death, full queue).
/// Its receipt must then cease claiming a queued/live owner. This never releases
/// execution or lifecycle reservations.
struct QueuedRequest {
    dispatch: Arc<WorkerDispatch>,
    command_id: String,
    finished: bool,
}
impl Drop for QueuedRequest {
    fn drop(&mut self) {
        if !self.finished {
            self.dispatch.update(
                &self.command_id,
                WorkerRequestPhase::ReconciliationRequired,
                None,
            );
        }
    }
}

impl WorkerDispatch {
    // The qualification workflow will call this only after independently
    // enrolling the exact profile/account/launch/scope. The producer and native
    // admission revalidate those facts; this map itself grants no authority.
    // It is intentionally empty after every application restart.
    #[allow(dead_code)]
    pub(crate) fn register_qualified(
        &self,
        registration: QualifiedWorkerRegistration,
    ) -> Result<(), String> {
        let job_id = registration.job_id().to_string();
        let mut state = self.state.lock().map_err(|_| RECONCILE)?;
        if state.configurations.len() >= MAX_REQUESTS
            || state.configurations.contains_key(&job_id)
            || state
                .requests
                .values()
                .any(|v| v.request.job_id.to_string() == job_id)
        {
            return Err(RECONCILE.into());
        }
        state.configurations.insert(job_id, registration);
        Ok(())
    }

    pub fn views(
        &self,
        workspaces: &WorkspaceExecutor,
        service: &codeswitch_orchestrator::service::CoordinatorService,
        session: &codeswitch_orchestrator::execution::CoreSession,
    ) -> Result<Vec<WorkerLaunchView>, String> {
        let owners = workspaces.status()?;
        let state = self.state.lock().map_err(|_| RECONCILE)?;
        Ok(owners.into_iter().map(|owner| {
            let job_id = owner.job.job_id.to_string();
            let request = state.requests.values().find(|v| v.request.job_id == owner.job.job_id).cloned();
            let ready = owner.live && !owner.cancellation_requested
                && owner.phase == WorkspaceOwnerPhase::Ready;
            let configured = state.configurations.get(&job_id).is_some_and(|registration| service.qualification().validate_registration(session, registration).is_ok());
            WorkerLaunchView {
                job_id,
                expected_job_revision: owner.job.revision,
                preparation_available: ready && configured && request.is_none(),
                reason: if !configured { Some(UNAVAILABLE.into()) }
                    else if !ready || request.is_some() { Some("This workspace cannot accept another worker request. Inspect its current owner and saved work.".into()) }
                    else { None },
                request,
            }
        }).collect())
    }

    /// The caller runs on the blocking pool. Runtime/service ownership is copied
    /// before queueing; no UI/runtime mutex remains held while native work waits.
    pub fn prepare(
        self: &Arc<Self>,
        runtime: Arc<Mutex<DesktopRuntime>>,
        workspaces: &WorkspaceExecutor,
        turns: Arc<WorkerTurnRegistry>,
        approvals: Arc<ApprovalRegistry>,
        request: PrepareAssignmentWorkerRequest,
    ) -> Result<WorkerRequestView, String> {
        validate_command(&request.command_id)?;
        let (service, session) = {
            let runtime = runtime.lock().map_err(|_| RECONCILE)?;
            (
                Arc::clone(&runtime.service),
                Arc::clone(&runtime.execution_session),
            )
        };
        let registration = {
            let mut state = self.state.lock().map_err(|_| RECONCILE)?;
            if let Some(existing) = state.requests.get(&request.command_id) {
                return if same_request(&existing.request, &request) {
                    Ok(existing.clone())
                } else {
                    Err("This command already identifies a different worker request.".into())
                };
            }
            if state.requests.len() >= MAX_REQUESTS
                || state
                    .requests
                    .values()
                    .any(|v| v.request.job_id == request.job_id)
            {
                return Err(RECONCILE.into());
            }
            let registration = state
                .configurations
                .get(&request.job_id.to_string())
                .cloned()
                .ok_or(UNAVAILABLE)?;
            service
                .qualification()
                .validate_registration(&session, &registration)
                .map_err(|_| UNAVAILABLE)?;
            state.requests.insert(
                request.command_id.clone(),
                WorkerRequestView {
                    request: request.clone(),
                    phase: WorkerRequestPhase::Queued,
                    dispatch_id: None,
                    error: None,
                },
            );
            registration
        };
        let ticket = QueuedRequest {
            dispatch: Arc::clone(self),
            command_id: request.command_id.clone(),
            finished: false,
        };
        let command_id = request.command_id.clone();
        let job_id = request.job_id.to_string();
        let queue_result = workspaces.submit_worker(
            &job_id,
            Box::new(move |workspace, cancellation, dependency_session| {
                // Move the complete Drop owner into the callback. Field-only
                // capture must not retire the receipt while the task is queued.
                let mut ticket = ticket;
                ticket
                    .dispatch
                    .update(&ticket.command_id, WorkerRequestPhase::Preparing, None);
                service
                    .qualification()
                    .validate_registration(&session, &registration)?;
                let configuration = registration.configuration();
                let options = VolumeOperationOptions::default();
                let prepared = service.prepare_assignment_worker(
                    &session,
                    &request,
                    workspace,
                    configuration,
                    &options,
                )?;
                let dispatch_id = prepared.request().dispatch_id.to_string();
                let native = service.prepare_assignment_native_turn(
                    &session,
                    workspace,
                    &prepared,
                    configuration,
                    options,
                    cancellation,
                )?;
                ticket.dispatch.update(
                    &ticket.command_id,
                    WorkerRequestPhase::Confirmation,
                    Some(dispatch_id),
                );
                if let Some(dependency_session) = dependency_session {
                    let mut retained = service.drive_worker_turn_retained(
                        &session,
                        native,
                        &turns,
                        &approvals,
                        WorkerTurnWaitOptions::default(),
                    );
                    // This exact original worker remains in the original
                    // workspace scope through fencing, pending ACK and errors.
                    ticket.dispatch.update(
                        &ticket.command_id,
                        WorkerRequestPhase::ReconciliationRequired,
                        None,
                    );
                    dependency_session.retain_turn(&mut retained)?;
                    retained.into_result()?;
                } else {
                    service.drive_worker_turn(
                        &session,
                        native,
                        &turns,
                        &approvals,
                        WorkerTurnWaitOptions::default(),
                    )?;
                }
                ticket
                    .dispatch
                    .update(&ticket.command_id, WorkerRequestPhase::Ended, None);
                ticket.finished = true;
                drop(ticket);
                Ok(())
            }),
        );
        // A rejected task has already dropped its ticket and cannot be requeued.
        // Return its stable receipt even if the response arrives after completion.
        let state = self.state.lock().map_err(|_| RECONCILE)?;
        let receipt = state.requests.get(&command_id).cloned().ok_or(RECONCILE)?;
        if queue_result.is_err() && receipt.phase != WorkerRequestPhase::ReconciliationRequired {
            return Err(RECONCILE.into());
        }
        Ok(receipt)
    }

    fn update(&self, id: &str, phase: WorkerRequestPhase, dispatch_id: Option<String>) {
        if let Ok(mut state) = self.state.lock() {
            if let Some(view) = state.requests.get_mut(id) {
                view.phase = phase;
                if let Some(id) = dispatch_id {
                    view.dispatch_id = Some(id);
                }
                view.error =
                    (phase == WorkerRequestPhase::ReconciliationRequired).then(|| RECONCILE.into());
            }
        }
    }
}

fn same_request(a: &PrepareAssignmentWorkerRequest, b: &PrepareAssignmentWorkerRequest) -> bool {
    a.command_id == b.command_id
        && a.job_id == b.job_id
        && a.expected_job_revision == b.expected_job_revision
}
fn validate_command(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.:".contains(&c))
    {
        Err("A bounded stable worker request ID is required.".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> PrepareAssignmentWorkerRequest {
        serde_json::from_value(serde_json::json!({
            "commandId":"worker-once", "jobId":"00000000-0000-0000-0000-000000000001", "expectedJobRevision":5
        })).unwrap()
    }

    #[test]
    fn discarded_queued_owner_is_reconciliation_and_retains_exact_request() {
        let owner = Arc::new(WorkerDispatch::default());
        let request = request();
        owner.state.lock().unwrap().requests.insert(
            request.command_id.clone(),
            WorkerRequestView {
                request: request.clone(),
                phase: WorkerRequestPhase::Queued,
                dispatch_id: None,
                error: None,
            },
        );
        let queued = QueuedRequest {
            dispatch: owner.clone(),
            command_id: request.command_id.clone(),
            finished: false,
        };
        let callback = Box::new(move || {
            let ticket = queued;
            drop(ticket);
        });
        assert_eq!(
            owner.state.lock().unwrap().requests[&request.command_id].phase,
            WorkerRequestPhase::Queued
        );
        // Cancellation before execution destroys the captured owner too.
        drop(callback);
        let state = owner.state.lock().unwrap();
        let receipt = &state.requests[&request.command_id];
        assert_eq!(receipt.phase, WorkerRequestPhase::ReconciliationRequired);
        assert!(same_request(&receipt.request, &request));
        assert!(receipt.dispatch_id.is_none());
        assert!(state.configurations.is_empty());
    }

    #[test]
    fn completed_owner_drop_keeps_saved_dispatch_and_never_restores_configuration() {
        let owner = Arc::new(WorkerDispatch::default());
        let request = request();
        owner.state.lock().unwrap().requests.insert(
            request.command_id.clone(),
            WorkerRequestView {
                request: request.clone(),
                phase: WorkerRequestPhase::Confirmation,
                dispatch_id: Some("dispatch".into()),
                error: None,
            },
        );
        let mut queued = QueuedRequest {
            dispatch: owner.clone(),
            command_id: request.command_id.clone(),
            finished: false,
        };
        owner.update(&request.command_id, WorkerRequestPhase::Ended, None);
        queued.finished = true;
        drop(queued);
        let state = owner.state.lock().unwrap();
        let receipt = &state.requests[&request.command_id];
        assert_eq!(receipt.phase, WorkerRequestPhase::Ended);
        assert_eq!(receipt.dispatch_id.as_deref(), Some("dispatch"));
        assert!(state.configurations.is_empty());
    }
}
