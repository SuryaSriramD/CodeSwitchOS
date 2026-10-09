//! Desktop first-use dependency adapter. It adds no native admission authority.
//! The original callback stays on the existing workspace executor's owning stack.
use super::*;
use codeswitch_orchestrator::{
    artifact_dependencies::{
        DependencyScope, DependencySelectionPin, DependencyVersionCommand,
        DependencyVersionReceipt, DependencyVersionView,
    },
    managed_workspace::consumption::{
        ArtifactConsumptionPhase, ArtifactConsumptionProgress, ArtifactConsumptionRecord,
        DependencyWorkspaceRetention,
    },
    plans::TeamPlanStatus,
    project_checks::artifact_requests::ArtifactCheckPin,
    project_checks::CheckSource,
};
use uuid::Uuid;

const MAX_RETRIES: usize = 16;
const DEPENDENCY_ERROR: &str = "The exact dependency input is unavailable. Refresh its original project, approved plan and artifact selection.";
const PENDING_ACK: &str = "The original preparation has an uncertain durable acknowledgment. Its owner and exact pending record are retained.";
const TERMINAL: &str = "Preparation cannot advance safely. Original resources and writer fences remain retained until the owner ends; no native effect will be retried.";

/// Created only on the original dependency callback stack. The retained core
/// borrow keeps its mount/app lock/root alive but grants no execution access.
pub(crate) struct DependencySessionControl<'session> {
    executor: &'session WorkspaceExecutor,
    id: &'session str,
    controls: &'session Controls,
    _retention: DependencyWorkspaceRetention<'session>,
}
impl DependencySessionControl<'_> {
    pub(crate) fn retain_turn(
        &self,
        turn: &mut codeswitch_orchestrator::native_worker::RetainedNativeWorkerTurn<'_, '_, '_>,
    ) -> codeswitch_orchestrator::Result<()> {
        self.controls.attempt.store(true, Ordering::Release);
        turn.request_stop();
        let publication = self
            .executor
            .dependency_session_fenced(self.id, turn.state().persistence_pending)
            .map_err(codeswitch_orchestrator::Error::InvalidState);
        // Only the same original owner is serviced. The handback owns the
        // nonresetting stop deadline and performs no SQL retries or input writes.
        while turn.state().settlement_available {
            turn.poll_settlement();
            thread::sleep(POLL);
        }
        self.wait_for_stop();
        publication
    }
    fn wait_for_stop(&self) {
        wait_for_session_stop(self.controls);
    }
}

fn wait_for_session_stop(controls: &Controls) {
    while !controls.turn.load(Ordering::Acquire) {
        thread::sleep(POLL);
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DependencyOverviewRequest {
    pub expected_project_id: Uuid,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DependencyArtifactsRequest {
    pub scope: DependencyScope,
    pub before_revision: Option<u64>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PrepareDependencyRequest {
    pub preparation: PrepareAssignmentWorkspaceRequest,
    pub scope: DependencyScope,
    pub selected: DependencySelectionPin,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DependencyRetryRequest {
    pub job_id: Uuid,
    pub expected_revision: u64,
    pub command_id: Uuid,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DependencyRetryReceipt {
    pub request: DependencyRetryRequest,
    pub acknowledged: bool,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DependencyArtifact {
    pub pin: ArtifactCheckPin,
    pub job_id: Uuid,
    pub workspace_id: Uuid,
    pub file_count: usize,
    pub raw_bytes: u64,
    pub lifecycle_settled: bool,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DependencyArtifactsView {
    pub scope: DependencyScope,
    pub workspace_id: Option<Uuid>,
    pub items: Vec<DependencyArtifact>,
    pub next_before_revision: Option<u64>,
    pub execution_available: bool,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConsumptionSummary {
    pub job_id: Uuid,
    pub workspace_id: Uuid,
    pub revision: u64,
    pub phase: ArtifactConsumptionPhase,
    pub original_capture_id: Uuid,
    pub original_snapshot_id: String,
    pub actual_snapshot_id: Option<String>,
    pub actual_capture_digest: Option<String>,
    pub history_only: bool,
    pub source: Option<CheckSource>,
    pub execution_available: bool,
}
impl ConsumptionSummary {
    fn record(
        record: &ArtifactConsumptionRecord,
        history_only: bool,
        source: Option<CheckSource>,
    ) -> Self {
        Self {
            job_id: record.job_id,
            workspace_id: record.workspace_id,
            revision: record.revision,
            phase: record.phase,
            original_capture_id: record.original_capture_id,
            original_snapshot_id: record.original_snapshot_id.clone(),
            actual_snapshot_id: record.observation.as_ref().map(|v| v.snapshot_id.clone()),
            actual_capture_digest: record
                .observation
                .as_ref()
                .map(|v| v.capture_digest.clone()),
            history_only,
            source,
            execution_available: false,
        }
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DependencyEdgeView {
    pub scope: DependencyScope,
    pub producer_title: String,
    pub consumer_title: String,
    pub producer_workspace_id: Option<Uuid>,
    pub consumer_job_id: Option<Uuid>,
    pub capture_selection_revision: u64,
    pub status: DependencyVersionView,
    pub consumption: Option<ConsumptionSummary>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DependencyOverview {
    pub project_id: Uuid,
    pub project_revision: u64,
    pub edges: Vec<DependencyEdgeView>,
    pub execution_available: bool,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DependencyOwnerView {
    pub request: PrepareDependencyRequest,
    pub owner: WorkspaceExecutorView,
    pub consumption: Option<ConsumptionSummary>,
    pub acknowledgement_pending: bool,
    pub retry_available: bool,
    pub terminal_uncertainty: bool,
    pub execution_available: bool,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum DependencyAttemptState {
    InFlight,
    Terminal,
    Unseen,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DependencyReceiptLookup {
    pub request: DependencyVersionCommand,
    pub receipt: Option<DependencyVersionReceipt>,
    pub attempt: DependencyAttemptState,
}
pub(super) struct DependencyChange {
    request: DependencyVersionCommand,
    in_flight: bool,
}
struct ChangeTicket {
    executor: Arc<WorkspaceExecutor>,
    command_id: Uuid,
}
impl Drop for ChangeTicket {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.executor.dependency_change.lock() {
            if let Some(attempt) = slot
                .as_mut()
                .filter(|a| a.request.command_id == self.command_id)
            {
                attempt.in_flight = false;
            }
        }
    }
}

pub(super) struct DependencyEntry {
    pub(super) request: PrepareDependencyRequest,
    progress: Option<ConsumptionSummary>,
    waiting: bool,
    terminal: bool,
    retry_sender: SyncSender<()>,
    retries: BTreeMap<Uuid, DependencyRetryReceipt>,
    final_job: Option<WorkspacePreparationView>,
}
impl DependencyEntry {
    pub(super) fn ended(&mut self, failed: bool) -> Option<WorkspacePreparationView> {
        self.waiting = false;
        self.terminal |= failed;
        self.final_job.take()
    }
    fn view(&self, owner: &WorkspaceExecutorView) -> DependencyOwnerView {
        DependencyOwnerView {
            request: self.request.clone(),
            owner: owner.clone(),
            consumption: self.progress.clone(),
            acknowledgement_pending: self.waiting,
            retry_available: self.waiting
                && owner.live
                && !self.terminal
                && !owner.cancellation_requested,
            terminal_uncertainty: self.terminal,
            execution_available: false,
        }
    }
}

/// Count escaped JSON bytes without first allocating a renderer-sized buffer.
fn bounded(value: &impl Serialize) -> Result<(), String> {
    struct Limit(usize);
    impl std::io::Write for Limit {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            if b.len() > 8192usize.saturating_sub(self.0) {
                return Err(std::io::Error::other("dependency metadata limit"));
            }
            self.0 += b.len();
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Limit(0), value).map_err(|_| DEPENDENCY_ERROR.to_string())
}
pub(super) fn same(a: &impl Serialize, b: &impl Serialize) -> Result<bool, String> {
    bounded(a)?;
    bounded(b)?;
    Ok(serde_json::to_value(a).map_err(|_| DEPENDENCY_ERROR)?
        == serde_json::to_value(b).map_err(|_| DEPENDENCY_ERROR)?)
}
fn native_inputs(runtime: &Arc<Mutex<DesktopRuntime>>) -> Result<Inputs, String> {
    Inputs::capture(runtime)
}

pub(crate) fn overview(
    runtime: Arc<Mutex<DesktopRuntime>>,
    request: DependencyOverviewRequest,
) -> Result<DependencyOverview, String> {
    let inputs = native_inputs(&runtime)?;
    read_overview(&inputs, request.expected_project_id)
}
fn read_overview(inputs: &Inputs, project: Uuid) -> Result<DependencyOverview, String> {
    if project.is_nil() {
        return Err(DEPENDENCY_ERROR.into());
    }
    let snapshot = inputs.service.snapshot().map_err(|_| DEPENDENCY_ERROR)?;
    if snapshot
        .project
        .as_ref()
        .is_none_or(|p| p.id != project.to_string())
    {
        return Err(DEPENDENCY_ERROR.into());
    }
    let plan = inputs
        .service
        .production_plan_snapshot()
        .map_err(|_| DEPENDENCY_ERROR)?;
    let plan_stamp = serde_json::to_value(&plan).map_err(|_| DEPENDENCY_ERROR)?;
    let baseline = inputs
        .service
        .project_baseline_view()
        .map_err(|_| DEPENDENCY_ERROR)?;
    let jobs = inputs
        .service
        .assignment_workspaces()
        .list(&inputs.session)
        .map_err(|_| DEPENDENCY_ERROR)?;
    if plan.project_id != Some(project) || baseline.project_id != Some(project) {
        return Err(DEPENDENCY_ERROR.into());
    }
    let mut edges = Vec::new();
    if let (Some(selection), Some(team)) = (plan.selection, plan.team) {
        if team.status == TeamPlanStatus::Approved {
            if let Some(approved) = team.approved {
                for consumer in &approved.assignments {
                    for producer_id in &consumer.depends_on {
                        let producer = approved
                            .assignments
                            .iter()
                            .find(|a| a.id == *producer_id)
                            .ok_or(DEPENDENCY_ERROR)?;
                        let scope = DependencyScope {
                            selection:
                                codeswitch_orchestrator::plan_desktop::ProductionSelectionRequest {
                                    expected_project_id: project,
                                    expected_selection_revision: selection.revision,
                                    expected_team_id: team.team_id,
                                },
                            expected_project_revision: snapshot.revision,
                            expected_team_revision: team.revision,
                            approved_plan_revision: approved.revision,
                            approved_plan_hash: approved.content_hash.clone(),
                            producer_assignment_id: producer.id,
                            producer_assignment_generation: producer.generation,
                            consumer_assignment_id: consumer.id,
                            consumer_assignment_generation: consumer.generation,
                        };
                        let find = |assignment: Uuid, generation: u64| {
                            jobs.iter().find(|j| {
                                j.project_id == project
                                    && j.team_id == team.team_id
                                    && j.request.assignment_id == assignment
                                    && j.request.assignment_generation == generation
                                    && j.request.approved_plan_hash == approved.content_hash
                            })
                        };
                        let producer_job = find(producer.id, producer.generation);
                        let consumer_job = find(consumer.id, consumer.generation);
                        let consumption = consumer_job
                            .map(|j| {
                                inputs
                                    .service
                                    .artifact_consumption_history(&inputs.session, j.workspace_id)
                            })
                            .transpose()
                            .map_err(|_| DEPENDENCY_ERROR)?
                            .flatten()
                            .map(|h| ConsumptionSummary::record(&h.record, true, Some(h.source)));
                        let status = inputs
                            .service
                            .artifact_dependencies()
                            .status(&inputs.session, &scope)
                            .map_err(|_| DEPENDENCY_ERROR)?;
                        edges.push(DependencyEdgeView {
                            scope,
                            producer_title: producer.title.clone(),
                            consumer_title: consumer.title.clone(),
                            producer_workspace_id: producer_job.map(|j| j.workspace_id),
                            consumer_job_id: consumer_job.map(|j| j.job_id),
                            capture_selection_revision: if baseline.selected.is_some() {
                                baseline.selection_revision
                            } else {
                                0
                            },
                            status,
                            consumption,
                        });
                    }
                }
            }
        }
    }
    if edges.len() > 2
        || inputs
            .service
            .snapshot()
            .map_err(|_| DEPENDENCY_ERROR)?
            .revision
            != snapshot.revision
        || serde_json::to_value(
            inputs
                .service
                .production_plan_snapshot()
                .map_err(|_| DEPENDENCY_ERROR)?,
        )
        .map_err(|_| DEPENDENCY_ERROR)?
            != plan_stamp
        || inputs
            .service
            .project_baseline_view()
            .map_err(|_| DEPENDENCY_ERROR)?
            .selection_revision
            != baseline.selection_revision
    {
        return Err(DEPENDENCY_ERROR.into());
    }
    Ok(DependencyOverview {
        project_id: project,
        project_revision: snapshot.revision,
        edges,
        execution_available: false,
    })
}
pub(crate) fn artifacts(
    runtime: Arc<Mutex<DesktopRuntime>>,
    request: DependencyArtifactsRequest,
) -> Result<DependencyArtifactsView, String> {
    bounded(&request)?;
    let inputs = native_inputs(&runtime)?;
    let find = |view: DependencyOverview| -> Result<DependencyEdgeView, String> {
        view.edges
            .into_iter()
            .find(|e| same(&e.scope, &request.scope).unwrap_or(false))
            .ok_or_else(|| DEPENDENCY_ERROR.into())
    };
    let edge = find(read_overview(
        &inputs,
        request.scope.selection.expected_project_id,
    )?)?;
    let mut view = DependencyArtifactsView {
        scope: request.scope.clone(),
        workspace_id: edge.producer_workspace_id,
        items: Vec::new(),
        next_before_revision: None,
        execution_available: false,
    };
    if let Some(workspace) = edge.producer_workspace_id {
        let page = inputs
            .service
            .worker_artifacts()
            .list(&inputs.session, workspace, request.before_revision, 16)
            .map_err(|_| DEPENDENCY_ERROR)?;
        for item in page.items {
            let source = &item.record.source.job;
            if source.project_id != request.scope.selection.expected_project_id
                || source.team_id != request.scope.selection.expected_team_id
                || source.request.assignment_id != request.scope.producer_assignment_id
                || source.request.assignment_generation
                    != request.scope.producer_assignment_generation
                || source.request.approved_plan_hash != request.scope.approved_plan_hash
            {
                return Err(DEPENDENCY_ERROR.into());
            }
            view.items.push(DependencyArtifact {
                pin: ArtifactCheckPin::from_record(&item.record),
                job_id: source.job_id,
                workspace_id: workspace,
                file_count: item.record.file_count(),
                raw_bytes: item.record.raw_bytes(),
                lifecycle_settled: item.lifecycle_settled,
            });
        }
        view.next_before_revision = page.next_before_revision;
    } else if request.before_revision.is_some() {
        return Err(DEPENDENCY_ERROR.into());
    }
    let final_edge = find(read_overview(
        &inputs,
        request.scope.selection.expected_project_id,
    )?)?;
    if final_edge.producer_workspace_id != edge.producer_workspace_id {
        return Err(DEPENDENCY_ERROR.into());
    }
    Ok(view)
}
pub(crate) fn change(
    runtime: Arc<Mutex<DesktopRuntime>>,
    request: DependencyVersionCommand,
) -> Result<DependencyVersionReceipt, String> {
    bounded(&request)?;
    let inputs = native_inputs(&runtime)?;
    inputs
        .service
        .artifact_dependencies()
        .change_user(&inputs.session, &request)
        .map_err(|_| DEPENDENCY_ERROR.into())
}
pub(crate) fn receipt(
    runtime: Arc<Mutex<DesktopRuntime>>,
    request: DependencyVersionCommand,
) -> Result<Option<DependencyVersionReceipt>, String> {
    bounded(&request)?;
    let inputs = native_inputs(&runtime)?;
    inputs
        .service
        .artifact_dependencies()
        .receipt(&inputs.session, &request)
        .map_err(|_| DEPENDENCY_ERROR.into())
}

impl WorkspaceExecutor {
    fn dependency_session_fenced(&self, id: &str, pending_ack: bool) -> Result<(), String> {
        let mut entries = self.entries.lock().map_err(|_| UNAVAILABLE)?;
        let entry = entries.get_mut(id).ok_or(UNAVAILABLE)?;
        if !entry.view.live || entry.dependency.is_none() {
            return Err(UNAVAILABLE.into());
        }
        let dependency = entry.dependency.as_mut().expect("original dependency lane");
        dependency.terminal = true;
        dependency.waiting |= pending_ack;
        if !entry.view.cancellation_requested {
            entry.view.phase = WorkspaceOwnerPhase::ReconciliationRequired;
            entry.view.error = Some(if dependency.waiting {
                "The original worker has an uncertain acknowledgment. Its exact pending record and workspace remain retained; retry and refresh are unavailable."
            } else {
                "The original dependency worker and workspace remain retained. Execution is fenced; refresh and reconciliation are not yet available."
            }.into());
        }
        advance(&mut entry.view)
    }

    fn scoped_dependency_session(
        &self,
        id: &str,
        execution: &ManagedWorkspaceExecution<'_>,
        retention: DependencyWorkspaceRetention<'_>,
        controls: &Controls,
        receiver: Receiver<QueuedWorkspaceTask>,
        validate: impl Fn() -> codeswitch_orchestrator::Result<()>,
    ) -> Result<(), String> {
        if retention.job_id().to_string() != id
            || retention.workspace_id() != execution.binding().workspace_id
        {
            return Err(RECONCILE.into());
        }
        let session = DependencySessionControl {
            executor: self,
            id,
            controls,
            _retention: retention,
        };
        let mut retain_worker = false;
        let result = (|| {
            validate().map_err(|_| RECONCILE.to_string())?;
            self.phase(id, WorkspaceOwnerPhase::Ready)?;
            let mut checked = Instant::now();
            loop {
                if controls.turn.load(Ordering::Acquire) {
                    return Ok(());
                }
                match receiver.recv_timeout(POLL) {
                    Ok(task) => {
                        retain_worker = task.retained_worker();
                        let cancellation = task.cancellation(controls);
                        if controls.turn.load(Ordering::Acquire) {
                            return Ok(());
                        }
                        validate().map_err(|_| RECONCILE.to_string())?;
                        self.phase(id, WorkspaceOwnerPhase::Running)?;
                        if controls.turn.load(Ordering::Acquire) {
                            return Ok(());
                        }
                        // One attempt only. The callback may keep its same native
                        // owner inside session.retain_turn; there is no requeue.
                        return catch_unwind(AssertUnwindSafe(|| {
                            task.run(
                                execution,
                                cancellation,
                                controls.helper.clone(),
                                Some(&session),
                            )
                        }))
                        .unwrap_or_else(|_| {
                            Err(codeswitch_orchestrator::Error::InvalidState(
                                RECONCILE.into(),
                            ))
                        })
                        .map_err(|_| RECONCILE.to_string());
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return Err(RECONCILE.into()),
                }
                if checked.elapsed() >= AUTHORITY_POLL {
                    validate().map_err(|_| RECONCILE.to_string())?;
                    checked = Instant::now();
                }
            }
        })();
        // Legacy callbacks preserve their one-shot lifetime and original Stop
        // token. Only the explicit trusted Worker variant opts into retention.
        if !retain_worker {
            return result;
        }
        controls.attempt.store(true, Ordering::Release);
        // On failure before a Ready native owner exists, the old native setup
        // cleanup rules still apply, while this original workspace remains held.
        let publication = self.dependency_session_fenced(id, false);
        session.wait_for_stop();
        result.and(publication)
    }

    pub(crate) fn dependency_views(&self) -> Result<Vec<DependencyOwnerView>, String> {
        Ok(self
            .entries
            .lock()
            .map_err(|_| UNAVAILABLE)?
            .values()
            .filter_map(|e| e.dependency.as_ref().map(|d| d.view(&e.view)))
            .collect())
    }
    pub(crate) fn retry_dependency(
        &self,
        request: DependencyRetryRequest,
    ) -> Result<DependencyRetryReceipt, String> {
        if request.command_id.is_nil() || request.job_id.is_nil() {
            return Err(STALE.into());
        }
        let mut entries = self.entries.lock().map_err(|_| UNAVAILABLE)?;
        let entry = entries
            .get_mut(&request.job_id.to_string())
            .ok_or(UNAVAILABLE)?;
        let dependency = entry.dependency.as_mut().ok_or(UNAVAILABLE)?;
        if let Some(old) = dependency.retries.get(&request.command_id) {
            return if old.request == request {
                Ok(old.clone())
            } else {
                Err(STALE.into())
            };
        }
        if dependency.retries.len() >= MAX_RETRIES
            || !dependency.waiting
            || dependency.terminal
            || !entry.view.live
            || entry.view.cancellation_requested
            || request.expected_revision != entry.view.revision
        {
            return Err(STALE.into());
        }
        // This advances an actual retained owner; collection closure refuses
        // a new retry while exact already-recorded receipts remain readable.
        if let Some(task) = &entry.task {
            task.upgrade().ok_or(UNAVAILABLE)?.before_queue()?;
        } else {
            #[cfg(not(test))]
            return Err(UNAVAILABLE.into());
        }
        dependency
            .retry_sender
            .try_send(())
            .map_err(|_| UNAVAILABLE)?;
        dependency.waiting = false;
        let receipt = DependencyRetryReceipt {
            request,
            acknowledged: true,
        };
        dependency
            .retries
            .insert(receipt.request.command_id, receipt.clone());
        advance(&mut entry.view)?;
        Ok(receipt)
    }
    pub(crate) fn start_dependency(
        self: &Arc<Self>,
        runtime: Arc<Mutex<DesktopRuntime>>,
        request: PrepareDependencyRequest,
    ) -> Result<DependencyOwnerView, String> {
        bounded(&request)?;
        validate_command(&request.preparation.command_id)?;
        // Same-command recovery is metadata only, even off the currently selected project.
        if let Some(old) = self
            .dependency_views()?
            .into_iter()
            .find(|v| v.request.preparation.command_id == request.preparation.command_id)
        {
            return if same(&old.request, &request)? {
                Ok(old)
            } else {
                Err(STALE.into())
            };
        }
        let (mut activity, resources, inputs) =
            self.original_inputs(&runtime, &request.preparation)?;
        activity.begin()?;
        let outcome = inputs
            .service
            .create_original_assignment_dependency_workspace(
                &inputs.session,
                &request.preparation,
                &inputs.root,
                &request.scope,
                &request.selected,
            )
            .map_err(|_| DEPENDENCY_ERROR)?;
        let original = match outcome {
            WorkspaceCreationOutcome::Historical(job) => {
                activity.scope_returned()?;
                self.merge_history(vec![*job.clone()])?;
                return Ok(DependencyOwnerView {
                    request,
                    owner: self.get(&job.job_id.to_string())?,
                    consumption: inputs
                        .service
                        .artifact_consumption_history(&inputs.session, job.workspace_id)
                        .map_err(|_| DEPENDENCY_ERROR)?
                        .map(|h| ConsumptionSummary::record(&h.record, true, Some(h.source))),
                    acknowledgement_pending: false,
                    retry_available: false,
                    terminal_uncertainty: true,
                    execution_available: false,
                });
            }
            WorkspaceCreationOutcome::Original(original) => original,
        };
        let job = original.view().clone();
        let service = Arc::clone(&inputs.service);
        let session = Arc::clone(&inputs.session);
        let root = inputs.root.clone();
        let (retry_sender, retry_receiver) = mpsc::sync_channel(1);
        let dependency = DependencyEntry {
            request: request.clone(),
            progress: None,
            waiting: false,
            terminal: false,
            retry_sender,
            retries: BTreeMap::new(),
            final_job: None,
        };
        let id = job.job_id.to_string();
        original
            .consume_for_launch(&service, &session, &request.preparation, &root, |_| {
                self.launch_original(
                    activity,
                    resources,
                    job,
                    Some(dependency),
                    move |executor, id, controls, receiver| {
                        let keepalive: Arc<dyn Send + Sync> = Arc::new(inputs._application_lock);
                        let options = VolumeOperationOptions {
                            cancellation: controls.helper.clone(),
                            ..VolumeOperationOptions::default()
                        };
                        let jobs = inputs.service.assignment_workspaces();
                        let job_id = id.parse().map_err(|_| UNAVAILABLE.to_string())?;
                        let result = jobs.with_dependency_owner(
                            &inputs.session,
                            job_id,
                            &inputs.blobs,
                            &options,
                            keepalive,
                            |original| {
                                loop {
                                    if controls.turn.load(Ordering::Acquire) {
                                        original.request_stop();
                                        return Err(codeswitch_orchestrator::Error::InvalidState(
                                            TERMINAL.into(),
                                        ));
                                    }
                                    let advanced = original.advance();
                                    let progress = original.progress();
                                    let waiting = matches!(
                                        &advanced,
                                        Err(codeswitch_orchestrator::Error::Persistence(_))
                                    ) && progress.persistence_pending
                                        && !progress.reconciliation_required
                                        && !progress.history_only;
                                    let terminal = advanced.is_err() && !waiting;
                                    executor
                                        .publish_dependency(&id, &progress, waiting, terminal)
                                        .map_err(codeswitch_orchestrator::Error::InvalidState)?;
                                    if let Ok(job) = jobs.get(&inputs.session, job_id) {
                                        let _ = executor.publish_job(&id, job);
                                    }
                                    if advanced.is_err() {
                                        // No automatic retry. The same retained private pending payload is
                                        // serviced only by one explicit request. Terminal effects never replay.
                                        loop {
                                            if controls.turn.load(Ordering::Acquire) {
                                                original.request_stop();
                                                return Err(
                                                    codeswitch_orchestrator::Error::InvalidState(
                                                        TERMINAL.into(),
                                                    ),
                                                );
                                            }
                                            match retry_receiver.recv_timeout(POLL) {
                                                Ok(()) if waiting => break,
                                                Ok(()) | Err(RecvTimeoutError::Timeout) => {}
                                                Err(RecvTimeoutError::Disconnected) => return Err(
                                                    codeswitch_orchestrator::Error::InvalidState(
                                                        TERMINAL.into(),
                                                    ),
                                                ),
                                            }
                                        }
                                        continue;
                                    }
                                    let job = jobs.get(&inputs.session, job_id);
                                    if !progress.history_only {
                                        if let Ok(job) = &job {
                                            if matches!(
                                                job.status,
                                                WorkspacePreparationStatus::Pending
                                                    | WorkspacePreparationStatus::Preparing
                                            ) && progress.record.as_ref().is_some_and(|r| {
                                                r.phase != ArtifactConsumptionPhase::Prepared
                                            }) {
                                                continue;
                                            }
                                            // Phase/revision 5 alone is never the completed allocation handoff.
                                            if job.status == WorkspacePreparationStatus::Prepared {
                                                if let Ok(execution) = original.execution() {
                                                    executor.publish_job(&id, job.clone()).map_err(
                                                codeswitch_orchestrator::Error::InvalidState,
                                            )?;
                                                    return executor
                                                .scoped_dependency_session(
                                                    &id,
                                                    &execution,
                                                    original.retain_nonexecuting()?,
                                                    &controls,
                                                    receiver,
                                                    || jobs.validate_owner(&inputs.session, job_id),
                                                )
                                                .map_err(
                                                    codeswitch_orchestrator::Error::InvalidState,
                                                );
                                                }
                                            }
                                        }
                                    }
                                    // A failed final current/physical check cannot grant Ready or
                                    // discard the original owner while the user inspects the error.
                                    original.request_stop();
                                    executor
                                        .publish_dependency(&id, &progress, false, true)
                                        .map_err(codeswitch_orchestrator::Error::InvalidState)?;
                                    while !controls.turn.load(Ordering::Acquire) {
                                        if matches!(
                                            retry_receiver.recv_timeout(POLL),
                                            Err(RecvTimeoutError::Disconnected)
                                        ) {
                                            break;
                                        }
                                    }
                                    return Err(codeswitch_orchestrator::Error::InvalidState(
                                        TERMINAL.into(),
                                    ));
                                }
                            },
                        );
                        if let Ok(job) = jobs.get(&inputs.session, job_id) {
                            let _ = executor.retain_final_dependency_job(&id, job);
                        }
                        result.map(|_| ()).map_err(|_| RECONCILE.to_string())
                    },
                )
                .map_err(codeswitch_orchestrator::Error::InvalidState)
            })
            .map_err(|_| RECONCILE.to_string())?;
        self.dependency_views()?
            .into_iter()
            .find(|v| v.owner.job.job_id.to_string() == id)
            .ok_or_else(|| UNAVAILABLE.into())
    }
    // Final durable metadata cannot become visible beside the old Ready phase.
    // The outer owner first unwinds its scope and signals Stop, then finish()
    // publishes this job and the ended phase in one entry-lock transaction.
    fn retain_final_dependency_job(
        &self,
        id: &str,
        job: WorkspacePreparationView,
    ) -> Result<(), String> {
        let mut entries = self.entries.lock().map_err(|_| UNAVAILABLE)?;
        let entry = entries.get_mut(id).ok_or(UNAVAILABLE)?;
        if !same_job(&entry.view.job, &job)? {
            return Err(STALE.into());
        }
        if job.revision >= entry.view.job.revision {
            entry.dependency.as_mut().ok_or(UNAVAILABLE)?.final_job = Some(job);
        }
        Ok(())
    }

    fn publish_dependency(
        &self,
        id: &str,
        progress: &ArtifactConsumptionProgress,
        waiting: bool,
        terminal: bool,
    ) -> Result<(), String> {
        let mut entries = self.entries.lock().map_err(|_| UNAVAILABLE)?;
        let entry = entries.get_mut(id).ok_or(UNAVAILABLE)?;
        let dependency = entry.dependency.as_mut().ok_or(UNAVAILABLE)?;
        if let Some(record) = &progress.record {
            dependency.progress = Some(ConsumptionSummary::record(
                record,
                progress.history_only,
                None,
            ));
        }
        dependency.waiting = waiting;
        dependency.terminal |= terminal;
        entry.view.error = if terminal {
            Some(TERMINAL.into())
        } else if waiting {
            Some(PENDING_ACK.into())
        } else {
            None
        };
        advance(&mut entry.view)
    }
}

// No runtime mutex survives capture; synchronous reads and mutations run off the UI thread.
async fn on_runtime<T: Send + 'static>(
    state: tauri::State<'_, crate::DesktopState>,
    operation: impl FnOnce(Arc<Mutex<DesktopRuntime>>) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || operation(runtime))
        .await
        .map_err(|_| RECONCILE.to_string())?
}
#[tauri::command]
pub(crate) async fn get_dependency_inputs(
    state: tauri::State<'_, crate::DesktopState>,
    request: DependencyOverviewRequest,
) -> Result<DependencyOverview, String> {
    on_runtime(state, move |runtime| overview(runtime, request)).await
}
#[tauri::command]
pub(crate) async fn get_dependency_artifacts(
    state: tauri::State<'_, crate::DesktopState>,
    request: DependencyArtifactsRequest,
) -> Result<DependencyArtifactsView, String> {
    on_runtime(state, move |runtime| artifacts(runtime, request)).await
}
#[tauri::command]
pub(crate) async fn change_dependency_input(
    state: tauri::State<'_, crate::DesktopState>,
    request: DependencyVersionCommand,
) -> Result<DependencyVersionReceipt, String> {
    bounded(&request)?;
    let runtime = state.startup.runtime()?;
    let executor = Arc::clone(&state.workspaces);
    {
        let mut slot = executor.dependency_change.lock().map_err(|_| UNAVAILABLE)?;
        if slot.as_ref().is_some_and(|a| a.in_flight) {
            return Err(
                "A dependency change is still in flight. Check its original receipt.".into(),
            );
        }
        if let Some(old) = slot
            .as_ref()
            .filter(|a| a.request.command_id == request.command_id)
        {
            if !same(&old.request, &request)? {
                return Err(STALE.into());
            }
        }
        *slot = Some(DependencyChange {
            request: request.clone(),
            in_flight: true,
        });
    }
    let ticket = ChangeTicket {
        executor: Arc::clone(&executor),
        command_id: request.command_id,
    };
    tauri::async_runtime::spawn_blocking(move || {
        let _lane = executor.dependency_lane.lock().map_err(|_| UNAVAILABLE)?;
        let result = change(runtime, request);
        drop(ticket);
        result
    })
    .await
    .map_err(|_| RECONCILE.to_string())?
}
#[tauri::command]
pub(crate) async fn get_dependency_input_receipt(
    state: tauri::State<'_, crate::DesktopState>,
    request: DependencyVersionCommand,
) -> Result<DependencyReceiptLookup, String> {
    bounded(&request)?;
    let runtime = state.startup.runtime()?;
    let executor = Arc::clone(&state.workspaces);
    tauri::async_runtime::spawn_blocking(move || {
        let _lane = executor.dependency_lane.lock().map_err(|_| UNAVAILABLE)?;
        let saved = receipt(runtime, request.clone())?;
        let slot = executor.dependency_change.lock().map_err(|_| UNAVAILABLE)?;
        let attempt = if let Some(old) = slot
            .as_ref()
            .filter(|a| a.request.command_id == request.command_id)
        {
            if !same(&old.request, &request)? {
                return Err(STALE.into());
            }
            if old.in_flight {
                DependencyAttemptState::InFlight
            } else {
                DependencyAttemptState::Terminal
            }
        } else {
            DependencyAttemptState::Unseen
        };
        Ok(DependencyReceiptLookup {
            request,
            receipt: saved,
            attempt,
        })
    })
    .await
    .map_err(|_| RECONCILE.to_string())?
}
#[tauri::command]
pub(crate) async fn prepare_dependency_workspace(
    state: tauri::State<'_, crate::DesktopState>,
    request: PrepareDependencyRequest,
) -> Result<DependencyOwnerView, String> {
    let runtime = state.startup.runtime()?;
    let executor = Arc::clone(&state.workspaces);
    tauri::async_runtime::spawn_blocking(move || executor.start_dependency(runtime, request))
        .await
        .map_err(|_| RECONCILE.to_string())?
}
#[tauri::command]
pub(crate) fn get_dependency_workspace_owners(
    state: tauri::State<'_, crate::DesktopState>,
) -> Result<Vec<DependencyOwnerView>, String> {
    state.workspaces.dependency_views()
}
#[tauri::command]
pub(crate) fn retry_dependency_workspace_ack(
    state: tauri::State<'_, crate::DesktopState>,
    request: DependencyRetryRequest,
) -> Result<DependencyRetryReceipt, String> {
    state.workspaces.retry_dependency(request)
}

#[cfg(test)]
#[path = "workspace_dependencies_tests.rs"]
mod tests;
