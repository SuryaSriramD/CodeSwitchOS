//! The desktop, not a renderer tab, owns continuous bounded inbox ingestion.
//! Dropping the unique owner requests stop without joining on the UI thread.
use codeswitch_orchestrator::{
    execution::CoreSession,
    service::CoordinatorService,
    team_inbox_pump::{TeamInboxPoll, TeamInboxPumpError, TeamInboxScan},
};
use serde::Serialize;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const IDLE: Duration = Duration::from_secs(2);
const ACTIVE: Duration = Duration::from_millis(100);
const STATUS_UNAVAILABLE: &str = "Shared evidence status is unavailable.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum InboxIngestionPhase {
    Idle,
    Running,
    Partial,
    Waiting,
    Retrying,
    Stopped,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum InboxIngestionError {
    StorageUnavailable,
    OwnerFenced,
    OwnerFailed,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TeamInboxSweepCoverage {
    pub pass: u64,
    pub scanned_keys: usize,
    pub eligible_teams: usize,
    pub teams_with_backlog: usize,
    pub trigger_teams_checked: usize,
    pub teams_with_trigger_backlog: usize,
    /// Historical coalesced records observed across this pass; not unresolved reviews.
    pub recorded_triggers: u64,
    pub failed_teams: usize,
    pub complete: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InboxIngestionStatus {
    pub phase: InboxIngestionPhase,
    pub last_batch: Option<TeamInboxPoll>,
    pub coverage: Option<TeamInboxSweepCoverage>,
    pub error: Option<InboxIngestionError>,
}
struct State {
    status: InboxIngestionStatus,
    started: bool,
}
struct Shared {
    state: Mutex<State>,
    stop: Mutex<bool>,
    wake: Condvar,
}
#[derive(Clone)]
pub(crate) struct InboxIngestion {
    shared: Arc<Shared>,
    activity: Arc<crate::native_activity::NativeActivity>,
}
pub(crate) struct InboxIngestionOwner {
    shared: Arc<Shared>,
}
impl Drop for InboxIngestionOwner {
    fn drop(&mut self) {
        self.shared.request_stop();
    }
}
trait Backend: Send + 'static {
    fn poll(&self, scan: &mut TeamInboxScan) -> Result<TeamInboxPoll, TeamInboxPumpError>;
}
struct CoreBackend {
    resources: Arc<crate::native_activity::resources::Resources>,
}
impl Backend for CoreBackend {
    fn poll(&self, scan: &mut TeamInboxScan) -> Result<TeamInboxPoll, TeamInboxPumpError> {
        self.resources
            .service()
            .poll_team_inboxes(self.resources.session(), scan)
    }
}
impl InboxIngestion {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::with_activity(crate::native_activity::NativeActivity::new())
    }
    pub(crate) fn with_activity(activity: Arc<crate::native_activity::NativeActivity>) -> Self {
        Self {
            activity,
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    status: InboxIngestionStatus {
                        phase: InboxIngestionPhase::Idle,
                        last_batch: None,
                        coverage: None,
                        error: None,
                    },
                    started: false,
                }),
                stop: Mutex::new(false),
                wake: Condvar::new(),
            }),
        }
    }
    pub fn status(&self) -> Result<InboxIngestionStatus, String> {
        self.shared
            .state
            .lock()
            .map(|state| state.status.clone())
            .map_err(|_| STATUS_UNAVAILABLE.into())
    }
    /// Shutdown control; it never joins a background call or changes durable evidence.
    pub fn stop(&self) {
        self.shared.request_stop();
    }
    pub fn start(
        &self,
        service: &Arc<CoordinatorService>,
        session: &Arc<CoreSession>,
        blobs: &Arc<codeswitch_storage::BlobStore>,
        application_lock: &crate::application_lock::ApplicationLockLease,
    ) -> Result<InboxIngestionOwner, String> {
        {
            let state = self.shared.state.lock().map_err(|_| STATUS_UNAVAILABLE)?;
            if state.started {
                return Err("Shared evidence already has a background owner.".into());
            }
            if self.shared.stopped() {
                return Err("Shared evidence owner has stopped.".into());
            }
        }
        let mut ticket = self
            .activity
            .admit(crate::native_activity::Family::Inbox, uuid::Uuid::new_v4())?;
        let resources = ticket.bind_original(
            service,
            session,
            blobs,
            application_lock,
            crate::native_activity::resources::Scope::Inbox,
        )?;
        self.start_owned(CoreBackend { resources }, Some(ticket))
    }
    #[cfg(test)]
    fn start_backend(&self, backend: impl Backend) -> Result<InboxIngestionOwner, String> {
        self.start_owned(backend, None)
    }
    fn start_owned(
        &self,
        backend: impl Backend,
        mut activity: Option<crate::native_activity::Ticket>,
    ) -> Result<InboxIngestionOwner, String> {
        {
            let mut state = self.shared.state.lock().map_err(|_| STATUS_UNAVAILABLE)?;
            if state.started || self.shared.stopped() {
                drop(state);
                if let Some(ticket) = activity {
                    ticket.refuse_before_effect()?;
                }
                return Err(
                    "Shared evidence already has a background owner or has stopped.".into(),
                );
            }
            if let Some(ticket) = activity.as_mut() {
                ticket.begin()?;
            }
            state.started = true;
            state.status.phase = InboxIngestionPhase::Running;
        }
        let shared = Arc::clone(&self.shared);
        let result = std::thread::Builder::new()
            .name("codeswitch-inbox-ingestion".into())
            .spawn(move || {
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| shared.run(&backend)));
                if result.is_err() {
                    shared.finish(Some(InboxIngestionError::OwnerFailed));
                }
                // The complete resources and ticket stay on this original thread.
                // Owner Drop/Stop never substitutes for this return observation.
                if let Some(ticket) = activity {
                    let _ = ticket.scope_returned();
                }
            });
        if result.is_err() {
            self.shared.finish(Some(InboxIngestionError::OwnerFailed));
        }
        Ok(InboxIngestionOwner {
            shared: Arc::clone(&self.shared),
        })
    }
}
impl Shared {
    fn stopped(&self) -> bool {
        self.stop.lock().map_or(true, |stop| *stop)
    }
    fn request_stop(&self) {
        if let Ok(mut stop) = self.stop.lock() {
            *stop = true;
        }
        self.wake.notify_all();
    }
    fn wait(&self, duration: Duration) {
        if let Ok(stop) = self.stop.lock() {
            let _ = self.wake.wait_timeout_while(stop, duration, |stop| !*stop);
        }
    }
    fn finish(&self, error: Option<InboxIngestionError>) {
        self.request_stop();
        if let Ok(mut state) = self.state.lock() {
            state.status.phase = InboxIngestionPhase::Stopped;
            if error.is_some() {
                state.status.error = error;
            }
        }
    }
    fn run(&self, backend: &impl Backend) {
        let mut scan = TeamInboxScan::default();
        while !self.stopped() {
            // No status/control/UI mutex is held during database work.
            let result = backend.poll(&mut scan);
            if self.stopped() {
                break;
            }
            let delay = match result {
                Ok(batch) => {
                    let Ok(mut state) = self.state.lock() else {
                        break;
                    };
                    let coverage = state.status.coverage.get_or_insert(TeamInboxSweepCoverage {
                        pass: batch.pass,
                        scanned_keys: 0,
                        eligible_teams: 0,
                        teams_with_backlog: 0,
                        trigger_teams_checked: 0,
                        teams_with_trigger_backlog: 0,
                        recorded_triggers: 0,
                        failed_teams: 0,
                        complete: false,
                    });
                    if coverage.pass != batch.pass {
                        *coverage = TeamInboxSweepCoverage {
                            pass: batch.pass,
                            scanned_keys: 0,
                            eligible_teams: 0,
                            teams_with_backlog: 0,
                            trigger_teams_checked: 0,
                            teams_with_trigger_backlog: 0,
                            recorded_triggers: 0,
                            failed_teams: 0,
                            complete: false,
                        };
                    }
                    coverage.scanned_keys =
                        coverage.scanned_keys.saturating_add(batch.scanned_keys);
                    coverage.eligible_teams =
                        coverage.eligible_teams.saturating_add(batch.eligible_teams);
                    coverage.teams_with_backlog = coverage.teams_with_backlog.saturating_add(
                        batch
                            .checkpoints
                            .iter()
                            .filter(|view| view.has_more)
                            .count(),
                    );
                    coverage.trigger_teams_checked = coverage
                        .trigger_teams_checked
                        .saturating_add(batch.trigger_scans.len());
                    coverage.teams_with_trigger_backlog =
                        coverage.teams_with_trigger_backlog.saturating_add(
                            batch
                                .trigger_scans
                                .iter()
                                .filter(|scan| scan.progress.has_more)
                                .count(),
                        );
                    coverage.recorded_triggers = batch
                        .trigger_scans
                        .iter()
                        .fold(coverage.recorded_triggers, |count, scan| {
                            count.saturating_add(scan.progress.trigger_count)
                        });
                    coverage.failed_teams =
                        coverage.failed_teams.saturating_add(batch.issues.len());
                    coverage.complete = batch.completed_pass;
                    let check_pending = batch.check_discovery.disposition
                        == Some(codeswitch_orchestrator::team_inbox::CheckInboxDisposition::PendingObservation);
                    let partial = batch.check_discovery.issue.is_some()
                        || check_pending
                        || coverage.failed_teams > 0
                        || coverage.teams_with_backlog > 0
                        || coverage.teams_with_trigger_backlog > 0;
                    state.status.phase = if partial {
                        InboxIngestionPhase::Partial
                    } else if batch.discovery_has_more || batch.check_discovery.has_more {
                        InboxIngestionPhase::Running
                    } else {
                        InboxIngestionPhase::Waiting
                    };
                    state.status.error = None;
                    let delay = if batch.discovery_has_more
                        || batch.check_discovery.has_more
                        || coverage_backlog(&state.status)
                    {
                        ACTIVE
                    } else {
                        IDLE
                    };
                    state.status.last_batch = Some(batch);
                    delay
                }
                Err(TeamInboxPumpError::Fenced) => {
                    self.finish(Some(InboxIngestionError::OwnerFenced));
                    return;
                }
                Err(TeamInboxPumpError::Unavailable) => {
                    if let Ok(mut state) = self.state.lock() {
                        state.status.phase = InboxIngestionPhase::Retrying;
                        state.status.error = Some(InboxIngestionError::StorageUnavailable);
                    }
                    IDLE
                }
            };
            self.wait(delay);
        }
        self.finish(None);
    }
}
fn coverage_backlog(status: &InboxIngestionStatus) -> bool {
    status.coverage.as_ref().is_some_and(|coverage| {
        coverage.teams_with_backlog > 0 || coverage.teams_with_trigger_backlog > 0
    })
}

#[cfg(test)]
#[path = "inbox_ingestion_tests.rs"]
mod tests;
