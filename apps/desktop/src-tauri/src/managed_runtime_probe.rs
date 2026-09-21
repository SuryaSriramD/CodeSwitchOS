//! One explicit probe task on an already-retained fresh workspace owner.
//! UI navigation owns neither the closure nor the native process.
use crate::{
    workspace_executor::WorkspaceOwnerPhase, DesktopRuntime, DesktopState, WorkspaceExecutor,
};
use codeswitch_orchestrator::{
    execution::CoreSession,
    managed_runtime_probe::{
        ManagedRuntimeProbeHistory, ManagedRuntimeProbePreparation,
        StartManagedRuntimeProbeRequest, StopManagedRuntimeProbeRequest,
    },
    runtime_probe::RuntimeProbeOwner,
    service::CoordinatorService,
};
use codeswitch_workspace::{VolumeCancellation, VolumeOperationOptions};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};
use tauri::State;
use uuid::Uuid;

const UNAVAILABLE:&str="This exact fresh workspace is unavailable for a managed runtime probe. Refresh its owner and installation inspection.";
const UNCERTAIN:&str="Probe ownership or persistence is incomplete. Saved evidence is historical; workspace reconciliation is required.";
const MAX_OWNERS: usize = 64;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ManagedProbePhase {
    Preparing,
    Queued,
    Running,
    Stopping,
    PersistencePending,
    Ended,
    Interrupted,
    History,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ManagedRuntimeProbeView {
    request: StartManagedRuntimeProbeRequest,
    control_revision: u64,
    phase: ManagedProbePhase,
    live: bool,
    stop_requested: bool,
    persistence_pending: bool,
    history: Option<ManagedRuntimeProbeHistory>,
    issue: Option<String>,
    execution_available: bool,
    retryable_before_intent: bool,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ManagedProbeReadRequest {
    job_id: Uuid,
}
struct Entry {
    view: ManagedRuntimeProbeView,
    stop: Arc<AtomicBool>,
    helper: Option<VolumeCancellation>,
    stops: BTreeMap<Uuid, StopManagedRuntimeProbeRequest>,
    stop_pending: bool,
    owner_pending: bool,
}
#[derive(Default)]
pub(crate) struct ManagedRuntimeProbeBroker {
    entries: Mutex<BTreeMap<Uuid, Entry>>,
    shutdown: AtomicBool,
}
struct QueuedProbe {
    broker: Arc<ManagedRuntimeProbeBroker>,
    probe_id: Uuid,
    finished: bool,
}
trait RetainedProbe {
    fn stop(&mut self) -> codeswitch_orchestrator::Result<()>;
    fn poll(&mut self) -> codeswitch_orchestrator::Result<()>;
    fn has_pending_persistence(&self) -> bool;
    fn terminal_observed(&self) -> bool;
}
impl RetainedProbe for RuntimeProbeOwner<'_, '_> {
    fn stop(&mut self) -> codeswitch_orchestrator::Result<()> {
        RuntimeProbeOwner::stop(self).map(|_| ())
    }
    fn poll(&mut self) -> codeswitch_orchestrator::Result<()> {
        RuntimeProbeOwner::poll(self).map(|_| ())
    }
    fn has_pending_persistence(&self) -> bool {
        RuntimeProbeOwner::has_pending_persistence(self)
    }
    fn terminal_observed(&self) -> bool {
        RuntimeProbeOwner::terminal_observed(self)
    }
}
impl Drop for QueuedProbe {
    fn drop(&mut self) {
        if !self.finished {
            self.broker.update(
                self.probe_id,
                ManagedProbePhase::Interrupted,
                false,
                false,
                None,
            );
        }
    }
}
fn inputs(
    runtime: &Arc<Mutex<DesktopRuntime>>,
) -> Result<(Arc<CoordinatorService>, Arc<CoreSession>), String> {
    let r = runtime.lock().map_err(|_| UNAVAILABLE)?;
    Ok((Arc::clone(&r.service), Arc::clone(&r.execution_session)))
}
impl ManagedRuntimeProbeBroker {
    pub fn start(
        self: &Arc<Self>,
        runtime: Arc<Mutex<DesktopRuntime>>,
        workspaces: &WorkspaceExecutor,
        request: StartManagedRuntimeProbeRequest,
        helper: PathBuf,
    ) -> Result<ManagedRuntimeProbeView, String> {
        if [request.command_id, request.probe_id, request.job_id]
            .iter()
            .any(Uuid::is_nil)
            || request.expected_job_revision == 0
        {
            return Err(UNAVAILABLE.into());
        }
        let (service, session) = inputs(&runtime)?;
        if self.shutdown.load(Ordering::Acquire) {
            return Err(UNAVAILABLE.into());
        }
        let retry_revision = self
            .entries
            .lock()
            .map_err(|_| UNAVAILABLE)?
            .get(&request.probe_id)
            .filter(|entry| entry.view.request == request && retryable_entry(entry))
            .map(|entry| entry.view.control_revision);
        let absent = if retry_revision.is_some() {
            service
                .managed_runtime_probe_absent(&session, &request)
                .map_err(|_| UNAVAILABLE)?
        } else {
            false
        };
        {
            let mut entries = self.entries.lock().map_err(|_| UNAVAILABLE)?;
            if let Some(entry) = entries.get_mut(&request.probe_id) {
                if entry.view.request != request {
                    return Err(UNAVAILABLE.into());
                }
                if !reopen_before_intent(entry, retry_revision, absent) {
                    return Ok(entry.view.clone());
                }
            } else {
                if entries.len() >= MAX_OWNERS
                    || entries
                        .values()
                        .any(|e| e.view.request.job_id == request.job_id)
                {
                    return Err(UNAVAILABLE.into());
                }
                entries.insert(
                    request.probe_id,
                    Entry {
                        view: ManagedRuntimeProbeView {
                            request: request.clone(),
                            control_revision: 1,
                            phase: ManagedProbePhase::Preparing,
                            live: true,
                            stop_requested: false,
                            persistence_pending: false,
                            history: None,
                            issue: None,
                            execution_available: false,
                            retryable_before_intent: false,
                        },
                        stop: Arc::new(AtomicBool::new(false)),
                        helper: None,
                        stops: BTreeMap::new(),
                        stop_pending: false,
                        owner_pending: false,
                    },
                );
            }
        }
        let mut ticket = QueuedProbe {
            broker: Arc::clone(self),
            probe_id: request.probe_id,
            finished: false,
        };
        // Historical lookup precedes owner availability: a lost reply/restart is
        // readable even though the old live workspace cannot be reconstructed.
        if let Some(saved) = service
            .managed_runtime_probe_history(&session, request.job_id)
            .map_err(|_| UNAVAILABLE)?
        {
            if saved.request != request {
                return Err(UNAVAILABLE.into());
            }
            self.update(
                request.probe_id,
                ManagedProbePhase::History,
                false,
                false,
                Some(saved),
            );
            ticket.finished = true;
            return self.view(request.probe_id);
        }
        if !workspaces.status()?.iter().any(|v| {
            v.job.job_id == request.job_id
                && v.job.revision == request.expected_job_revision
                && v.live
                && !v.cancellation_requested
                && v.phase == WorkspaceOwnerPhase::Ready
        }) {
            return Err(UNAVAILABLE.into());
        }
        let prepared = service
            .prepare_managed_runtime_probe(&session, &request, &helper, env!("CARGO_PKG_VERSION"))
            .map_err(|_| UNAVAILABLE)?;
        let plan = match prepared {
            ManagedRuntimeProbePreparation::Existing(saved) => {
                self.update(
                    request.probe_id,
                    ManagedProbePhase::History,
                    false,
                    false,
                    Some(*saved),
                );
                ticket.finished = true;
                return self.view(request.probe_id);
            }
            ManagedRuntimeProbePreparation::Start(plan) => plan,
        };
        self.persist_stop(&service, &session, request.probe_id);
        let history = service
            .managed_runtime_probe_history(&session, request.job_id)
            .map_err(|_| UNCERTAIN)?;
        self.update(
            request.probe_id,
            ManagedProbePhase::Queued,
            true,
            false,
            history,
        );
        let id = request.probe_id;
        let job = request.job_id;
        let stop = self
            .entries
            .lock()
            .map_err(|_| UNAVAILABLE)?
            .get(&id)
            .ok_or(UNAVAILABLE)?
            .stop
            .clone();
        workspaces.submit_controlled(
            &job.to_string(),
            Box::new(move |workspace, turn, helper_cancel| {
                let mut ticket = ticket;
                if let Ok(mut entries) = ticket.broker.entries.lock() {
                    if let Some(entry) = entries.get_mut(&id) {
                        entry.helper = Some(helper_cancel.clone());
                        if entry.stop.load(Ordering::Acquire) {
                            helper_cancel.cancel();
                        }
                    }
                }
                if stop.load(Ordering::Acquire) || turn.load(Ordering::Acquire) {
                    return Err(codeswitch_orchestrator::Error::Permission(UNCERTAIN.into()));
                }
                let options = VolumeOperationOptions {
                    timeout: Duration::from_secs(10),
                    max_output_bytes: 64 * 1024,
                    cancellation: helper_cancel,
                };
                let preparation = plan.prepare(&service, &session, workspace, options)?;
                let Some(mut owner) = preparation.owner else {
                    return Err(codeswitch_orchestrator::Error::Permission(UNCERTAIN.into()));
                };
                let started = owner.start().is_ok();
                let (phase, pending) = ticket.broker.drive(
                    &service, &session, &mut owner, id, job, &stop, &turn, started,
                );
                // Drop the actual native owner before publishing its absence.
                // Its cleanup still makes no descendant-quiescence claim.
                drop(owner);
                ticket.broker.update(id, phase, false, pending, None);
                ticket.finished = true;
                // Native startup is not an observational lifecycle operation. Even
                // completed typed facts leave the workspace's mutation fence active.
                Err(codeswitch_orchestrator::Error::Permission(
                    "Managed runtime probe ended; workspace reconciliation remains required."
                        .into(),
                ))
            }),
        )?;
        self.view(id)
    }
    #[allow(clippy::too_many_arguments)]
    fn drive(
        &self,
        service: &CoordinatorService,
        session: &CoreSession,
        owner: &mut impl RetainedProbe,
        id: Uuid,
        job: Uuid,
        stop: &AtomicBool,
        turn: &AtomicBool,
        started: bool,
    ) -> (ManagedProbePhase, bool) {
        loop {
            self.persist_stop(service, session, id);
            let stopping = stop.load(Ordering::Acquire)
                || turn.load(Ordering::Acquire)
                || self.shutdown.load(Ordering::Acquire);
            let result = if stopping || !started {
                owner.stop().map(|_| ())
            } else {
                Ok(())
            };
            let result = if started {
                result.and_then(|_| owner.poll().map(|_| ()))
            } else {
                result
            };
            let pending = result.is_err() || owner.has_pending_persistence();
            let history = service
                .managed_runtime_probe_history(session, job)
                .ok()
                .flatten();
            self.update(
                id,
                if pending {
                    ManagedProbePhase::PersistencePending
                } else if stopping {
                    ManagedProbePhase::Stopping
                } else {
                    ManagedProbePhase::Running
                },
                true,
                pending,
                history,
            );
            if matches!(
                service.managed_runtime_probe_owner_current(session),
                Ok(false)
            ) || self.shutdown.load(Ordering::Acquire)
            {
                let _ = owner.stop();
                return (
                    ManagedProbePhase::Interrupted,
                    owner.has_pending_persistence(),
                );
            }
            if (!started || owner.terminal_observed()) && !pending {
                return (ManagedProbePhase::Ended, false);
            }
            thread::sleep(Duration::from_millis(25));
        }
    }
    pub fn get(
        &self,
        runtime: Arc<Mutex<DesktopRuntime>>,
        job: Uuid,
    ) -> Result<Option<ManagedRuntimeProbeView>, String> {
        if job.is_nil() {
            return Err(UNAVAILABLE.into());
        }
        let (service, session) = inputs(&runtime)?;
        let history = service
            .managed_runtime_probe_history(&session, job)
            .map_err(|_| UNAVAILABLE)?;
        let candidate = self
            .entries
            .lock()
            .map_err(|_| UNAVAILABLE)?
            .values()
            .find(|entry| entry.view.request.job_id == job && retryable_entry(entry))
            .map(|entry| (entry.view.request.clone(), entry.view.control_revision));
        let absent = if history.is_none() {
            if let Some((request, _)) = &candidate {
                service
                    .managed_runtime_probe_absent(&session, request)
                    .map_err(|_| UNAVAILABLE)?
            } else {
                false
            }
        } else {
            false
        };
        let entries = self.entries.lock().map_err(|_| UNAVAILABLE)?;
        if let Some(entry) = entries.values().find(|e| e.view.request.job_id == job) {
            let mut view = entry.view.clone();
            if let Some(saved) = history {
                merge_history(&mut view, saved)?;
            }
            view.retryable_before_intent = absent
                && retryable_entry(entry)
                && candidate.as_ref().is_some_and(|(request, revision)| {
                    request == &view.request && *revision == entry.view.control_revision
                });
            return Ok(Some(view));
        }
        Ok(history.map(|history| ManagedRuntimeProbeView {
            request: history.request.clone(),
            control_revision: 0,
            phase: ManagedProbePhase::History,
            live: false,
            stop_requested: history.stop_requested,
            persistence_pending: false,
            history: Some(history),
            issue: Some(UNCERTAIN.into()),
            execution_available: false,
            retryable_before_intent: false,
        }))
    }
    pub fn stop(
        &self,
        runtime: Arc<Mutex<DesktopRuntime>>,
        request: StopManagedRuntimeProbeRequest,
    ) -> Result<ManagedRuntimeProbeView, String> {
        if [request.command_id, request.job_id, request.probe_id]
            .iter()
            .any(Uuid::is_nil)
        {
            return Err(UNAVAILABLE.into());
        }
        {
            let mut entries = self.entries.lock().map_err(|_| UNAVAILABLE)?;
            if let Some(entry) = entries.get_mut(&request.probe_id) {
                if entry.view.request.job_id != request.job_id
                    || entry.view.request.command_id == request.command_id
                    || entry
                        .stops
                        .get(&request.command_id)
                        .is_some_and(|r| r != &request)
                    || (!entry.stops.contains_key(&request.command_id) && entry.stops.len() >= 16)
                {
                    return Err(UNAVAILABLE.into());
                }
                if !entry.view.live && !entry.stop_pending {
                    return Ok(entry.view.clone());
                }
                entry.stops.insert(request.command_id, request.clone());
                entry.stop_pending = true;
                entry.stop.store(true, Ordering::Release);
                if let Some(helper) = &entry.helper {
                    helper.cancel();
                }
                entry.view.stop_requested = true;
                entry.view.control_revision = entry.view.control_revision.saturating_add(1);
                if entry.view.live {
                    entry.view.phase = ManagedProbePhase::Stopping;
                }
            } else {
                return Err(UNAVAILABLE.into());
            }
        }
        let (service, session) = inputs(&runtime)?;
        match service.stop_managed_runtime_probe(&session, &request) {
            Ok(history) => {
                if let Ok(mut entries) = self.entries.lock() {
                    if let Some(entry) = entries.get_mut(&request.probe_id) {
                        if merge_history(&mut entry.view, history).is_err() {
                            return Err(UNAVAILABLE.into());
                        }
                        entry.stop_pending = false;
                        entry.view.persistence_pending = entry.owner_pending;
                    }
                }
            }
            Err(_) => {
                if let Ok(mut entries) = self.entries.lock() {
                    if let Some(entry) = entries.get_mut(&request.probe_id) {
                        entry.view.persistence_pending = true;
                        entry.view.issue = Some(UNCERTAIN.into());
                        return Ok(entry.view.clone());
                    }
                }
                return Err(UNAVAILABLE.into());
            }
        }
        self.get(runtime, request.job_id)?
            .ok_or_else(|| UNAVAILABLE.into())
    }
    fn view(&self, id: Uuid) -> Result<ManagedRuntimeProbeView, String> {
        self.entries
            .lock()
            .map_err(|_| UNAVAILABLE)?
            .get(&id)
            .map(|e| e.view.clone())
            .ok_or_else(|| UNAVAILABLE.into())
    }
    fn update(
        &self,
        id: Uuid,
        phase: ManagedProbePhase,
        live: bool,
        pending: bool,
        history: Option<ManagedRuntimeProbeHistory>,
    ) {
        if let Ok(mut entries) = self.entries.lock() {
            if let Some(entry) = entries.get_mut(&id) {
                entry.view.phase = phase;
                entry.view.live = live;
                entry.owner_pending = pending;
                entry.view.persistence_pending = pending || entry.stop_pending;
                entry.view.control_revision = entry.view.control_revision.saturating_add(1);
                if let Some(history) = history {
                    // A delayed read cannot erase a newer Stop or observation receipt.
                    let _ = merge_history(&mut entry.view, history);
                }
                if live
                    && entry.view.stop_requested
                    && matches!(
                        entry.view.phase,
                        ManagedProbePhase::Queued | ManagedProbePhase::Running
                    )
                {
                    entry.view.phase = ManagedProbePhase::Stopping;
                }
                entry.view.issue = (!live || pending).then(|| UNCERTAIN.into());
                if !live {
                    entry.helper = None;
                }
            }
        }
    }
    fn persist_stop(&self, service: &CoordinatorService, session: &CoreSession, id: Uuid) {
        let request = self.entries.lock().ok().and_then(|entries| {
            entries.get(&id).and_then(|e| {
                e.stop_pending
                    .then(|| e.stops.values().next().cloned())
                    .flatten()
            })
        });
        if let Some(request) = request {
            if let Ok(history) = service.stop_managed_runtime_probe(session, &request) {
                if let Ok(mut entries) = self.entries.lock() {
                    if let Some(entry) = entries.get_mut(&id) {
                        if merge_history(&mut entry.view, history).is_ok() {
                            entry.stop_pending = false;
                            entry.view.persistence_pending = entry.owner_pending;
                        }
                    }
                }
            }
        }
    }
    pub fn shutdown(&self) {
        self.shutdown.store(true, Ordering::Release);
        if let Ok(entries) = self.entries.lock() {
            for entry in entries.values() {
                entry.stop.store(true, Ordering::Release);
                if let Some(helper) = &entry.helper {
                    helper.cancel();
                }
            }
        }
    }
}

fn retryable_entry(entry: &Entry) -> bool {
    !entry.view.live
        && entry.view.phase == ManagedProbePhase::Interrupted
        && entry.view.history.is_none()
        && !entry.view.persistence_pending
        && !entry.view.stop_requested
        && !entry.stop.load(Ordering::Acquire)
        && entry.stops.is_empty()
        && !entry.stop_pending
        && !entry.owner_pending
        && entry.helper.is_none()
}
fn reopen_before_intent(entry: &mut Entry, revision: Option<u64>, absent: bool) -> bool {
    if !absent || revision != Some(entry.view.control_revision) || !retryable_entry(entry) {
        return false;
    }
    entry.view.control_revision = entry.view.control_revision.saturating_add(1);
    entry.view.phase = ManagedProbePhase::Preparing;
    entry.view.live = true;
    entry.view.retryable_before_intent = false;
    entry.view.issue = None;
    true
}

/// Authorization and observation are separate durable receipts. Merge each
/// monotonically only within the exact original immutable identity; a delayed
/// read may carry a newer observation alongside an older Stop snapshot.
fn merge_history(
    view: &mut ManagedRuntimeProbeView,
    mut saved: ManagedRuntimeProbeHistory,
) -> Result<(), String> {
    if saved.request != view.request {
        return Err(UNAVAILABLE.into());
    }
    if let Some(current) = &view.history {
        if saved.binding != current.binding
            || saved.originating_core != current.originating_core
            || saved.originating_generation != current.originating_generation
            || saved.execution_available != current.execution_available
            || saved.history_only != current.history_only
        {
            return Err(UNAVAILABLE.into());
        }
        if saved.authorization_revision == current.authorization_revision
            && (saved.stop_requested != current.stop_requested
                || saved.stop_command_id != current.stop_command_id)
        {
            return Err(UNAVAILABLE.into());
        }
        if saved.authorization_revision < current.authorization_revision {
            saved.authorization_revision = current.authorization_revision;
            saved.stop_requested = current.stop_requested;
            saved.stop_command_id = current.stop_command_id;
        }
        match (&current.record, &saved.record) {
            (Some(old), Some(new)) if old.revision == new.revision => {
                if serde_json::to_value(old).map_err(|_| UNAVAILABLE)?
                    != serde_json::to_value(new).map_err(|_| UNAVAILABLE)?
                {
                    return Err(UNAVAILABLE.into());
                }
            }
            (Some(old), Some(new)) if old.revision > new.revision => {
                saved.record = current.record.clone()
            }
            (Some(_), None) => saved.record = current.record.clone(),
            _ => {}
        }
    }
    view.stop_requested |= saved.stop_requested;
    view.history = Some(saved);
    Ok(())
}

pub(crate) fn packaged_helper(executable: &Path, is_dev: bool) -> Result<PathBuf, String> {
    use std::os::unix::fs::PermissionsExt;
    let executable = executable.canonicalize().map_err(|_| UNAVAILABLE)?;
    let directory = executable.parent().ok_or(UNAVAILABLE)?;
    let bundled = directory.file_name().is_some_and(|n| n == "MacOS")
        && directory
            .parent()
            .is_some_and(|p| p.file_name().is_some_and(|n| n == "Contents"))
        && directory
            .parent()
            .and_then(Path::parent)
            .is_some_and(|p| p.extension().is_some_and(|e| e == "app"));
    if !bundled && !is_dev {
        return Err(UNAVAILABLE.into());
    }
    let helper = directory.join("codeswitch-runner-sidecar");
    let meta = std::fs::symlink_metadata(&helper).map_err(|_| UNAVAILABLE)?;
    if !meta.is_file() || meta.file_type().is_symlink() || meta.permissions().mode() & 0o111 == 0 {
        return Err(UNAVAILABLE.into());
    }
    let canonical = helper.canonicalize().map_err(|_| UNAVAILABLE)?;
    if canonical != helper {
        return Err(UNAVAILABLE.into());
    }
    Ok(canonical)
}
#[tauri::command]
pub(crate) async fn start_managed_runtime_probe(
    state: State<'_, DesktopState>,
    request: StartManagedRuntimeProbeRequest,
) -> Result<ManagedRuntimeProbeView, String> {
    let runtime = state.startup.runtime()?;
    let broker = Arc::clone(&state.managed_probes);
    let workspaces = Arc::clone(&state.workspaces);
    tauri::async_runtime::spawn_blocking(move || {
        if let Some(view) = broker.get(Arc::clone(&runtime), request.job_id)? {
            if view.request != request {
                return Err(UNAVAILABLE.into());
            }
            if !view.retryable_before_intent {
                return Ok(view);
            }
        }
        let helper = packaged_helper(
            &std::env::current_exe().map_err(|_| UNAVAILABLE)?,
            tauri::is_dev(),
        )?;
        broker.start(runtime, &workspaces, request, helper)
    })
    .await
    .map_err(|_| UNCERTAIN.to_string())?
}
#[tauri::command]
pub(crate) async fn get_managed_runtime_probe(
    state: State<'_, DesktopState>,
    request: ManagedProbeReadRequest,
) -> Result<Option<ManagedRuntimeProbeView>, String> {
    let runtime = state.startup.runtime()?;
    let broker = Arc::clone(&state.managed_probes);
    tauri::async_runtime::spawn_blocking(move || broker.get(runtime, request.job_id))
        .await
        .map_err(|_| UNCERTAIN.to_string())?
}
#[tauri::command]
pub(crate) async fn stop_managed_runtime_probe(
    state: State<'_, DesktopState>,
    request: StopManagedRuntimeProbeRequest,
) -> Result<ManagedRuntimeProbeView, String> {
    let runtime = state.startup.runtime()?;
    let broker = Arc::clone(&state.managed_probes);
    tauri::async_runtime::spawn_blocking(move || broker.stop(runtime, request))
        .await
        .map_err(|_| UNCERTAIN.to_string())?
}

#[cfg(test)]
#[path = "managed_runtime_probe_tests.rs"]
mod tests;
