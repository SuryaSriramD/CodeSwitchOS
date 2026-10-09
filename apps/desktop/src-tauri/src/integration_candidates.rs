//! Explicit immutable candidates and read-only archive inspection. No workspace,
//! provider, check approval, native admission or application effect is created.
use super::{DesktopRuntime, DesktopState};
use codeswitch_orchestrator::{
    execution::CoreSession, integration_candidate::*, plan_desktop::ProductionSelectionRequest,
    plans::TeamPlanStatus, project_checks::artifact_requests::ArtifactCheckPin,
    service::CoordinatorService,
};
use codeswitch_storage::BlobStore;
use codeswitch_workspace::VolumeCancellation;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc, Mutex,
    },
};
use tauri::State;
use uuid::Uuid;

#[path = "integration_check_selection.rs"]
mod check_selection;
pub(crate) use check_selection::*;

#[path = "integration_application_reviews.rs"]
mod application_reviews;
pub(crate) use application_reviews::tracked_reads;
pub(crate) use application_reviews::*;

#[path = "integration_candidate_custody.rs"]
pub(crate) mod custody;

const FAILED: &str = "Candidate data is unavailable or its exact project, plan or version changed. Refresh the originating project or recover the original receipt.";
const BUSY: &str = "Another candidate operation retains its original input. Finish it or request Stop before opening another candidate.";
const PENDING: &str = "Saving the candidate has an uncertain reply. Recover the original receipt or retry its exact retained input.";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CandidateScope {
    selection: ProductionSelectionRequest,
    expected_project_revision: u64,
    expected_team_revision: u64,
    approved_plan_revision: u64,
    approved_plan_hash: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Assignment {
    assignment_id: Uuid,
    assignment_generation: u64,
    title: String,
    job_id: Option<Uuid>,
    workspace_id: Option<Uuid>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CandidateInputs {
    project_id: Uuid,
    project_revision: u64,
    scope: Option<CandidateScope>,
    assignments: Vec<Assignment>,
    unavailable_reason: Option<&'static str>,
    execution_available: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct InputsRequest {
    expected_project_id: Uuid,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ArtifactsRequest {
    scope: CandidateScope,
    assignment_id: Uuid,
    assignment_generation: u64,
    before_revision: Option<u64>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Artifact {
    pin: ArtifactCheckPin,
    job_id: Uuid,
    workspace_id: Uuid,
    file_count: usize,
    raw_bytes: u64,
    lifecycle_settled: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ArtifactsView {
    request: ArtifactsRequest,
    workspace_id: Option<Uuid>,
    items: Vec<Artifact>,
    next_before_revision: Option<u64>,
    execution_available: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum CreationPhase {
    Preparing,
    PersistencePending,
    Saved,
    Stopped,
    Failed,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CreationView {
    request: IntegrationCandidateRequest,
    revision: u64,
    phase: CreationPhase,
    in_flight: bool,
    owner_retained: bool,
    stop_requested: bool,
    receipt: Option<IntegrationCandidateReceipt>,
    error: Option<String>,
    execution_available: bool,
}
enum Control {
    Retry,
    Stop,
}
struct Entry {
    view: CreationView,
    stop: VolumeCancellation,
    control: SyncSender<Control>,
}
struct Inspector {
    data: AuthenticatedIntegrationInspection,
    identity: InspectionIdentity,
    stop: VolumeCancellation,
}
struct DestinationSample {
    data: AuthenticatedIntegrationDestination,
    request: IntegrationDestinationRequest,
    observation_digest: String,
    stop: VolumeCancellation,
}
impl Drop for DestinationSample {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}
struct DestinationControl {
    request: IntegrationDestinationRequest,
    stop: VolumeCancellation,
}
#[derive(Default)]
pub(crate) struct CandidateBroker {
    reviews: Arc<application_reviews::ReviewBroker>,
    check_selection: Arc<check_selection::CheckSelectionBroker>,
    entries: Mutex<BTreeMap<Uuid, Entry>>,
    inspection: Mutex<Option<Inspector>>,
    inspection_busy: Arc<AtomicBool>,
    read_busy: Arc<AtomicBool>,
    inspection_stop: Mutex<Option<VolumeCancellation>>,
    destination: Mutex<Option<DestinationSample>>,
    destination_control: Mutex<Option<DestinationControl>>,
    shutting_down: AtomicBool,
}
struct Held {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    blobs: Arc<BlobStore>,
    _app_lock: crate::application_lock::ApplicationLockLease,
}
impl Held {
    fn capture(runtime: &Arc<Mutex<DesktopRuntime>>) -> Result<Self, String> {
        let runtime = runtime.lock().map_err(|_| FAILED)?;
        Ok(Self {
            service: Arc::clone(&runtime.service),
            session: Arc::clone(&runtime.execution_session),
            blobs: Arc::clone(&runtime.blobs),
            _app_lock: runtime._application_lock.try_clone().map_err(|_| FAILED)?,
        })
    }
}
fn bounded(v: &impl Serialize) -> Result<(), String> {
    struct Limit(usize);
    impl std::io::Write for Limit {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            if b.len() > 8192usize.saturating_sub(self.0) {
                return Err(std::io::Error::other("candidate metadata bound"));
            }
            self.0 += b.len();
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Limit(0), v).map_err(|_| FAILED.into())
}
fn same(a: &impl Serialize, b: &impl Serialize) -> Result<bool, String> {
    bounded(a)?;
    bounded(b)?;
    Ok(serde_json::to_value(a).map_err(|_| FAILED)?
        == serde_json::to_value(b).map_err(|_| FAILED)?)
}
fn core<T>(result: codeswitch_orchestrator::Result<T>) -> Result<T, String> {
    result.map_err(|_| FAILED.into())
}
async fn run<T: Send + 'static>(
    state: State<'_, DesktopState>,
    work: impl FnOnce(Held, Arc<CandidateBroker>) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let broker = Arc::clone(&state.candidates);
    let permit = ReadPermit::acquire(Arc::clone(&broker.read_busy))?;
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        work(Held::capture(&runtime)?, broker)
    })
    .await
    .map_err(|_| FAILED.to_string())?
}
fn inputs(held: &Held, project: Uuid) -> Result<CandidateInputs, String> {
    if project.is_nil() {
        return Err(FAILED.into());
    }
    let snapshot = core(held.service.snapshot())?;
    if snapshot
        .project
        .as_ref()
        .is_none_or(|p| p.id != project.to_string())
    {
        return Err(FAILED.into());
    }
    let plan = core(held.service.production_plan_snapshot())?;
    let stamp = serde_json::to_value(&plan).map_err(|_| FAILED)?;
    let jobs = core(held.service.assignment_workspaces().list(&held.session))?;
    let mut result = CandidateInputs {
        project_id: project,
        project_revision: snapshot.revision,
        scope: None,
        assignments: vec![],
        unavailable_reason: Some("noApprovedTwoAssignmentPlan"),
        execution_available: false,
    };
    if plan.project_id != Some(project) {
        return Err(FAILED.into());
    }
    if let (Some(selection), Some(team)) = (plan.selection, plan.team) {
        if team.status == TeamPlanStatus::Approved {
            if let Some(approved) = team.approved.filter(|p| p.assignments.len() == 2) {
                result.scope = Some(CandidateScope {
                    selection: ProductionSelectionRequest {
                        expected_project_id: project,
                        expected_selection_revision: selection.revision,
                        expected_team_id: team.team_id,
                    },
                    expected_project_revision: snapshot.revision,
                    expected_team_revision: team.revision,
                    approved_plan_revision: approved.revision,
                    approved_plan_hash: approved.content_hash.clone(),
                });
                for assignment in &approved.assignments {
                    let job = jobs.iter().find(|j| {
                        j.project_id == project
                            && j.team_id == team.team_id
                            && j.request.assignment_id == assignment.id
                            && j.request.assignment_generation == assignment.generation
                            && j.request.approved_plan_hash == approved.content_hash
                    });
                    result.assignments.push(Assignment {
                        assignment_id: assignment.id,
                        assignment_generation: assignment.generation,
                        title: assignment.title.clone(),
                        job_id: job.map(|j| j.job_id),
                        workspace_id: job.map(|j| j.workspace_id),
                    });
                }
                result.unavailable_reason = None;
            }
        }
    }
    if core(held.service.snapshot())?.revision != snapshot.revision
        || serde_json::to_value(core(held.service.production_plan_snapshot())?)
            .map_err(|_| FAILED)?
            != stamp
    {
        return Err(FAILED.into());
    }
    Ok(result)
}
fn artifacts(held: &Held, request: ArtifactsRequest) -> Result<ArtifactsView, String> {
    bounded(&request)?;
    let project = request.scope.selection.expected_project_id;
    let view = inputs(held, project)?;
    if !same(view.scope.as_ref().ok_or(FAILED)?, &request.scope)? {
        return Err(FAILED.into());
    }
    let assignment = view
        .assignments
        .iter()
        .find(|a| {
            a.assignment_id == request.assignment_id
                && a.assignment_generation == request.assignment_generation
        })
        .ok_or(FAILED)?;
    let mut result = ArtifactsView {
        request: request.clone(),
        workspace_id: assignment.workspace_id,
        items: vec![],
        next_before_revision: None,
        execution_available: false,
    };
    if let Some(workspace) = assignment.workspace_id {
        let page = core(held.service.worker_artifacts().list(
            &held.session,
            workspace,
            request.before_revision,
            16,
        ))?;
        for receipt in page.items {
            let r = &receipt.record;
            let job = &r.source.job;
            if Some(job.job_id) != assignment.job_id
                || job.project_id != project
                || job.team_id != request.scope.selection.expected_team_id
                || job.request.assignment_id != assignment.assignment_id
                || job.request.assignment_generation != assignment.assignment_generation
                || job.request.approved_plan_hash != request.scope.approved_plan_hash
            {
                return Err(FAILED.into());
            }
            result.items.push(Artifact {
                pin: ArtifactCheckPin::from_record(r),
                job_id: job.job_id,
                workspace_id: workspace,
                file_count: r.file_count(),
                raw_bytes: r.raw_bytes(),
                lifecycle_settled: receipt.lifecycle_settled,
            });
        }
        result.next_before_revision = page.next_before_revision;
    } else if request.before_revision.is_some() {
        return Err(FAILED.into());
    }
    let after = inputs(held, project)?;
    if !same(after.scope.as_ref().ok_or(FAILED)?, &request.scope)?
        || !after.assignments.iter().any(|a| {
            a.assignment_id == assignment.assignment_id
                && a.workspace_id == assignment.workspace_id
                && a.job_id == assignment.job_id
        })
    {
        return Err(FAILED.into());
    }
    Ok(result)
}
impl CandidateBroker {
    fn require_creation_available(&self, entries: &BTreeMap<Uuid, Entry>) -> Result<(), String> {
        if self.shutting_down.load(Ordering::Acquire)
            || entries.values().any(|e| e.view.owner_retained)
            || self.inspection_busy.load(Ordering::Acquire)
        {
            return Err(BUSY.into());
        }
        Ok(())
    }
    fn start_retained(
        self: &Arc<Self>,
        held: Held,
        request: IntegrationCandidateRequest,
        original_task: Arc<crate::native_activity::candidate_task::Task>,
    ) -> Result<CreationView, String> {
        bounded(&request)?;
        if request.command_id.is_nil() {
            return Err(FAILED.into());
        }
        let (send, recv) = mpsc::sync_channel(1);
        let stop = original_task.stop.clone();
        let view = CreationView {
            request: request.clone(),
            revision: 1,
            phase: CreationPhase::Preparing,
            in_flight: true,
            owner_retained: true,
            stop_requested: false,
            receipt: None,
            error: None,
            execution_available: false,
        };
        {
            let mut entries = self.entries.lock().map_err(|_| FAILED)?;
            if let Some(old) = entries.get(&request.command_id) {
                return if same(&old.view.request, &request)? {
                    Ok(old.view.clone())
                } else {
                    Err(FAILED.into())
                };
            }
            self.require_creation_available(&entries)?;
            // Completed summaries are recoverable from durable history. An
            // unresolved original owner is never a cache-eviction candidate.
            if entries.len() >= 64 {
                let id = entries
                    .iter()
                    .find(|(_, e)| !e.view.owner_retained)
                    .map(|(id, _)| *id)
                    .ok_or(BUSY)?;
                entries.remove(&id);
            }
            entries.insert(
                request.command_id,
                Entry {
                    view: view.clone(),
                    stop: stop.clone(),
                    control: send,
                },
            );
        }
        match self.inspection.lock() {
            Ok(mut cached) => {
                if let Some(old) = cached.take() {
                    old.stop.cancel();
                }
            }
            Err(_) => {
                self.finish(request.command_id, None, Some(FAILED.into()));
                return Err(FAILED.into());
            }
        }
        let discard_destination = (|| {
            if let Some(original) = self
                .destination_control
                .lock()
                .map_err(|_| FAILED)?
                .as_ref()
            {
                original.stop.cancel();
            }
            self.destination.lock().map_err(|_| FAILED)?.take();
            Ok::<(), &str>(())
        })();
        if discard_destination.is_err() {
            self.finish(request.command_id, None, Some(FAILED.into()));
            return Err(FAILED.into());
        }
        let broker = Arc::clone(self);
        let command = request.command_id;
        let thread_request = request.clone();
        let worker = original_task.spawn(move || {
            if let Err(error) = broker.create(&held, &thread_request, &stop, recv) {
                broker.finish(command, None, Some(FAILED.into()));
                return Err(error);
            }
            // The exact fixed synchronous publication callback has returned;
            // no prepared object or sampler escapes this stack. Receipt alone
            // never sheds the task: its actual joins are checked independently.
            let view = broker.view(command)?;
            view.receipt
                .as_ref()
                .map(|receipt| custody::completed_candidate(&thread_request, receipt))
                .transpose()
        });
        if worker.is_err() {
            self.finish(command, None, Some(FAILED.into()));
        }
        self.view(command)
    }
    fn create(
        &self,
        held: &Held,
        request: &IntegrationCandidateRequest,
        stop: &VolumeCancellation,
        receiver: Receiver<Control>,
    ) -> Result<(), String> {
        let service = held.service.integration_candidates();
        match core(service.prepare_user(&held.session, request, stop))? {
            IntegrationCandidatePreparation::Existing(receipt) => {
                self.finish(request.command_id, Some(*receipt), None)
            }
            IntegrationCandidatePreparation::Prepared(mut original) => loop {
                match original.publish(&held.blobs) {
                    Ok(receipt) => {
                        self.finish(request.command_id, Some(receipt), None);
                        break;
                    }
                    Err(codeswitch_orchestrator::Error::Persistence(_)) if !stop.is_cancelled() => {
                        self.update(request.command_id, |v| {
                            v.phase = CreationPhase::PersistencePending;
                            v.in_flight = false;
                            v.error = Some(PENDING.into());
                        })?;
                        let message = loop {
                            if stop.is_cancelled() {
                                break Ok(Control::Stop);
                            }
                            match receiver.recv_timeout(std::time::Duration::from_millis(100)) {
                                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                                result => break result,
                            }
                        };
                        match message {
                            Ok(Control::Retry) if !stop.is_cancelled() => continue,
                            _ => {
                                self.finish(request.command_id, None, None);
                                break;
                            }
                        }
                    }
                    Err(_) => {
                        self.finish(request.command_id, None, Some(FAILED.into()));
                        break;
                    }
                }
            },
        }
        Ok(())
    }
    fn update(
        &self,
        id: Uuid,
        action: impl FnOnce(&mut CreationView),
    ) -> Result<CreationView, String> {
        let mut entries = self.entries.lock().map_err(|_| FAILED)?;
        let entry = entries.get_mut(&id).ok_or(FAILED)?;
        action(&mut entry.view);
        entry.view.revision = entry.view.revision.checked_add(1).ok_or(FAILED)?;
        Ok(entry.view.clone())
    }
    fn finish(
        &self,
        id: Uuid,
        receipt: Option<IntegrationCandidateReceipt>,
        error: Option<String>,
    ) {
        let _ = self.update(id, |v| {
            v.phase = if receipt.is_some() {
                CreationPhase::Saved
            } else if v.stop_requested {
                CreationPhase::Stopped
            } else {
                CreationPhase::Failed
            };
            v.receipt = receipt;
            v.error = error;
            v.in_flight = false;
            v.owner_retained = false;
        });
    }
    fn view(&self, id: Uuid) -> Result<CreationView, String> {
        self.entries
            .lock()
            .map_err(|_| FAILED)?
            .get(&id)
            .map(|e| e.view.clone())
            .ok_or_else(|| FAILED.into())
    }
    fn control(
        &self,
        request: &IntegrationCandidateRequest,
        stop: bool,
    ) -> Result<CreationView, String> {
        bounded(request)?;
        let mut entries = if stop {
            self.entries.try_lock().map_err(|_| FAILED)?
        } else {
            self.entries.lock().map_err(|_| FAILED)?
        };
        let e = entries.get_mut(&request.command_id).ok_or(FAILED)?;
        if !same(&e.view.request, request)? {
            return Err(FAILED.into());
        }
        if stop {
            e.stop.cancel();
            e.view.stop_requested = true;
            let _ = e.control.try_send(Control::Stop);
        } else {
            if !e.view.owner_retained
                || e.view.in_flight
                || e.view.stop_requested
                || e.view.phase != CreationPhase::PersistencePending
            {
                return Err(FAILED.into());
            }
            e.control.try_send(Control::Retry).map_err(|_| BUSY)?;
            e.view.in_flight = true;
            e.view.phase = CreationPhase::Preparing;
            e.view.error = None;
        }
        e.view.revision = e.view.revision.checked_add(1).ok_or(FAILED)?;
        Ok(e.view.clone())
    }
    fn stop_destination(
        &self,
        request: &IntegrationDestinationRequest,
    ) -> Result<DestinationStop, String> {
        bounded(request)?;
        let mut found = false;
        if let Some(active) = self
            .destination_control
            .lock()
            .map_err(|_| FAILED)?
            .as_ref()
        {
            if same(&active.request, request)? {
                active.stop.cancel();
                found = true;
            }
        }
        if !found {
            return Err(FAILED.into());
        }
        Ok(DestinationStop {
            request: request.clone(),
            stop_requested: true,
        })
    }
    pub(crate) fn shutdown(&self) {
        self.reviews.shutdown();
        self.check_selection.shutdown();
        self.shutting_down.store(true, Ordering::Release);
        if let Ok(stop) = self.inspection_stop.lock() {
            if let Some(stop) = &*stop {
                stop.cancel();
            }
        }
        if let Ok(active) = self.destination_control.lock() {
            if let Some(active) = &*active {
                active.stop.cancel();
            }
        }
        if let Ok(entries) = self.entries.lock() {
            for e in entries.values() {
                e.stop.cancel();
                let _ = e.control.try_send(Control::Stop);
            }
        }
        if let Ok(inspection) = self.inspection.lock() {
            if let Some(i) = &*inspection {
                i.stop.cancel();
            }
        }
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Lookup {
    request: IntegrationCandidateRequest,
    attempt: &'static str,
    receipt: Option<IntegrationCandidateReceipt>,
    creation: Option<CreationView>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HistoryRequest {
    project_id: Uuid,
    expected_index_revision: Option<u64>,
    after: usize,
    limit: usize,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct InspectRequest {
    project_id: Uuid,
    candidate_id: Uuid,
    expected_revision: u64,
    expected_merge_digest: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct InspectionIdentity {
    project_id: Uuid,
    candidate_id: Uuid,
    merge_digest: String,
    inspection_digest: String,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PageRequest {
    project_id: Uuid,
    candidate_id: Uuid,
    merge_digest: String,
    inspection_digest: String,
    after: usize,
    limit: usize,
}
impl PageRequest {
    fn identity(&self) -> InspectionIdentity {
        InspectionIdentity {
            project_id: self.project_id,
            candidate_id: self.candidate_id,
            merge_digest: self.merge_digest.clone(),
            inspection_digest: self.inspection_digest.clone(),
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct FileRequest {
    project_id: Uuid,
    candidate_id: Uuid,
    merge_digest: String,
    inspection_digest: String,
    entry_id: String,
}
impl FileRequest {
    fn identity(&self) -> InspectionIdentity {
        InspectionIdentity {
            project_id: self.project_id,
            candidate_id: self.candidate_id,
            merge_digest: self.merge_digest.clone(),
            inspection_digest: self.inspection_digest.clone(),
        }
    }
}

#[tauri::command]
pub(crate) async fn get_integration_candidate_inputs(
    state: State<'_, DesktopState>,
    request: InputsRequest,
) -> Result<CandidateInputs, String> {
    run(state, move |held, _| {
        inputs(&held, request.expected_project_id)
    })
    .await
}
#[tauri::command]
pub(crate) async fn get_integration_candidate_artifacts(
    state: State<'_, DesktopState>,
    request: ArtifactsRequest,
) -> Result<ArtifactsView, String> {
    run(state, move |held, _| artifacts(&held, request)).await
}
#[tauri::command]
pub(crate) async fn create_integration_candidate(
    state: State<'_, DesktopState>,
    request: IntegrationCandidateRequest,
) -> Result<CreationView, String> {
    custody::create(&state.native_activity, &state.candidates, request, || {
        state.startup.runtime()
    })
}
#[tauri::command]
pub(crate) fn retry_integration_candidate(
    state: State<'_, DesktopState>,
    request: IntegrationCandidateRequest,
) -> Result<CreationView, String> {
    state.candidates.control(&request, false)
}
#[tauri::command]
pub(crate) fn stop_integration_candidate(
    state: State<'_, DesktopState>,
    request: IntegrationCandidateRequest,
) -> Result<CreationView, String> {
    crate::native_activity::candidate_task::cancel(
        &state.native_activity,
        &custody::Request::Candidate(Box::new(request.clone())),
    )?;
    state.candidates.control(&request, true)
}
#[tauri::command]
pub(crate) async fn get_integration_candidate_receipt(
    state: State<'_, DesktopState>,
    request: IntegrationCandidateRequest,
) -> Result<Lookup, String> {
    run(state, move |held, broker| {
        bounded(&request)?;
        // Read the local phase first: if it already says Saved, its durable
        // receipt must be visible. A later completion may legitimately leave
        // this response with an older local phase and a newly saved receipt.
        let creation = broker
            .entries
            .lock()
            .map_err(|_| FAILED)?
            .get(&request.command_id)
            .map(|e| e.view.clone());
        let receipt = core(
            held.service
                .integration_candidates()
                .receipt(&held.session, &request),
        )?;
        if creation
            .as_ref()
            .is_some_and(|v| !same(&v.request, &request).unwrap_or(false))
        {
            return Err(FAILED.into());
        }
        let attempt = creation.as_ref().map_or("unseen", |v| {
            if v.owner_retained {
                "inFlight"
            } else {
                "terminal"
            }
        });
        Ok(Lookup {
            request,
            receipt,
            creation,
            attempt,
        })
    })
    .await
}
#[tauri::command]
pub(crate) async fn get_integration_candidate_history(
    state: State<'_, DesktopState>,
    request: HistoryRequest,
) -> Result<IntegrationCandidatePage, String> {
    run(state, move |held, _| {
        core(held.service.integration_candidates().list(
            &held.session,
            request.project_id,
            request.expected_index_revision,
            request.after,
            request.limit,
        ))
    })
    .await
}
#[tauri::command]
pub(crate) async fn inspect_integration_candidate(
    state: State<'_, DesktopState>,
    request: InspectRequest,
) -> Result<IntegrationInspectionSummary, String> {
    run(state, move |held, broker| {
        bounded(&request)?;
        let stop = VolumeCancellation::default();
        let _permit = InspectionPermit::acquire(&broker, &stop)?;
        if let Some(old) = broker.inspection.lock().map_err(|_| FAILED)?.take() {
            old.stop.cancel();
        }
        let service = held.service.integration_candidates();
        let data = core(service.inspect(
            &held.session,
            request.project_id,
            request.candidate_id,
            request.expected_revision,
            &request.expected_merge_digest,
            &held.blobs,
            &stop,
        ))?;
        let summary = core(service.inspection_summary(&held.session, &data))?;
        let identity = InspectionIdentity {
            project_id: request.project_id,
            candidate_id: request.candidate_id,
            merge_digest: request.expected_merge_digest,
            inspection_digest: summary.inspection_digest.clone(),
        };
        *broker.inspection.lock().map_err(|_| FAILED)? = Some(Inspector {
            data,
            identity,
            stop,
        });
        Ok(summary)
    })
    .await
}
#[tauri::command]
pub(crate) async fn get_integration_inspection_page(
    state: State<'_, DesktopState>,
    request: PageRequest,
) -> Result<IntegrationInspectionPage, String> {
    run(state, move |held, broker| {
        bounded(&request)?;
        let identity = request.identity();
        let cache = broker.inspection.lock().map_err(|_| FAILED)?;
        let i = cache.as_ref().ok_or(FAILED)?;
        if !same(&i.identity, &identity)? {
            return Err(FAILED.into());
        }
        core(held.service.integration_candidates().inspection_page(
            &held.session,
            &i.data,
            &identity.inspection_digest,
            request.after,
            request.limit,
        ))
    })
    .await
}
#[tauri::command]
pub(crate) async fn get_integration_inspection_file(
    state: State<'_, DesktopState>,
    request: FileRequest,
) -> Result<IntegrationInspectionFile, String> {
    run(state, move |held, broker| {
        bounded(&request)?;
        let identity = request.identity();
        if request.entry_id.len() != 64 {
            return Err(FAILED.into());
        }
        let cache = broker.inspection.lock().map_err(|_| FAILED)?;
        let i = cache.as_ref().ok_or(FAILED)?;
        if !same(&i.identity, &identity)? {
            return Err(FAILED.into());
        }
        core(held.service.integration_candidates().inspection_file(
            &held.session,
            &i.data,
            &identity.inspection_digest,
            &request.entry_id,
        ))
    })
    .await
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DestinationStop {
    request: IntegrationDestinationRequest,
    stop_requested: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DestinationPageRequest {
    project_id: Uuid,
    candidate_id: Uuid,
    merge_digest: String,
    observation_digest: String,
    after: usize,
    limit: usize,
}
impl DestinationPageRequest {
    fn matches(
        &self,
        request: &IntegrationDestinationRequest,
        digest: &str,
    ) -> Result<bool, String> {
        bounded(self)?;
        Ok(self.project_id == request.project_id
            && self.candidate_id == request.candidate_id
            && self.merge_digest == request.expected_merge_digest
            && self.observation_digest == digest)
    }
}
struct DestinationOperation {
    _permit: InspectionPermit,
}
impl DestinationOperation {
    fn begin(
        broker: &Arc<CandidateBroker>,
        request: &IntegrationDestinationRequest,
        stop: &VolumeCancellation,
    ) -> Result<Self, String> {
        bounded(request)?;
        let permit = InspectionPermit::acquire(broker, stop)?;
        let mut control = broker.destination_control.lock().map_err(|_| FAILED)?;
        if let Some(previous) = control.replace(DestinationControl {
            request: request.clone(),
            stop: stop.clone(),
        }) {
            previous.stop.cancel();
        }
        drop(control);
        // A replacement is always an explicit observation. Cached reads never
        // enter here or renew the original token or observation deadline.
        broker.destination.lock().map_err(|_| FAILED)?.take();
        Ok(Self { _permit: permit })
    }
}
#[tauri::command]
pub(crate) async fn observe_integration_destination(
    state: State<'_, DesktopState>,
    request: IntegrationDestinationRequest,
) -> Result<IntegrationDestinationSummary, String> {
    // Reserve the original token before the first await or background scheduling.
    // Stop must also reach a read still waiting for a worker or Runtime capture.
    let broker = Arc::clone(&state.candidates);
    let read_permit = ReadPermit::acquire(Arc::clone(&broker.read_busy))?;
    let stop = VolumeCancellation::default();
    let operation = DestinationOperation::begin(&broker, &request, &stop)?;
    let runtime = state.startup.runtime()?;
    let original = Arc::clone(&broker);
    tauri::async_runtime::spawn_blocking(move || {
        // The actual worker owns both reservations. Dropping the awaiting IPC
        // future cannot allow creation/replacement while this read is live.
        let _operation = operation;
        let _read_permit = read_permit;
        let held = Held::capture(&runtime)?;
        let service = held.service.integration_candidates();
        let data = core(service.observe_destination(&held.session, &request, &held.blobs, &stop))?;
        let summary = core(service.destination_summary(&held.session, &data))?;
        *original.destination.lock().map_err(|_| FAILED)? = Some(DestinationSample {
            data,
            request,
            observation_digest: summary.observation_digest.clone(),
            stop,
        });
        Ok(summary)
    })
    .await
    .map_err(|_| FAILED.to_string())?
}

#[tauri::command]
pub(crate) async fn get_integration_destination_summary(
    state: State<'_, DesktopState>,
    request: IntegrationDestinationRequest,
) -> Result<IntegrationDestinationSummary, String> {
    run(state, move |held, broker| {
        bounded(&request)?;
        let cached = broker.destination.lock().map_err(|_| FAILED)?;
        let sample = cached.as_ref().ok_or(FAILED)?;
        if !same(&sample.request, &request)? {
            return Err(FAILED.into());
        }
        // History cannot recreate a sample; this only authenticates the same
        // retained metadata and original receipts, with no checkout reread.
        core(
            held.service
                .integration_candidates()
                .destination_summary(&held.session, &sample.data),
        )
    })
    .await
}
#[tauri::command]
pub(crate) async fn get_integration_destination_page(
    state: State<'_, DesktopState>,
    request: DestinationPageRequest,
) -> Result<IntegrationDestinationPage, String> {
    run(state, move |held, broker| {
        let cached = broker.destination.lock().map_err(|_| FAILED)?;
        let sample = cached.as_ref().ok_or(FAILED)?;
        if !request.matches(&sample.request, &sample.observation_digest)? {
            return Err(FAILED.into());
        }
        core(held.service.integration_candidates().destination_page(
            &held.session,
            &sample.data,
            &request.observation_digest,
            request.after,
            request.limit,
        ))
    })
    .await
}
#[tauri::command]
pub(crate) fn stop_integration_destination(
    state: State<'_, DesktopState>,
    request: IntegrationDestinationRequest,
) -> Result<DestinationStop, String> {
    state.candidates.stop_destination(&request)
}
struct ReadPermit(Arc<AtomicBool>);
impl ReadPermit {
    fn acquire(flag: Arc<AtomicBool>) -> Result<Self, String> {
        flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| BUSY)?;
        Ok(Self(flag))
    }
}
impl Drop for ReadPermit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
struct InspectionPermit {
    broker: Arc<CandidateBroker>,
}
impl InspectionPermit {
    fn acquire(broker: &Arc<CandidateBroker>, stop: &VolumeCancellation) -> Result<Self, String> {
        let entries = broker.entries.lock().map_err(|_| FAILED)?;
        if broker.shutting_down.load(Ordering::Acquire)
            || entries.values().any(|e| e.view.owner_retained)
        {
            return Err(BUSY.into());
        }
        let mut active = broker.inspection_stop.lock().map_err(|_| FAILED)?;
        broker
            .inspection_busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| BUSY)?;
        *active = Some(stop.clone());
        if broker.shutting_down.load(Ordering::Acquire) {
            stop.cancel();
        }
        Ok(Self {
            broker: Arc::clone(broker),
        })
    }
}
impl Drop for InspectionPermit {
    fn drop(&mut self) {
        if let Ok(mut active) = self.broker.inspection_stop.lock() {
            active.take();
        }
        self.broker.inspection_busy.store(false, Ordering::Release);
    }
}
#[cfg(test)]
#[path = "integration_candidates_tests.rs"]
mod tests;
