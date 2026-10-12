//! Exclusive cold maintenance or normal initialization, with status independent of IO.
use serde::Serialize;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[path = "admission_startup.rs"]
mod admission;
#[path = "provider_connections_startup.rs"]
mod provider_connections;
#[cfg(test)]
pub(crate) use admission::initialize_fixture as initialize_admission_fixture;
#[path = "release_cohort_startup.rs"]
mod release_cohort;

const STATE_UNAVAILABLE: &str = "Application state is unavailable; reopen the app to recover";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StartupStatus {
    pub phase: StartupPhase,
    pub attempt: u64,
    pub error: Option<String>,
    pub maintenance_id: Option<Uuid>,
    pub maintenance_busy: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<StartupProgress>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub admission: Option<admission::Observation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_connections: Option<provider_connections::Observation>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StartupProgress {
    pub attempt_id: Uuid,
    pub stage: StartupStage,
    pub can_cancel: bool,
    pub cancellation_requested: bool,
    pub recovery_package: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum StartupStage {
    Unlocking,
    Inspecting,
    BackingUp,
    VerifyingBackup,
    OpeningStore,
    Migrating,
    Recovering,
}

/// One startup attempt's native control. Cancellation never replaces the
/// worker, releases its store lock, or authorizes another initializer.
#[derive(Clone)]
pub(crate) struct StartupControl {
    progress: Arc<Mutex<StartupProgress>>,
    stop: codeswitch_storage::BackupStop,
    release_cohort: Arc<Mutex<release_cohort::Observation>>,
    admission: Arc<Mutex<admission::Observation>>,
    provider_connections: Arc<Mutex<provider_connections::Observation>>,
    worker: Option<crate::native_activity::startup_worker::Link>,
}

impl StartupControl {
    pub(crate) fn original_id(&self) -> Result<Uuid, String> {
        Ok(self
            .progress
            .lock()
            .map_err(|_| STATE_UNAVAILABLE)?
            .attempt_id)
    }
    pub(crate) fn same_original(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.progress, &other.progress)
    }
    /// Called only with the actual startup publication, before recovery/inbox
    /// receive these owners. No path, status or historical receipt is accepted.
    pub(crate) fn retain_published(
        &self,
        service: &Arc<codeswitch_orchestrator::service::CoordinatorService>,
        session: &Arc<codeswitch_orchestrator::execution::CoreSession>,
        blobs: &Arc<codeswitch_storage::BlobStore>,
        locks: &crate::application_lock::ApplicationLockLease,
    ) -> Result<(), String> {
        self.worker
            .as_ref()
            .ok_or(STATE_UNAVAILABLE)?
            .publish_original(self, service, session, blobs, locks)
    }

    fn new() -> Self {
        Self {
            progress: Arc::new(Mutex::new(StartupProgress {
                attempt_id: Uuid::new_v4(),
                stage: StartupStage::Unlocking,
                can_cancel: true,
                cancellation_requested: false,
                recovery_package: None,
            })),
            stop: codeswitch_storage::BackupStop::new(),
            release_cohort: Arc::new(Mutex::new(release_cohort::Observation::default())),
            admission: Arc::new(Mutex::new(admission::Observation::default())),
            provider_connections: Arc::new(
                Mutex::new(provider_connections::Observation::default()),
            ),
            worker: None,
        }
    }

    pub fn stop_token(&self) -> codeswitch_storage::BackupStop {
        self.stop.clone()
    }

    /// This lock orders Stop against the irreversible opening/migration
    /// boundary. A successful cancellation can never be followed by that step.
    pub fn stage(&self, stage: StartupStage) -> Result<(), String> {
        let mut progress = self.progress.lock().map_err(|_| STATE_UNAVAILABLE)?;
        if self.stop.is_cancelled() {
            return Err("Startup was cancelled before opening or migrating the store. Any recovery backup already written has been retained.".into());
        }
        progress.stage = stage;
        if matches!(
            stage,
            StartupStage::OpeningStore | StartupStage::Migrating | StartupStage::Recovering
        ) {
            progress.can_cancel = false;
        }
        Ok(())
    }

    pub fn recovery_package(&self, path: &std::path::Path) -> Result<(), String> {
        self.progress
            .lock()
            .map_err(|_| STATE_UNAVAILABLE)?
            .recovery_package = Some(path.to_string_lossy().into_owned());
        Ok(())
    }

    fn cancel(&self) -> Result<(), String> {
        let mut progress = self.progress.lock().map_err(|_| STATE_UNAVAILABLE)?;
        if !progress.can_cancel {
            return Err(
                "Store opening or migration has begun. Wait for this startup attempt to finish."
                    .into(),
            );
        }
        self.stop.cancel();
        progress.cancellation_requested = true;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum StartupPhase {
    Choice,
    Maintenance,
    Starting,
    Ready,
    Failed,
}

enum Phase<T> {
    Idle,
    Maintenance { id: Uuid, operation: Option<Uuid> },
    Starting,
    Ready(Arc<Mutex<T>>),
    Failed(String),
}

struct Inner<T> {
    attempt: u64,
    phase: Phase<T>,
    control: Option<StartupControl>,
}

impl<T> Inner<T> {
    fn status(&self) -> StartupStatus {
        StartupStatus {
            attempt: self.attempt,
            phase: match self.phase {
                Phase::Idle => StartupPhase::Choice,
                Phase::Maintenance { .. } => StartupPhase::Maintenance,
                Phase::Starting => StartupPhase::Starting,
                Phase::Ready(_) => StartupPhase::Ready,
                Phase::Failed(_) => StartupPhase::Failed,
            },
            error: match &self.phase {
                Phase::Failed(error) => Some(error.clone()),
                _ => None,
            },
            maintenance_id: match self.phase {
                Phase::Maintenance { id, .. } => Some(id),
                _ => None,
            },
            maintenance_busy: matches!(
                self.phase,
                Phase::Maintenance {
                    operation: Some(_),
                    ..
                }
            ),
            provider_connections: self.control.as_ref().map(|control| {
                control
                    .provider_connections
                    .lock()
                    .map(|value| value.clone())
                    .unwrap_or(provider_connections::Observation {
                        phase: provider_connections::Phase::Unavailable,
                        original: None,
                        detail: Some(STATE_UNAVAILABLE.into()),
                    })
            }),
            admission: self.control.as_ref().map(|control| {
                control
                    .admission
                    .lock()
                    .map(|value| value.clone())
                    .unwrap_or(admission::Observation {
                        phase: admission::Phase::Unavailable,
                        original: None,
                        error: Some(STATE_UNAVAILABLE.into()),
                    })
            }),
            progress: self
                .control
                .as_ref()
                .and_then(|control| control.progress.lock().ok().map(|value| value.clone())),
        }
    }
}

pub(crate) struct Startup<T> {
    inner: Mutex<Inner<T>>,
}

/// Move this guard into the actual worker before chooser/key/IO work. Keep it
/// alive until all operation resources have closed, even when a reply is lost.
/// It excludes normal startup and another maintenance operation, not OS writers.
#[must_use = "the maintenance operation guard must outlive all actual operation resources"]
pub(crate) struct MaintenanceOperation<T> {
    startup: Arc<Startup<T>>,
    maintenance_id: Uuid,
    operation_id: Uuid,
}

impl<T> Drop for MaintenanceOperation<T> {
    fn drop(&mut self) {
        // Poisoning remains unavailable; recovering a poisoned lock here could
        // falsely announce that ownership was safely released.
        if let Ok(mut inner) = self.startup.inner.lock() {
            if let Phase::Maintenance { id, operation } = &mut inner.phase {
                if *id == self.maintenance_id && *operation == Some(self.operation_id) {
                    *operation = None;
                }
            }
        }
    }
}

impl<T: Send + 'static> Startup<T> {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Inner {
                attempt: 0,
                phase: Phase::Idle,
                control: None,
            }),
        }
    }

    pub fn status(&self) -> Result<StartupStatus, String> {
        let inner = self.inner.lock().map_err(|_| STATE_UNAVAILABLE)?;
        Ok(inner.status())
    }

    pub fn cancel(&self, attempt: u64, attempt_id: Uuid) -> Result<StartupStatus, String> {
        let inner = self.inner.lock().map_err(|_| STATE_UNAVAILABLE)?;
        if inner.attempt != attempt || !matches!(inner.phase, Phase::Starting) {
            return Err(
                "The original startup attempt is no longer running. Refresh its status.".into(),
            );
        }
        let control = inner.control.as_ref().ok_or(STATE_UNAVAILABLE)?;
        if control
            .progress
            .lock()
            .map_err(|_| STATE_UNAVAILABLE)?
            .attempt_id
            != attempt_id
        {
            return Err("Startup cancellation belongs to a different original attempt.".into());
        }
        control.cancel()?;
        Ok(inner.status())
    }

    /// Only a process which has not begun normal initialization can enter.
    /// A failed initializer may retain background owners and is not cold.
    pub fn enter_maintenance(self: &Arc<Self>) -> Result<StartupStatus, String> {
        let mut inner = self.inner.lock().map_err(|_| STATE_UNAVAILABLE)?;
        match inner.phase {
            Phase::Idle => {
                inner.phase = Phase::Maintenance {
                    id: Uuid::new_v4(),
                    operation: None,
                };
            }
            Phase::Maintenance { .. } => {}
            _ => {
                return Err(
                    "Normal startup has begun. Reopen the app to choose offline maintenance."
                        .into(),
                )
            }
        }
        Ok(inner.status())
    }

    pub fn leave_maintenance(&self, maintenance_id: Uuid) -> Result<StartupStatus, String> {
        let mut inner = self.inner.lock().map_err(|_| STATE_UNAVAILABLE)?;
        match inner.phase {
            Phase::Maintenance {
                id,
                operation: None,
            } if id == maintenance_id => {
                inner.phase = Phase::Idle;
                Ok(inner.status())
            }
            Phase::Maintenance {
                id,
                operation: Some(_),
            } if id == maintenance_id => Err(
                "The original maintenance operation is still running. Wait for it to finish."
                    .into(),
            ),
            _ => Err("The original maintenance selection is no longer active.".into()),
        }
    }

    pub fn acquire_maintenance_operation(
        self: &Arc<Self>,
        maintenance_id: Uuid,
    ) -> Result<MaintenanceOperation<T>, String> {
        let mut inner = self.inner.lock().map_err(|_| STATE_UNAVAILABLE)?;
        match &mut inner.phase {
            Phase::Maintenance { id, operation } if *id == maintenance_id => {
                if operation.is_some() {
                    return Err("An original maintenance operation is still running.".into());
                }
                let operation_id = Uuid::new_v4();
                *operation = Some(operation_id);
                Ok(MaintenanceOperation {
                    startup: Arc::clone(self),
                    maintenance_id,
                    operation_id,
                })
            }
            _ => Err("The original maintenance selection is no longer active.".into()),
        }
    }

    /// Clones the runtime reference under a short status lock. Database work
    /// uses its separate mutex and cannot block startup status polling.
    pub fn runtime(&self) -> Result<Arc<Mutex<T>>, String> {
        let inner = self.inner.lock().map_err(|_| STATE_UNAVAILABLE)?;
        match &inner.phase {
            Phase::Ready(runtime) => Ok(Arc::clone(runtime)),
            Phase::Failed(error) => Err(error.clone()),
            Phase::Idle => Err("Choose Open workspace or offline backup and recovery to continue.".into()),
            Phase::Maintenance { .. } => Err("The app is in offline maintenance. Leave maintenance before opening the workspace.".into()),
            Phase::Starting => Err(
                "Encrypted storage is opening. Complete any macOS Keychain prompt to continue."
                    .into(),
            ),
        }
    }

    /// Concurrent starts share one attempt; a ready runtime is never replaced.
    /// No startup mutex is held while the initializer, including Keychain, runs.
    #[cfg(test)]
    pub fn start(
        self: &Arc<Self>,
        initialize: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Result<StartupStatus, String> {
        self.start_controlled(move |_| initialize())
    }

    #[cfg(test)]
    pub fn start_controlled(
        self: &Arc<Self>,
        initialize: impl FnOnce(StartupControl) -> Result<T, String> + Send + 'static,
    ) -> Result<StartupStatus, String> {
        self.start_impl(None, initialize)
    }

    pub(crate) fn start_tracked(
        self: &Arc<Self>,
        activity: &Arc<crate::native_activity::NativeActivity>,
        initialize: impl FnOnce(StartupControl) -> Result<T, String> + Send + 'static,
    ) -> Result<StartupStatus, String> {
        self.start_impl(Some(activity), initialize)
    }

    fn start_impl(
        self: &Arc<Self>,
        activity: Option<&Arc<crate::native_activity::NativeActivity>>,
        initialize: impl FnOnce(StartupControl) -> Result<T, String> + Send + 'static,
    ) -> Result<StartupStatus, String> {
        let (attempt, control, activity) = {
            let mut inner = self.inner.lock().map_err(|_| STATE_UNAVAILABLE)?;
            if matches!(inner.phase, Phase::Maintenance { .. }) {
                return Err("The app is in offline maintenance. Leave maintenance before opening the workspace.".into());
            }
            if matches!(inner.phase, Phase::Starting | Phase::Ready(_)) {
                return Ok(inner.status());
            }
            let attempt = inner
                .attempt
                .checked_add(1)
                .ok_or("Startup attempt limit reached; reopen the app")?;
            let mut control = StartupControl::new();
            let activity = activity
                .map(|owner| owner.admit_startup(&control))
                .transpose()?;
            control.worker = activity.as_ref().map(|admission| admission.link());
            inner.attempt = attempt;
            inner.phase = Phase::Starting;
            inner.control = Some(control.clone());
            (attempt, control, activity)
        };
        let worker = Arc::clone(self);
        let handle_slot = activity.as_ref().map(|admission| admission.handle_slot());
        // The actual worker cannot initialize until its original JoinHandle is
        // retained by the admitted ledger entry. Sender loss fails this attempt.
        let (release, ready) = std::sync::mpsc::sync_channel(1);
        let launched = std::thread::Builder::new()
            .name("codeswitch-storage-startup".into())
            .spawn(move || {
                let result = if ready.recv().is_err() {
                    Err("Original startup worker handoff was interrupted.".into())
                } else {
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| initialize(control)))
                        .unwrap_or_else(|_| {
                            Err(
                                "Encrypted storage initialization was interrupted. Retry startup."
                                    .into(),
                            )
                        })
                };
                let published = worker.complete(attempt, result);
                if let Some(admission) = activity {
                    let _ = admission.returned(published);
                }
            });
        match launched {
            Ok(handle) => {
                if let Some(slot) = handle_slot {
                    slot.install(handle)?;
                } else {
                    drop(handle);
                } // cfg(test)-only untracked initializer.
                release.send(()).map_err(|_| STATE_UNAVAILABLE)?;
            }
            Err(_) => {
                self.complete(
                    attempt,
                    Err("The storage startup task could not start. Retry startup.".into()),
                );
            }
        }
        self.status()
    }

    fn complete(&self, attempt: u64, result: Result<T, String>) -> bool {
        if let Ok(mut inner) = self.inner.lock() {
            if inner.attempt == attempt && matches!(inner.phase, Phase::Starting) {
                let published = result.is_ok();
                inner.phase = match result {
                    Ok(runtime) => Phase::Ready(Arc::new(Mutex::new(runtime))),
                    Err(error) => Phase::Failed(safe_error(&error)),
                };
                return published;
            }
        }
        false
    }
}

fn safe_error(error: &str) -> String {
    // Initialization diagnostics are bounded before entering polling IPC. Do
    // not expose known credential patterns or control characters in the UI.
    let redacted = codeswitch_storage::redact_value(&serde_json::Value::String(error.into()));
    redacted
        .as_str()
        .unwrap_or("Encrypted storage could not initialize")
        .chars()
        .filter(|character| !character.is_control())
        .take(1024)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Barrier,
    };
    use std::time::{Duration, Instant};

    fn completed<T: Send + 'static>(startup: &Startup<T>) -> StartupStatus {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let status = startup.status().unwrap();
            if status.phase != StartupPhase::Starting {
                return status;
            }
            assert!(Instant::now() < deadline, "startup did not complete");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn startup_stop_retains_the_worker_until_return_and_cannot_cancel_a_new_attempt() {
        let startup = Arc::new(Startup::<usize>::new());
        let (entered, observed) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        startup
            .start_controlled(move |control| {
                control.stage(StartupStage::BackingUp)?;
                entered.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(5)).unwrap();
                control.stage(StartupStage::Migrating)?;
                panic!("a cancelled backup must not enter migration");
            })
            .unwrap();
        observed.recv_timeout(Duration::from_secs(5)).unwrap();
        let id = startup.status().unwrap().progress.unwrap().attempt_id;
        assert!(startup.cancel(1, Uuid::new_v4()).is_err());
        let stopped = startup.cancel(1, id).unwrap();
        assert!(stopped.progress.as_ref().unwrap().cancellation_requested);
        assert_eq!(stopped.phase, StartupPhase::Starting);
        assert_eq!(startup.cancel(1, id).unwrap(), stopped);
        assert!(startup.cancel(2, id).is_err());
        assert!(startup.runtime().is_err());
        assert_eq!(
            startup
                .start(|| panic!("the original worker still owns startup"))
                .unwrap(),
            stopped
        );
        release.send(()).unwrap();
        assert_eq!(completed(&startup).phase, StartupPhase::Failed);
        startup
            .start_controlled(|control| {
                control.stage(StartupStage::OpeningStore)?;
                Ok(12)
            })
            .unwrap();
        assert!(startup.cancel(1, id).is_err());
        assert_eq!(completed(&startup).phase, StartupPhase::Ready);
        assert_eq!(*startup.runtime().unwrap().lock().unwrap(), 12);
    }

    #[test]
    fn migration_boundary_and_stop_are_exclusive_and_progress_remains_readable() {
        for _ in 0..100 {
            let control = StartupControl::new();
            let barrier = Arc::new(Barrier::new(2));
            let competing = control.clone();
            let other = barrier.clone();
            let stop = std::thread::spawn(move || {
                other.wait();
                competing.cancel()
            });
            barrier.wait();
            let migration = control.stage(StartupStage::Migrating);
            let cancelled = stop.join().unwrap();
            assert_ne!(migration.is_ok(), cancelled.is_ok());
            assert_eq!(control.stop_token().is_cancelled(), cancelled.is_ok());
            let progress = control.progress.lock().unwrap().clone();
            if migration.is_ok() {
                assert!(!progress.can_cancel);
                assert!(!progress.cancellation_requested);
            } else {
                assert_eq!(progress.stage, StartupStage::Unlocking);
                assert!(progress.cancellation_requested);
            }
        }
    }

    #[test]
    fn initial_choice_has_no_runtime_or_maintenance_owner_and_exact_status_fields() {
        let startup = Arc::new(Startup::<usize>::new());
        let status = startup.status().unwrap();
        assert_eq!(status.phase, StartupPhase::Choice);
        assert_eq!(status.attempt, 0);
        assert_eq!(status.maintenance_id, None);
        assert!(!status.maintenance_busy);
        assert_eq!(status.error, None);
        assert!(startup.runtime().is_err());
        assert_eq!(
            serde_json::to_value(status).unwrap(),
            serde_json::json!({"phase":"choice", "attempt":0, "error":null,
                "maintenanceId":null, "maintenanceBusy":false})
        );
        assert!(startup
            .acquire_maintenance_operation(Uuid::new_v4())
            .is_err());
        assert!(startup.leave_maintenance(Uuid::new_v4()).is_err());
        assert_eq!(startup.status().unwrap().phase, StartupPhase::Choice);
    }

    #[test]
    fn maintenance_entry_is_idempotent_and_never_invokes_normal_initializer() {
        let startup = Arc::new(Startup::<usize>::new());
        let initial = startup.enter_maintenance().unwrap();
        let id = initial.maintenance_id.unwrap();
        assert!(!id.is_nil());
        assert_eq!(initial.phase, StartupPhase::Maintenance);
        assert_eq!(initial.attempt, 0);
        assert_eq!(initial, startup.enter_maintenance().unwrap());
        assert!(startup
            .start(|| panic!("maintenance must exclude normal startup"))
            .is_err());
        assert_eq!(initial, startup.status().unwrap());
        assert!(startup.runtime().is_err());
        let operation = startup.acquire_maintenance_operation(id).unwrap();
        let busy = startup.enter_maintenance().unwrap();
        assert_eq!(busy.maintenance_id, Some(id));
        assert!(busy.maintenance_busy);
        assert_eq!(busy.attempt, 0);
        drop(operation);
        assert_eq!(initial, startup.status().unwrap());
    }

    #[test]
    fn normal_start_and_maintenance_race_has_exactly_one_winner() {
        for _ in 0..16 {
            let startup = Arc::new(Startup::<usize>::new());
            let barrier = Arc::new(Barrier::new(3));
            let calls = Arc::new(AtomicUsize::new(0));
            let normal_startup = Arc::clone(&startup);
            let normal_barrier = Arc::clone(&barrier);
            let observed_calls = Arc::clone(&calls);
            let normal = std::thread::spawn(move || {
                normal_barrier.wait();
                normal_startup.start(move || {
                    observed_calls.fetch_add(1, Ordering::SeqCst);
                    Ok(23)
                })
            });
            let cold_startup = Arc::clone(&startup);
            let cold_barrier = Arc::clone(&barrier);
            let cold = std::thread::spawn(move || {
                cold_barrier.wait();
                cold_startup.enter_maintenance()
            });
            barrier.wait();
            let normal = normal.join().unwrap();
            let cold = cold.join().unwrap();
            assert_ne!(normal.is_ok(), cold.is_ok());
            if cold.is_ok() {
                let status = startup.status().unwrap();
                assert_eq!(status.phase, StartupPhase::Maintenance);
                assert_eq!(status.attempt, 0);
                assert_eq!(calls.load(Ordering::SeqCst), 0);
            } else {
                assert_eq!(completed(&startup).phase, StartupPhase::Ready);
                assert_eq!(calls.load(Ordering::SeqCst), 1);
                assert_eq!(*startup.runtime().unwrap().lock().unwrap(), 23);
            }
        }
    }

    #[test]
    fn starting_and_ready_normal_owners_cannot_enter_maintenance() {
        let startup = Arc::new(Startup::<usize>::new());
        let (entered, observed) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        startup
            .start(move || {
                entered.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(5)).unwrap();
                Ok(19)
            })
            .unwrap();
        observed.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(startup.status().unwrap().phase, StartupPhase::Starting);
        assert!(startup.enter_maintenance().is_err());
        assert!(startup
            .acquire_maintenance_operation(Uuid::new_v4())
            .is_err());
        release.send(()).unwrap();
        assert_eq!(completed(&startup).phase, StartupPhase::Ready);
        assert!(startup.enter_maintenance().is_err());
        assert!(startup.leave_maintenance(Uuid::new_v4()).is_err());
        assert_eq!(*startup.runtime().unwrap().lock().unwrap(), 19);
    }

    #[test]
    fn failed_normal_initializer_remains_normal_even_when_retried() {
        let startup = Arc::new(Startup::<usize>::new());
        startup
            .start(|| Err("synthetic late setup failure".into()))
            .unwrap();
        let failed = completed(&startup);
        assert_eq!(failed.phase, StartupPhase::Failed);
        assert!(startup.enter_maintenance().is_err());
        assert!(startup.leave_maintenance(Uuid::new_v4()).is_err());
        assert!(startup
            .acquire_maintenance_operation(Uuid::new_v4())
            .is_err());
        assert_eq!(startup.status().unwrap(), failed);
        startup.start(|| Ok(31)).unwrap();
        let ready = completed(&startup);
        assert_eq!(ready.phase, StartupPhase::Ready);
        assert_eq!(ready.attempt, 2);
        assert!(startup.enter_maintenance().is_err());
    }

    #[test]
    fn stale_maintenance_ids_cannot_leave_or_acquire_a_new_session() {
        let startup = Arc::new(Startup::<usize>::new());
        let first = startup.enter_maintenance().unwrap().maintenance_id.unwrap();
        assert!(startup.leave_maintenance(Uuid::new_v4()).is_err());
        assert!(startup.acquire_maintenance_operation(Uuid::nil()).is_err());
        let choice = startup.leave_maintenance(first).unwrap();
        assert_eq!(choice.phase, StartupPhase::Choice);
        assert_eq!(choice.maintenance_id, None);
        assert!(!choice.maintenance_busy);
        let second = startup.enter_maintenance().unwrap().maintenance_id.unwrap();
        assert_ne!(first, second);
        assert!(startup.leave_maintenance(first).is_err());
        assert!(startup.acquire_maintenance_operation(first).is_err());
        let guard = startup.acquire_maintenance_operation(second).unwrap();
        let first_operation = guard.operation_id;
        assert!(startup.acquire_maintenance_operation(second).is_err());
        assert!(startup.leave_maintenance(second).is_err());
        drop(guard);
        let next = startup.acquire_maintenance_operation(second).unwrap();
        assert_ne!(first_operation, next.operation_id);
        drop(next);
        startup.leave_maintenance(second).unwrap();
        startup.start(|| Ok(41)).unwrap();
        assert_eq!(completed(&startup).phase, StartupPhase::Ready);
        assert_eq!(*startup.runtime().unwrap().lock().unwrap(), 41);
    }

    #[test]
    fn concurrent_maintenance_claims_allow_only_one_actual_operation() {
        let startup = Arc::new(Startup::<usize>::new());
        let id = startup.enter_maintenance().unwrap().maintenance_id.unwrap();
        let barrier = Arc::new(Barrier::new(3));
        let mut workers = Vec::new();
        for _ in 0..2 {
            let startup = Arc::clone(&startup);
            let barrier = Arc::clone(&barrier);
            workers.push(std::thread::spawn(move || {
                barrier.wait();
                startup.acquire_maintenance_operation(id)
            }));
        }
        barrier.wait();
        let mut claims = workers
            .into_iter()
            .map(|w| w.join().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(claims.iter().filter(|c| c.is_ok()).count(), 1);
        assert_eq!(claims.iter().filter(|c| c.is_err()).count(), 1);
        assert!(startup.status().unwrap().maintenance_busy);
        assert!(startup.leave_maintenance(id).is_err());
        claims.clear();
        assert!(!startup.status().unwrap().maintenance_busy);
    }

    #[test]
    fn worker_guard_survives_dropped_reply_waiter_and_outlives_resource_teardown() {
        struct Resource {
            startup: Arc<Startup<usize>>,
            dropped: Arc<AtomicUsize>,
        }
        impl Drop for Resource {
            fn drop(&mut self) {
                assert!(self.startup.status().unwrap().maintenance_busy);
                self.dropped.fetch_add(1, Ordering::SeqCst);
            }
        }
        struct Work {
            _resource: Resource,
            // Field order retains the operation until the IO resource closes.
            _operation: MaintenanceOperation<usize>,
        }
        let startup = Arc::new(Startup::<usize>::new());
        let id = startup.enter_maintenance().unwrap().maintenance_id.unwrap();
        let operation = startup.acquire_maintenance_operation(id).unwrap();
        let dropped = Arc::new(AtomicUsize::new(0));
        let work = Work {
            _resource: Resource {
                startup: Arc::clone(&startup),
                dropped: Arc::clone(&dropped),
            },
            _operation: operation,
        };
        let (entered, observed) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let (reply, waiter) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let held = work;
            entered.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            let reply_abandoned = reply.send(()).is_err();
            drop(held);
            reply_abandoned
        });
        observed.recv_timeout(Duration::from_secs(2)).unwrap();
        drop(waiter);
        let busy = startup.status().unwrap();
        assert!(busy.maintenance_busy);
        assert_eq!(busy.maintenance_id, Some(id));
        assert_eq!(dropped.load(Ordering::SeqCst), 0);
        assert!(startup.runtime().is_err());
        assert!(startup.leave_maintenance(id).is_err());
        assert!(startup.acquire_maintenance_operation(id).is_err());
        assert!(startup
            .start(|| panic!("blocked worker retains exclusion"))
            .is_err());
        release.send(()).unwrap();
        assert!(worker.join().unwrap());
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
        assert!(!startup.status().unwrap().maintenance_busy);
        assert_eq!(
            startup.leave_maintenance(id).unwrap().phase,
            StartupPhase::Choice
        );
    }

    #[test]
    fn worker_panic_drops_original_operation_without_poisoning_status() {
        let startup = Arc::new(Startup::<usize>::new());
        let id = startup.enter_maintenance().unwrap().maintenance_id.unwrap();
        let operation = startup.acquire_maintenance_operation(id).unwrap();
        let result = std::thread::spawn(move || {
            let _operation = operation;
            panic!("synthetic operation panic");
        })
        .join();
        assert!(result.is_err());
        let status = startup.status().unwrap();
        assert_eq!(status.phase, StartupPhase::Maintenance);
        assert_eq!(status.maintenance_id, Some(id));
        assert!(!status.maintenance_busy);
        assert_eq!(
            startup.leave_maintenance(id).unwrap().phase,
            StartupPhase::Choice
        );
    }

    #[test]
    fn poisoned_state_never_claims_maintenance_release() {
        let startup = Arc::new(Startup::<usize>::new());
        let id = startup.enter_maintenance().unwrap().maintenance_id.unwrap();
        let operation = startup.acquire_maintenance_operation(id).unwrap();
        let poison = Arc::clone(&startup);
        assert!(std::thread::spawn(move || {
            let _lock = poison.inner.lock().unwrap();
            panic!("synthetic status lock failure");
        })
        .join()
        .is_err());
        drop(operation);
        assert!(startup.status().is_err());
        assert!(startup.runtime().is_err());
        assert!(startup.enter_maintenance().is_err());
        assert!(startup.leave_maintenance(id).is_err());
        assert!(startup.acquire_maintenance_operation(id).is_err());
        assert!(startup.start(|| panic!("poison must fail closed")).is_err());
    }

    #[test]
    fn blocked_initializer_keeps_status_responsive_and_concurrent_retries_share_one_attempt() {
        let startup = Arc::new(Startup::<usize>::new());
        let (entered, observed) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        startup
            .start(move || {
                entered.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(2)).unwrap();
                Ok(7)
            })
            .unwrap();
        observed.recv_timeout(Duration::from_secs(1)).unwrap();
        let (reply, result) = mpsc::channel();
        let caller = Arc::clone(&startup);
        let probe = std::thread::spawn(move || {
            let status = caller
                .start(|| panic!("must not start a second initializer"))
                .unwrap();
            reply.send((status, caller.runtime().is_err())).unwrap();
        });
        let (status, unavailable) = result.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(status.phase, StartupPhase::Starting);
        assert_eq!(status.attempt, 1);
        assert!(unavailable);
        release.send(()).unwrap();
        probe.join().unwrap();
        assert_eq!(completed(&startup).phase, StartupPhase::Ready);
        assert_eq!(*startup.runtime().unwrap().lock().unwrap(), 7);
    }

    #[test]
    fn failures_require_explicit_retry_and_ready_runtime_is_never_replaced() {
        let startup = Arc::new(Startup::<usize>::new());
        let calls = Arc::new(AtomicUsize::new(0));
        let first = Arc::clone(&calls);
        startup
            .start(move || {
                first.fetch_add(1, Ordering::SeqCst);
                Err("Keychain access was declined".into())
            })
            .unwrap();
        assert_eq!(completed(&startup).phase, StartupPhase::Failed);
        for _ in 0..4 {
            assert_eq!(startup.status().unwrap().attempt, 1);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let second = Arc::clone(&calls);
        startup
            .start(move || {
                second.fetch_add(1, Ordering::SeqCst);
                Ok(42)
            })
            .unwrap();
        assert_eq!(completed(&startup).attempt, 2);
        let original = startup.runtime().unwrap();
        startup
            .start(|| panic!("must not replace the running core"))
            .unwrap();
        assert!(Arc::ptr_eq(&original, &startup.runtime().unwrap()));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        let held = original.lock().unwrap();
        // Status never needs the runtime mutex, even during database work.
        assert_eq!(startup.status().unwrap().phase, StartupPhase::Ready);
        assert_eq!(*held, 42);
    }

    #[test]
    fn panic_becomes_failed_status_and_errors_are_bounded_screened_and_control_free() {
        let startup = Arc::new(Startup::<usize>::new());
        startup
            .start(|| panic!("synthetic startup interruption"))
            .unwrap();
        assert_eq!(completed(&startup).phase, StartupPhase::Failed);
        assert!(startup.runtime().is_err());
        let error = safe_error(&format!("sk-{}\n{}", "x".repeat(48), "ü".repeat(2048)));
        assert!(error.contains("[REDACTED]"));
        assert!(!error.contains("sk-"));
        assert!(!error.chars().any(char::is_control));
        assert!(error.chars().count() <= 1024);
    }
}

#[cfg(test)]
#[path = "native_activity_startup_tests.rs"]
mod native_activity_tests;

/// Test composition uses the same original startup controller. This creates no
/// initialized metadata, current proof, application lease or provider grant.
#[cfg(test)]
pub(crate) fn provider_fixture_control() -> StartupControl {
    StartupControl::new()
}
