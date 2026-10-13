//! Explicit paired evaluations reuse direct chat's native provider owner.
use crate::{
    direct_chat::DirectChatBroker, native_activity::learning_evaluation_prepare as preparation,
    DesktopRuntime, DesktopState,
};
use codeswitch_orchestrator::{
    execution::CoreSession, learning_evaluation::*, service::CoordinatorService,
};
use codeswitch_storage::BlobStore;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, LazyLock, Mutex,
    },
};
use tauri::State;
use uuid::Uuid;
static GATE: Mutex<()> = Mutex::new(());
static CHECKS: LazyLock<Mutex<BTreeMap<Uuid, Arc<AtomicBool>>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));
pub fn stop_all_learning_checks() {
    if let Ok(checks) = CHECKS.lock() {
        for stop in checks.values() {
            stop.store(true, Ordering::Release);
        }
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectRequest {
    project_id: Uuid,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EvaluationRequest {
    project_id: Uuid,
    id: Uuid,
    expected_digest: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RollbackRequest {
    project_id: Uuid,
    expected_revision: u64,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EvaluationCatalog {
    evaluations: Vec<LearningEvaluationView>,
    active: ActiveLearningView,
}
struct Handles {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    blobs: Arc<BlobStore>,
    parent: PathBuf,
    _lock: crate::application_lock::ApplicationLockLease,
}
fn handles(runtime: &Arc<Mutex<DesktopRuntime>>) -> Result<Handles, String> {
    let r = runtime
        .lock()
        .map_err(|_| "Evaluation runtime unavailable")?;
    Ok(Handles {
        service: Arc::clone(&r.service),
        session: Arc::clone(&r.execution_session),
        blobs: Arc::clone(&r.blobs),
        parent: r.workspace_root.join("learning-evaluations"),
        _lock: r._application_lock.try_clone().map_err(|e| e.to_string())?,
    })
}
fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn exact(h: &Handles, request: &EvaluationRequest) -> Result<LearningEvaluationView, String> {
    let views = h
        .service
        .learning_evaluations(&h.session, request.project_id)
        .map_err(error)?;
    let view = views
        .into_iter()
        .find(|v| v.id == request.id && v.review_digest == request.expected_digest)
        .ok_or("Evaluation review changed. Refresh its exact inputs.")?;
    Ok(view)
}
fn catalog(
    h: &Handles,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    broker: &DirectChatBroker,
    project: Uuid,
) -> Result<EvaluationCatalog, String> {
    let mut evaluations = h
        .service
        .learning_evaluations(&h.session, project)
        .map_err(error)?;
    for view in &mut evaluations {
        for arm in &mut view.arms {
            if arm.working_copy.is_none() {
                continue;
            }
            let grant = h
                .service
                .evaluation_run_grant(&h.session, project, view.id, arm.arm)
                .map_err(error)?;
            let observation = broker.inspect_evaluation(runtime, &grant)?;
            arm.conversation_id = observation.conversation_id().map(str::to_owned);
            if let Some(reason) = observation.recovery_reason() {
                // Display-only recovery context, never a stored phase transition.
                view.message = reason.to_owned();
            }
        }
    }
    Ok(EvaluationCatalog {
        evaluations,
        active: h
            .service
            .active_learning(&h.session, project)
            .map_err(error)?,
    })
}

fn reconcile(
    h: &Handles,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    broker: &DirectChatBroker,
    view: &LearningEvaluationView,
) -> Result<(), String> {
    for arm in [EvaluationArm::Baseline, EvaluationArm::Candidate] {
        let value = &view.arms[if arm == EvaluationArm::Baseline { 0 } else { 1 }];
        if value.phase != "running" {
            continue;
        }
        let grant = h
            .service
            .evaluation_run_grant(&h.session, view.project_id, view.id, arm)
            .map_err(error)?;
        let observation = broker.inspect_evaluation(runtime, &grant)?;
        let Some(status) = observation.into_legacy_status() else {
            // A historical Clone grant cannot authorize a new native output
            // capture writer or turn missing archived content into unavailability.
            continue;
        };
        if let Some(conversation) = status.conversation {
            let turn = conversation
                .turns
                .iter()
                .find(|t| t.id == grant.run_id().to_string())
                .ok_or("Evaluation provider receipt changed")?;
            if !matches!(
                turn.phase,
                crate::direct_chat::Phase::Completed
                    | crate::direct_chat::Phase::Failed
                    | crate::direct_chat::Phase::Stopped
                    | crate::direct_chat::Phase::Interrupted
            ) {
                continue;
            }
            let evidence = EvaluationProviderEvidence {
                runtime: conversation
                    .native_session
                    .as_ref()
                    .map(|s| s.runtime_version.clone()),
                model: conversation
                    .native_session
                    .as_ref()
                    .and_then(|s| s.model.clone()),
                output: turn
                    .events
                    .iter()
                    .map(|e| e.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n"),
            };
            h.service
                .record_evaluation_provider_evidence(&h.session, &h.blobs, &grant, evidence)
                .map_err(error)?;
        } else {
            h.service
                .mark_learning_run_unavailable(&h.session, view.project_id, view.id, arm)
                .map_err(error)?;
        }
    }
    Ok(())
}
// Retain legacy callers on the same native original. A pending/lost reply never
// starts an independent worker, and cold history cannot manufacture preparation.
#[tauri::command]
pub fn prepare_learning_evaluation(
    state: State<'_, DesktopState>,
    request: PrepareLearningEvaluation,
) -> Result<LearningEvaluationView, String> {
    let runtime = state.startup.runtime()?;
    let view = preparation::submit(&state.native_activity, &runtime, request)?;
    if view.joined && !view.history_only {
        return view.result.ok_or_else(|| {
            view.error.unwrap_or_else(|| {
                "The original preparation requires recovery. Inspect its retained status.".into()
            })
        });
    }
    Err("Inspect the original evaluation preparation using its request identity; no replacement was started.".into())
}
#[tauri::command]
pub(crate) fn submit_learning_evaluation_preparation(
    state: State<'_, DesktopState>,
    request: PrepareLearningEvaluation,
) -> Result<preparation::View, String> {
    let runtime = state.startup.runtime()?;
    preparation::submit(&state.native_activity, &runtime, request)
}
#[tauri::command]
pub(crate) fn learning_evaluation_preparation_status(
    state: State<'_, DesktopState>,
    request_id: Uuid,
) -> Result<preparation::View, String> {
    preparation::status(&state.native_activity, request_id)
}
#[tauri::command]
pub(crate) fn learning_evaluation_preparation_tasks(
    state: State<'_, DesktopState>,
) -> Result<Vec<preparation::View>, String> {
    preparation::tasks(&state.native_activity)
}
#[tauri::command]
pub(crate) fn stop_learning_evaluation_preparation(
    state: State<'_, DesktopState>,
    request_id: Uuid,
) -> Result<(), String> {
    preparation::stop(&state.native_activity, request_id)
}
#[tauri::command]
pub async fn get_learning_evaluations(
    state: State<'_, DesktopState>,
    broker: State<'_, Arc<DirectChatBroker>>,
    request: ProjectRequest,
) -> Result<EvaluationCatalog, String> {
    let runtime = state.startup.runtime()?;
    let broker = Arc::clone(broker.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let _gate = GATE
            .lock()
            .map_err(|_| "Evaluation inspection unavailable")?;
        let h = handles(&runtime)?;
        let recover_legacy = match h.service.ordinary_history_mode(&h.session).map_err(error)? {
            codeswitch_orchestrator::ordinary_history::OrdinaryHistoryMode::Legacy => true,
            codeswitch_orchestrator::ordinary_history::OrdinaryHistoryMode::Activated { .. } => false,
            codeswitch_orchestrator::ordinary_history::OrdinaryHistoryMode::Frozen { .. } => return Err("Evaluation history requires upgrade recovery; the original runs remain retained.".into()),
        };
        // Archived catalog reads do not mark historical preparing/checking arms
        // interrupted, either. Only the existing legacy recovery loop mutates.
        for view in h
            .service
            .learning_evaluations(&h.session, request.project_id)
            .map_err(error)?
            .into_iter()
            .filter(|_| recover_legacy)
        {
            if view.phase == "checking" {
                let checks = CHECKS
                    .lock()
                    .map_err(|_| "Evaluation check ownership unavailable")?;
                if !checks.contains_key(&view.id) {
                    h.service
                        .mark_learning_evaluation_interrupted(&h.session, view.project_id, view.id)
                        .map_err(error)?;
                }
            } else if view.phase != "preparing" {
                // A catalogue read cannot infer that an original preparation
                // worker has stopped. Its native task owns Stop and settlement.
                reconcile(&h, &runtime, &broker, &view)?;
            }
        }
        catalog(&h, &runtime, &broker, request.project_id)
    })
    .await
    .map_err(error)?
}
#[tauri::command]
pub async fn run_learning_evaluation(
    state: State<'_, DesktopState>,
    broker: State<'_, Arc<DirectChatBroker>>,
    request: EvaluationRequest,
) -> Result<EvaluationCatalog, String> {
    let runtime = state.startup.runtime()?;
    let broker = Arc::clone(broker.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let _gate = GATE
            .lock()
            .map_err(|_| "Evaluation admission unavailable")?;
        let h = handles(&runtime)?;
        let view = exact(&h, &request)?;
        if !["prepared", "running"].contains(&view.phase.as_str()) {
            return Err("Inspect the retained evaluation. It cannot be launched again.".into());
        }
        for arm in [EvaluationArm::Baseline, EvaluationArm::Candidate] {
            let grant = h
                .service
                .evaluation_run_grant(&h.session, request.project_id, request.id, arm)
                .map_err(error)?;
            let status = broker.start_evaluation(&runtime, grant)?;
            if status.conversation.is_none() {
                return Err(status.error.unwrap_or_else(|| {
                    "Sign in to the selected provider before running this evaluation.".into()
                }));
            }
        }
        catalog(&h, &runtime, &broker, request.project_id)
    })
    .await
    .map_err(error)?
}
#[tauri::command]
pub async fn stop_learning_evaluation(
    state: State<'_, DesktopState>,
    broker: State<'_, Arc<DirectChatBroker>>,
    request: EvaluationRequest,
) -> Result<(), String> {
    let Some(runtime) = broker.evaluation_stop_before_startup(
        request.project_id,
        request.id,
        &request.expected_digest,
        || state.startup.runtime(),
    )?
    else {
        return Ok(());
    };
    let broker = Arc::clone(broker.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let h = handles(&runtime)?;
        let view = exact(&h, &request)?;
        {
            let checks = CHECKS
                .lock()
                .map_err(|_| "Evaluation check ownership unavailable")?;
            if let Some(stop) = checks.get(&request.id) {
                stop.store(true, Ordering::Release);
            }
        }
        if view.phase == "checking" {
            return Ok(());
        }
        for arm in [EvaluationArm::Baseline, EvaluationArm::Candidate] {
            let grant = h
                .service
                .evaluation_run_grant(&h.session, request.project_id, request.id, arm)
                .map_err(error)?;
            broker.stop_evaluation(&runtime, &grant)?;
        }
        Ok(())
    })
    .await
    .map_err(error)?
}
struct CheckOwner(Uuid);
impl Drop for CheckOwner {
    fn drop(&mut self) {
        if let Ok(mut checks) = CHECKS.lock() {
            checks.remove(&self.0);
        }
    }
}
#[tauri::command]
pub async fn run_learning_evaluation_checks(
    state: State<'_, DesktopState>,
    broker: State<'_, Arc<DirectChatBroker>>,
    request: EvaluationRequest,
) -> Result<EvaluationCatalog, String> {
    let runtime = state.startup.runtime()?;
    let broker = Arc::clone(broker.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let h = handles(&runtime)?;
        let view = exact(&h, &request)?;
        if view.phase != "awaitingChecks" {
            return Err("Both provider outputs must finish before running checks.".into());
        }
        let stop = Arc::new(AtomicBool::new(false));
        broker.retain_evaluation_check_control(&view, &stop)?;
        {
            let mut checks = CHECKS
                .lock()
                .map_err(|_| "Evaluation check ownership unavailable")?;
            if checks.contains_key(&request.id) {
                return Err("Evaluation checks are already running.".into());
            }
            checks.insert(request.id, Arc::clone(&stop));
        }
        let _owner = CheckOwner(request.id);
        for arm in [EvaluationArm::Baseline, EvaluationArm::Candidate] {
            if stop.load(Ordering::Acquire) {
                break;
            }
            if view.arms[if arm == EvaluationArm::Baseline { 0 } else { 1 }].phase == "checked" {
                continue;
            }
            let owner = h
                .service
                .begin_learning_evaluation_checks(
                    &h.session,
                    &h.blobs,
                    request.project_id,
                    request.id,
                    arm,
                    &h.parent.join("checks"),
                )
                .map_err(error)?;
            let mut results = Vec::new();
            let mut settled = true;
            for check in &owner.checks {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                let result =
                    crate::peer_integration::run_reviewed_check(check, &owner.root, &stop, || {
                        h.service
                            .learning_evaluation_check_preflight(&h.session, &owner, check)
                            .map_err(error)
                    });
                settled &= result.settled;
                results.push(result);
                if !settled {
                    break;
                }
            }
            h.service
                .finish_learning_evaluation_checks(&h.session, &owner, results, settled)
                .map_err(error)?;
            if !settled {
                break;
            }
        }
        catalog(&h, &runtime, &broker, request.project_id)
    })
    .await
    .map_err(error)?
}
#[tauri::command]
pub async fn promote_learning_evaluation(
    state: State<'_, DesktopState>,
    request: EvaluationRequest,
) -> Result<ActiveLearningView, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let _gate = GATE.lock().map_err(|_| "Learning selection unavailable")?;
        let h = handles(&runtime)?;
        h.service
            .promote_learning_evaluation(
                &h.session,
                request.project_id,
                request.id,
                &request.expected_digest,
            )
            .map_err(error)
    })
    .await
    .map_err(error)?
}
#[tauri::command]
pub async fn rollback_learning_evaluation(
    state: State<'_, DesktopState>,
    request: RollbackRequest,
) -> Result<ActiveLearningView, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let _gate = GATE.lock().map_err(|_| "Learning selection unavailable")?;
        let h = handles(&runtime)?;
        h.service
            .rollback_learning_evaluation(&h.session, request.project_id, request.expected_revision)
            .map_err(error)
    })
    .await
    .map_err(error)?
}

#[cfg(test)]
pub(crate) fn inspect_archive_for_test(
    runtime: &Arc<Mutex<DesktopRuntime>>,
    broker: &DirectChatBroker,
    view: &LearningEvaluationView,
) -> Result<Vec<LearningEvaluationView>, String> {
    let h = handles(runtime)?;
    reconcile(&h, runtime, broker, view)?;
    catalog(&h, runtime, broker, view.project_id).map(|catalog| catalog.evaluations)
}
