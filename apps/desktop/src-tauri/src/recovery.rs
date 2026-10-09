//! One background owner for bounded, evidence-only startup recovery.
//! The duplicated application lock outlives every source operation; renderer
//! cancellation/navigation never owns or cancels this job.
use codeswitch_orchestrator::{
    execution::CoreSession,
    service::CoordinatorService,
    startup_recovery::{RecoveryPhase, RecoveryStepCommand, StartupRecoveryView},
};
use serde::Serialize;
use std::sync::{Arc, Mutex};

const UNAVAILABLE: &str = "Recovery status is unavailable. Reopen the application.";
const RETRY: &str = "Saved history recovery was interrupted. Retry to continue the same operation.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum RecoveryJobPhase {
    Idle,
    Running,
    RetryRequired,
    Finished,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecoveryStatus {
    pub phase: RecoveryJobPhase,
    pub recovery: Option<StartupRecoveryView>,
    pub error: Option<String>,
}

struct Pending {
    command_id: String,
    expected_revision: u64,
}

struct State {
    status: RecoveryStatus,
    pending: Option<Pending>,
    binding: Option<String>,
}

pub(crate) struct RecoveryJob {
    state: Mutex<State>,
    activity: Arc<crate::native_activity::NativeActivity>,
}

trait Backend: Send + 'static {
    fn binding(&self) -> String;
    fn snapshot(&self) -> Result<StartupRecoveryView, String>;
    fn advance(&self, command: &RecoveryStepCommand) -> Result<StartupRecoveryView, String>;
}

struct CoreBackend {
    resources: Arc<crate::native_activity::resources::Resources>,
}

impl Backend for CoreBackend {
    fn binding(&self) -> String {
        format!(
            "{}:{}",
            self.resources.session().instance(),
            self.resources.session().generation()
        )
    }

    fn snapshot(&self) -> Result<StartupRecoveryView, String> {
        self.resources
            .service()
            .startup_recovery_status(self.resources.session())
            .map_err(|_| RETRY.into())
    }

    fn advance(&self, command: &RecoveryStepCommand) -> Result<StartupRecoveryView, String> {
        self.resources
            .service()
            .advance_startup_recovery(self.resources.session(), command)
            .map_err(|_| RETRY.into())
    }
}

impl RecoveryJob {
    #[cfg(test)]
    pub fn new() -> Arc<Self> {
        Self::with_activity(crate::native_activity::NativeActivity::new())
    }
    pub(crate) fn with_activity(
        activity: Arc<crate::native_activity::NativeActivity>,
    ) -> Arc<Self> {
        Arc::new(Self {
            activity,
            state: Mutex::new(State {
                status: RecoveryStatus {
                    phase: RecoveryJobPhase::Idle,
                    recovery: None,
                    error: None,
                },
                pending: None,
                binding: None,
            }),
        })
    }

    pub fn status(&self) -> Result<RecoveryStatus, String> {
        self.state
            .lock()
            .map(|state| state.status.clone())
            .map_err(|_| UNAVAILABLE.into())
    }

    pub fn start(
        self: &Arc<Self>,
        service: &Arc<CoordinatorService>,
        session: &Arc<CoreSession>,
        blobs: &Arc<codeswitch_storage::BlobStore>,
        application_lock: &crate::application_lock::ApplicationLockLease,
    ) -> Result<RecoveryStatus, String> {
        // Duplicate observations create no activity scope or backend clone.
        {
            let state = self.state.lock().map_err(|_| UNAVAILABLE)?;
            let binding = format!("{}:{}", session.instance(), session.generation());
            if state.binding.as_ref().is_some_and(|old| old != &binding) {
                return Err(UNAVAILABLE.into());
            }
            if matches!(
                state.status.phase,
                RecoveryJobPhase::Running | RecoveryJobPhase::Finished
            ) {
                return Ok(state.status.clone());
            }
        }
        let mut ticket = self.activity.admit(
            crate::native_activity::Family::Recovery,
            uuid::Uuid::new_v4(),
        )?;
        let resources = ticket.bind_original(
            service,
            session,
            blobs,
            application_lock,
            crate::native_activity::resources::Scope::Recovery,
        )?;
        self.start_owned(CoreBackend { resources }, Some(ticket))
    }

    #[cfg(test)]
    fn start_backend(self: &Arc<Self>, backend: impl Backend) -> Result<RecoveryStatus, String> {
        self.start_owned(backend, None)
    }
    fn start_owned(
        self: &Arc<Self>,
        backend: impl Backend,
        mut activity: Option<crate::native_activity::Ticket>,
    ) -> Result<RecoveryStatus, String> {
        {
            let mut state = self.state.lock().map_err(|_| UNAVAILABLE)?;
            let binding = backend.binding();
            if state.binding.as_ref().is_some_and(|old| old != &binding) {
                return Err(UNAVAILABLE.into());
            }
            if matches!(
                state.status.phase,
                RecoveryJobPhase::Running | RecoveryJobPhase::Finished
            ) {
                let view = state.status.clone();
                drop(state);
                if let Some(ticket) = activity {
                    ticket.refuse_before_effect()?;
                }
                return Ok(view);
            }
            if let Some(ticket) = activity.as_mut() {
                ticket.begin()?;
            }
            state.binding = Some(binding);
            state.status.phase = RecoveryJobPhase::Running;
            state.status.error = None;
        }
        let owner = Arc::clone(self);
        if std::thread::Builder::new()
            .name("codeswitch-history-recovery".into())
            .spawn(move || {
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| owner.run(&backend)));
                if !matches!(result, Ok(Ok(()))) {
                    owner.failed();
                }
                // Only original loop return is observed; no child/effect release.
                if let Some(ticket) = activity {
                    let _ = ticket.scope_returned();
                }
            })
            .is_err()
        {
            self.failed();
        }
        self.status()
    }

    fn run(&self, backend: &impl Backend) -> Result<(), String> {
        loop {
            // Retry a retained command before reading current progress. Its
            // receipt may already exist even if the previous call lost its ACK.
            let pending = {
                let state = self.state.lock().map_err(|_| UNAVAILABLE)?;
                state.pending.as_ref().map(|pending| RecoveryStepCommand {
                    command_id: pending.command_id.clone(),
                    expected_revision: pending.expected_revision,
                })
            };
            let command = if let Some(pending) = pending {
                pending
            } else {
                let view = backend.snapshot()?;
                let finished = terminal(&view);
                let command = RecoveryStepCommand {
                    command_id: format!("desktop-recovery:{}:{}", backend.binding(), view.revision),
                    expected_revision: view.revision,
                };
                let mut state = self.state.lock().map_err(|_| UNAVAILABLE)?;
                state.status.recovery = Some(view);
                if finished {
                    state.status.phase = RecoveryJobPhase::Finished;
                    return Ok(());
                }
                state.pending = Some(Pending {
                    command_id: command.command_id.clone(),
                    expected_revision: command.expected_revision,
                });
                command
            };
            // Database work and receipt verification hold no status/UI mutex.
            let view = backend.advance(&command)?;
            let finished = terminal(&view);
            {
                let mut state = self.state.lock().map_err(|_| UNAVAILABLE)?;
                state.pending = None;
                state.status.recovery = Some(view);
                if finished {
                    state.status.phase = RecoveryJobPhase::Finished;
                    return Ok(());
                }
            }
            // Each service call has a bounded work budget. Yield the worker
            // between pages so normal foreground database operations can run.
            std::thread::yield_now();
        }
    }

    fn failed(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.status.phase = RecoveryJobPhase::RetryRequired;
            // Never expose native paths, stored content or raw provider errors.
            state.status.error = Some(RETRY.into());
        }
    }
}

fn terminal(view: &StartupRecoveryView) -> bool {
    matches!(
        view.phase,
        RecoveryPhase::Complete | RecoveryPhase::NeedsAttention
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use fs2::FileExt;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    type Advance = dyn Fn(&RecoveryStepCommand) -> Result<StartupRecoveryView, String> + Send;
    struct Fixture {
        initial: StartupRecoveryView,
        read: Box<dyn Fn() -> Result<StartupRecoveryView, String> + Send>,
        advance: Box<Advance>,
        _lock: Option<std::fs::File>,
    }
    impl Backend for Fixture {
        fn binding(&self) -> String {
            format!(
                "{}:{}",
                self.initial.core_instance, self.initial.core_generation
            )
        }
        fn snapshot(&self) -> Result<StartupRecoveryView, String> {
            (self.read)()
        }
        fn advance(&self, command: &RecoveryStepCommand) -> Result<StartupRecoveryView, String> {
            (self.advance)(command)
        }
    }

    fn view() -> StartupRecoveryView {
        StartupRecoveryView {
            revision: 0,
            core_instance: "97fd7384-947f-4c93-8353-889954d6fa63".parse().unwrap(),
            core_generation: 2,
            phase: RecoveryPhase::InterruptingApprovals,
            inspected_records: 0,
            interrupted_approvals: 0,
            reconciled_deliveries: 0,
            reconciled_worker_histories: 0,
            unresolved_records: 0,
            current: None,
            issues: vec![],
            issues_truncated: false,
            execution_available: false,
        }
    }
    fn done() -> StartupRecoveryView {
        StartupRecoveryView {
            revision: 1,
            phase: RecoveryPhase::Complete,
            ..view()
        }
    }
    fn fixture(
        advance: impl Fn(&RecoveryStepCommand) -> Result<StartupRecoveryView, String> + Send + 'static,
    ) -> Fixture {
        Fixture {
            initial: view(),
            read: Box::new(|| Ok(view())),
            advance: Box::new(advance),
            _lock: None,
        }
    }
    fn wait(job: &RecoveryJob, phase: RecoveryJobPhase) -> RecoveryStatus {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let status = job.status().unwrap();
            if status.phase == phase {
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "Recovery owner did not reach {phase:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn blocked_recovery_keeps_status_responsive_and_retains_application_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("application.lock");
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        lock.try_lock_exclusive().unwrap();
        let (entered, observed) = mpsc::channel();
        let (release, held) = mpsc::channel();
        let mut backend = fixture(move |_| {
            entered.send(()).unwrap();
            held.recv_timeout(Duration::from_secs(3)).unwrap();
            Ok(done())
        });
        backend._lock = Some(lock.try_clone().unwrap());
        let job = RecoveryJob::new();
        job.start_backend(backend).unwrap();
        observed.recv_timeout(Duration::from_secs(3)).unwrap();
        drop(lock);
        let contender = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        assert!(contender.try_lock_exclusive().is_err());

        let cloned = Arc::clone(&job);
        let (reply, result) = mpsc::channel();
        std::thread::spawn(move || {
            let status = cloned
                .start_backend(fixture(|_| panic!("duplicate owner")))
                .unwrap();
            reply.send(status.phase).unwrap();
        });
        assert_eq!(
            result.recv_timeout(Duration::from_secs(1)).unwrap(),
            RecoveryJobPhase::Running
        );
        release.send(()).unwrap();
        wait(&job, RecoveryJobPhase::Finished);
        // Finished is published just before the worker drops its descriptor.
        let deadline = Instant::now() + Duration::from_secs(2);
        while contender.try_lock_exclusive().is_err() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
    }

    #[test]
    fn uncertain_ack_retries_same_command_before_reading_a_new_revision() {
        let commands = Arc::new(Mutex::new(Vec::new()));
        let first = Arc::clone(&commands);
        let job = RecoveryJob::new();
        job.start_backend(fixture(move |command| {
            first
                .lock()
                .unwrap()
                .push((command.command_id.clone(), command.expected_revision));
            Err("private path and provider content must not enter status".into())
        }))
        .unwrap();
        let status = wait(&job, RecoveryJobPhase::RetryRequired);
        assert_eq!(status.error.as_deref(), Some(RETRY));
        assert_eq!(status.recovery.unwrap().revision, 0);

        let second = Arc::clone(&commands);
        let mut backend = fixture(move |command| {
            second
                .lock()
                .unwrap()
                .push((command.command_id.clone(), command.expected_revision));
            Ok(done()) // Original child's committed receipt is returned.
        });
        backend.read = Box::new(|| panic!("must retry before reading newer state"));
        job.start_backend(backend).unwrap();
        wait(&job, RecoveryJobPhase::Finished);
        let commands = commands.lock().unwrap();
        assert_eq!(commands.len(), 2);
        assert_eq!(commands[0], commands[1]);
        drop(commands);
        assert_eq!(
            job.start_backend(fixture(|_| panic!("finished run cannot restart")))
                .unwrap()
                .phase,
            RecoveryJobPhase::Finished
        );
    }

    #[test]
    fn caught_panic_retains_exact_retry_and_rejects_a_different_core() {
        let commands = Arc::new(Mutex::new(Vec::new()));
        let first = Arc::clone(&commands);
        let job = RecoveryJob::new();
        job.start_backend(fixture(move |command| {
            first.lock().unwrap().push(command.command_id.clone());
            panic!("fixture fault after source commit");
        }))
        .unwrap();
        wait(&job, RecoveryJobPhase::RetryRequired);
        let mut foreign = fixture(|_| panic!("different core cannot take live owner"));
        foreign.initial.core_generation += 1;
        assert!(job.start_backend(foreign).is_err());
        let second = Arc::clone(&commands);
        job.start_backend(fixture(move |command| {
            second.lock().unwrap().push(command.command_id.clone());
            Ok(StartupRecoveryView {
                phase: RecoveryPhase::NeedsAttention,
                unresolved_records: 1,
                ..done()
            })
        }))
        .unwrap();
        let status = wait(&job, RecoveryJobPhase::Finished);
        assert_eq!(
            status.recovery.unwrap().phase,
            RecoveryPhase::NeedsAttention
        );
        let commands = commands.lock().unwrap();
        assert_eq!(commands[0], commands[1]);
    }

    #[test]
    fn desktop_status_does_not_wait_for_the_foreground_runtime_mutex() {
        use crate::{
            project_capture::CaptureState, startup::Startup, DesktopRuntime, DesktopState,
        };
        use codeswitch_storage::{BlobStore, Store};
        use std::sync::atomic::AtomicBool;

        let directory = tempfile::tempdir().unwrap();
        let service = Arc::new(CoordinatorService::new(
            Store::open(directory.path().join("state.db"), &[78; 32]).unwrap(),
        ));
        let session = Arc::new(service.begin_execution_lifecycle().unwrap());
        let blobs = Arc::new(BlobStore::open(directory.path().join("blobs"), &[78; 32]).unwrap());
        let lock = std::fs::File::create(directory.path().join("application.lock")).unwrap();
        lock.try_lock_exclusive().unwrap();
        let job = RecoveryJob::new();
        let startup = Arc::new(Startup::new());
        let runtime = DesktopRuntime {
            service,
            execution_session: session,
            blobs,
            capture_busy: Arc::new(AtomicBool::new(false)),
            capture_state: Arc::new(Mutex::new(CaptureState::default())),
            recovery: Arc::clone(&job),
            _inbox_owner: None,
            application_directory: directory.path().to_owned(),
            workspace_root: directory.path().join("workspaces"),
            _application_ownership: None,
            _application_lock: lock.into(),
        };
        startup.start(|| Ok(runtime)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let runtime = loop {
            if let Ok(runtime) = startup.runtime() {
                break runtime;
            }
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        };
        let _foreground = runtime.lock().unwrap();
        let native_activity = crate::native_activity::NativeActivity::new();
        let state = DesktopState {
            release_updates: crate::release_update_broker::ReleaseUpdateBroker::new(Arc::clone(
                &native_activity,
            )),
            native_activity,
            chat_exports: crate::chat_export::ChatExportBroker::default(),
            offline_backup: Arc::new(crate::offline_backup::OfflineBackupBroker::default()),
            supervisor_dispatch: Arc::new(crate::supervisor_dispatch::SupervisorDispatch::default()),
            candidates: Arc::new(crate::integration_candidates::CandidateBroker::default()),
            skills: Arc::new(crate::skills_hub::SkillsBroker::default()),
            history: Arc::new(crate::project_history::HistoryBroker::default()),
            provider_history: Arc::new(crate::provider_history::ProviderHistoryBroker::default()),
            experiment: crate::experiment_broker::DesktopExperimentBroker::new(),
            inbox_ingestion: crate::inbox_ingestion::InboxIngestion::new(),
            runtime_inspection: Arc::new(
                crate::runtime_inspection::RuntimeInspectionBroker::default(),
            ),
            worker_turns: Arc::new(
                codeswitch_orchestrator::worker_turn_desktop::WorkerTurnRegistry::default(),
            ),
            worker_dispatch: Arc::new(crate::worker_dispatch::WorkerDispatch::default()),
            worker_tool_scope: Arc::new(crate::worker_tool_scope::WorkerToolScopeBroker::default()),
            managed_probes: Arc::new(
                crate::managed_runtime_probe::ManagedRuntimeProbeBroker::default(),
            ),
            workspaces: crate::workspace_executor::WorkspaceExecutor::new(),
            approvals: Arc::new(
                codeswitch_orchestrator::approval_desktop::ApprovalRegistry::default(),
            ),
            startup,
            recovery: job,
        };
        let (reply, result) = mpsc::channel();
        let task = std::thread::spawn(move || reply.send(state.recovery_status()).unwrap());
        assert_eq!(
            result
                .recv_timeout(Duration::from_secs(1))
                .unwrap()
                .unwrap()
                .phase,
            RecoveryJobPhase::Idle
        );
        task.join().unwrap();
    }
}
