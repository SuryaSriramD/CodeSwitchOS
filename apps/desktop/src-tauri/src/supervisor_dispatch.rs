//! Explicit User supervisor requests; original service/session/app-lock ownership.
//! No qualification enrollment endpoint or history-to-owner reconstruction.
use crate::{DesktopRuntime, DesktopState};
use codeswitch_orchestrator::{
    qualification::QualifiedSupervisorRegistration,
    supervisor_request::PrepareSupervisorRequest,
    supervisor_turn_desktop::{
        SupervisorConfirmationInput, SupervisorTurnRegistry, SupervisorTurnView,
    },
};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, Weak,
    },
};
use tauri::State;
const LIMIT: usize = 64;
const INVALID_REQUEST: &str =
    "A bounded stable supervisor request with valid identifiers is required.";
const UNAVAILABLE:&str="Supervisor execution is unavailable until the exact read-only runtime has complete native qualification.";
const RETAINED:&str="The original supervisor request is retained. Execution or process completion does not establish reconciliation.";
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum RequestPhase {
    EligibilityBlocked,
    Queued,
    Preparing,
    Retained,
    ReconciliationRequired,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SupervisorDispatchView {
    pub request_id: uuid::Uuid,
    pub request: PrepareSupervisorRequest,
    pub phase: RequestPhase,
    pub stop_requested: bool,
    pub live: bool,
    pub error: Option<String>,
}
struct Entry {
    view: SupervisorDispatchView,
    stop: Arc<AtomicBool>,
}
#[derive(Default)]
struct StateInner {
    registrations: BTreeMap<uuid::Uuid, QualifiedSupervisorRegistration>,
    requests: BTreeMap<String, Entry>,
}
pub(crate) struct SupervisorDispatch {
    inner: Mutex<StateInner>,
    pub(crate) turns: Arc<SupervisorTurnRegistry>,
    shutdown: Arc<AtomicBool>,
    activity: Arc<crate::native_activity::NativeActivity>,
}
#[cfg(test)]
impl Default for SupervisorDispatch {
    fn default() -> Self {
        Self::with_activity(crate::native_activity::NativeActivity::new())
    }
}
struct Ticket {
    broker: Weak<SupervisorDispatch>,
    command: String,
}
impl Drop for Ticket {
    fn drop(&mut self) {
        self.update(
            RequestPhase::ReconciliationRequired,
            false,
            Some(RETAINED.into()),
        );
    }
}
impl Ticket {
    fn update(&self, phase: RequestPhase, live: bool, error: Option<String>) {
        if let Some(broker) = self.broker.upgrade() {
            broker.update(&self.command, phase, live, error);
        }
    }
}
pub(crate) enum Preparation {
    Existing(SupervisorDispatchView),
    Original(Original),
}
pub(crate) struct Original {
    request: PrepareSupervisorRequest,
    resources: Arc<crate::native_activity::resources::Resources>,
    activity: crate::native_activity::Ticket,
}
impl SupervisorDispatch {
    fn original(
        &self,
        runtime: &Arc<Mutex<DesktopRuntime>>,
        request: PrepareSupervisorRequest,
    ) -> Result<Preparation, String> {
        request.validate_shape().map_err(|_| INVALID_REQUEST)?;
        {
            let state = self.inner.lock().map_err(|_| RETAINED)?;
            if let Some(prior) = state.requests.get(&request.command_id) {
                return if same(&prior.view.request, &request) {
                    Ok(Preparation::Existing(prior.view.clone()))
                } else {
                    Err(RETAINED.into())
                };
            }
        }
        let mut activity = self.activity.admit(
            crate::native_activity::Family::Supervisor,
            uuid::Uuid::new_v4(),
        )?;
        let resources = activity.bind_runtime(
            runtime,
            crate::native_activity::resources::Scope::supervisor(&request)?,
        )?;
        activity.begin()?;
        Ok(Preparation::Original(Original {
            request,
            resources,
            activity,
        }))
    }
    pub(crate) fn with_activity(activity: Arc<crate::native_activity::NativeActivity>) -> Self {
        Self {
            inner: Mutex::new(StateInner::default()),
            turns: Arc::new(SupervisorTurnRegistry::default()),
            shutdown: Arc::new(AtomicBool::new(false)),
            activity,
        }
    }
    // Genuine qualification enrollment/installation is a separate trusted path.
    // No IPC endpoint can manufacture this sealed token. Empty on every restart.
    // Never-owned blocked receipts remain history and do not prevent later
    // genuine installation. Their IDs still return that same blocked history;
    // a new explicit request is required to prepare under the new registration.
    #[allow(dead_code)]
    pub(crate) fn register_qualified(
        &self,
        registration: QualifiedSupervisorRegistration,
    ) -> Result<(), String> {
        let mut state = self.inner.lock().map_err(|_| RETAINED)?;
        let project = registration.project_id();
        if state.registrations.len() >= LIMIT
            || state.registrations.contains_key(&project)
            || has_owned_project_request(&state, project)
        {
            return Err(RETAINED.into());
        }
        state.registrations.insert(project, registration);
        Ok(())
    }
    pub(crate) fn views(&self) -> Result<Vec<SupervisorDispatchView>, String> {
        Ok(self
            .inner
            .lock()
            .map_err(|_| RETAINED)?
            .requests
            .values()
            .map(|e| e.view.clone())
            .collect())
    }
    pub(crate) fn stop(&self, command: &str) -> Result<SupervisorDispatchView, String> {
        let mut state = self.inner.lock().map_err(|_| RETAINED)?;
        let entry = state.requests.get_mut(command).ok_or(RETAINED)?;
        // Same token before scheduling, setup, confirmation and actual writes.
        entry.stop.store(true, Ordering::Release);
        entry.view.stop_requested = true;
        // This entry never registered a run or obtained a process owner. Keep
        // its original blocked history; Stop must not invent a recovery fence.
        if entry.view.phase != RequestPhase::EligibilityBlocked {
            entry.view.phase = RequestPhase::ReconciliationRequired;
        }
        Ok(entry.view.clone())
    }
    pub(crate) fn shutdown(&self) {
        self.shutdown.store(true, Ordering::Release);
        self.turns.shutdown();
        if let Ok(state) = self.inner.lock() {
            for entry in state.requests.values() {
                entry.stop.store(true, Ordering::Release);
            }
        }
    }
    #[cfg(test)]
    pub(crate) fn prepare(
        self: &Arc<Self>,
        runtime: Arc<Mutex<DesktopRuntime>>,
        request: PrepareSupervisorRequest,
    ) -> Result<SupervisorDispatchView, String> {
        match self.original(&runtime, request)? {
            Preparation::Existing(view) => Ok(view),
            Preparation::Original(original) => self.prepare_owned(original),
        }
    }
    fn prepare_owned(
        self: &Arc<Self>,
        original: Original,
    ) -> Result<SupervisorDispatchView, String> {
        let Original {
            request,
            resources,
            activity,
        } = original;
        let service = Arc::clone(resources.service());
        let session = Arc::clone(resources.session());
        let registration = {
            let state = self.inner.lock().map_err(|_| RETAINED)?;
            if let Some(prior) = state.requests.get(&request.command_id) {
                activity.scope_returned()?;
                return if same(&prior.view.request, &request) {
                    Ok(prior.view.clone())
                } else {
                    Err("The request ID already identifies another supervisor request.".into())
                };
            }
            state
                .registrations
                .get(&request.selection.expected_project_id)
                .cloned()
        };
        // Expensive exact qualification reads are outside the short broker lock.
        let eligible = registration.as_ref().is_some_and(|r| {
            service
                .qualification()
                .validate_supervisor_registration(&session, r)
                .is_ok()
        });
        let stop = Arc::new(AtomicBool::new(false));
        let view = {
            let mut state = self.inner.lock().map_err(|_| RETAINED)?;
            if let Some(prior) = state.requests.get(&request.command_id) {
                activity.scope_returned()?;
                return if same(&prior.view.request, &request) {
                    Ok(prior.view.clone())
                } else {
                    Err(RETAINED.into())
                };
            }
            if self.shutdown.load(Ordering::Acquire)
                || state.requests.len() >= LIMIT
                || state.requests.values().any(|e| {
                    e.view.request.selection.expected_team_id == request.selection.expected_team_id
                        && e.view.phase != RequestPhase::EligibilityBlocked
                })
            {
                return Err(RETAINED.into());
            }
            let view = SupervisorDispatchView {
                request_id: request.request_id().map_err(|_| RETAINED)?,
                request: request.clone(),
                phase: if eligible {
                    RequestPhase::Queued
                } else {
                    RequestPhase::EligibilityBlocked
                },
                stop_requested: false,
                live: eligible,
                error: (!eligible).then(|| UNAVAILABLE.into()),
            };
            state.requests.insert(
                request.command_id.clone(),
                Entry {
                    view: view.clone(),
                    stop: Arc::clone(&stop),
                },
            );
            view
        };
        if !eligible {
            activity.scope_returned()?;
            return Ok(view);
        }
        let admission =
            activity.supervisor_task(&resources, &request, &self.turns, &stop, &self.shutdown)?;
        let ticket = Ticket {
            broker: Arc::downgrade(self),
            command: request.command_id.clone(),
        };
        // The same-ledger slot owns the actual blocking-task handle before a
        // one-use channel enables native preparation. A lost broker/reply cannot
        // drop the task's original service, controls, registry, or native turn.
        admission.spawn(move |run| {
            ticket.update(RequestPhase::Preparing, true, None);
            let result = (|| {
                let registration = registration.expect("eligible sealed registration");
                let prepared = run
                    .resources
                    .service()
                    .prepare_supervisor_request(
                        run.resources.session(),
                        &run.request,
                        &registration,
                        &run.stop,
                    )
                    .map_err(|_| RETAINED.to_string())?;
                ticket.update(RequestPhase::Retained, true, None);
                run.resources
                    .service()
                    .drive_supervisor_request(
                        run.resources.session(),
                        prepared,
                        registration,
                        Arc::clone(&run.stop),
                        &run.shutdown,
                        &run.turns,
                    )
                    .map_err(|_| RETAINED.to_string())
            })();
            if result.is_err() {
                ticket.update(
                    RequestPhase::ReconciliationRequired,
                    false,
                    Some(RETAINED.into()),
                );
            }
            drop(ticket);
            result
        })?;
        Ok(view)
    }
    fn update(&self, command: &str, phase: RequestPhase, live: bool, error: Option<String>) {
        if let Ok(mut state) = self.inner.lock() {
            if let Some(e) = state.requests.get_mut(command) {
                e.view.phase = if e.stop.load(Ordering::Acquire) {
                    RequestPhase::ReconciliationRequired
                } else {
                    phase
                };
                e.view.live = live;
                e.view.error = error;
                e.view.stop_requested = e.stop.load(Ordering::Acquire);
            }
        }
    }
}
fn has_owned_project_request(state: &StateInner, project: uuid::Uuid) -> bool {
    state.requests.values().any(|entry| {
        entry.view.request.selection.expected_project_id == project
            && (entry.view.phase != RequestPhase::EligibilityBlocked || entry.view.live)
    })
}
fn same(a: &PrepareSupervisorRequest, b: &PrepareSupervisorRequest) -> bool {
    serde_json::to_value(a).ok() == serde_json::to_value(b).ok()
}
#[tauri::command]
pub(crate) async fn prepare_supervisor_turn(
    state: State<'_, DesktopState>,
    request: PrepareSupervisorRequest,
) -> Result<SupervisorDispatchView, String> {
    request.validate_shape().map_err(|_| INVALID_REQUEST)?;
    let runtime = state.startup.runtime()?;
    let broker = Arc::clone(&state.supervisor_dispatch);
    let original = match broker.original(&runtime, request)? {
        Preparation::Existing(view) => return Ok(view),
        Preparation::Original(original) => original,
    };
    tauri::async_runtime::spawn_blocking(move || broker.prepare_owned(original))
        .await
        .map_err(|_| "Supervisor preparation reply is uncertain; inspect the original request.")?
}
#[tauri::command]
pub(crate) fn get_supervisor_requests(
    state: State<'_, DesktopState>,
) -> Result<Vec<SupervisorDispatchView>, String> {
    state.supervisor_dispatch.views()
}
#[tauri::command]
pub(crate) fn get_supervisor_turns(
    state: State<'_, DesktopState>,
) -> Result<Vec<SupervisorTurnView>, String> {
    state
        .supervisor_dispatch
        .turns
        .views()
        .map_err(|_| RETAINED.into())
}
#[tauri::command]
pub(crate) fn confirm_supervisor_turn(
    state: State<'_, DesktopState>,
    request: SupervisorConfirmationInput,
) -> Result<SupervisorTurnView, String> {
    state
        .supervisor_dispatch
        .turns
        .confirm(request)
        .map_err(|_| "Supervisor confirmation is stale or unavailable.".into())
}
#[tauri::command]
pub(crate) fn stop_supervisor_request(
    state: State<'_, DesktopState>,
    command_id: String,
) -> Result<SupervisorDispatchView, String> {
    state.supervisor_dispatch.stop(&command_id)
}
#[cfg(test)]
#[path = "supervisor_dispatch_tests.rs"]
mod tests;
