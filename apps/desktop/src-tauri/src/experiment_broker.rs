//! One internal, original-owner experiment lane. No IPC/renderer entrypoint.
//! Reads never advance work; only explicit trusted commands enter the mailbox.
#![allow(dead_code)] // Deliberately internal until the owner contract is reviewed.
use crate::DesktopRuntime;
use codeswitch_orchestrator::{
    execution::CoreSession,
    experiment_workspace::{ExperimentPositiveControlRequest, ExperimentRestrictedCanaryRequest},
    service::CoordinatorService,
};
use codeswitch_workspace::VolumeCancellation;
#[cfg(test)]
use std::fs::File;
use std::{
    panic::{catch_unwind, AssertUnwindSafe},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};
use uuid::Uuid;

#[path = "experiment_broker_native.rs"]
mod native;
const POLL: Duration = Duration::from_millis(20);
const UNAVAILABLE: &str = "The original experiment owner is unavailable. Inspect saved history.";
const STALE: &str = "The experiment command does not match the current retained stage.";

/// Trusted Rust intent only. Not deserializable; no paths, arguments or actor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PrepareExperiment {
    pub command_id: Uuid,
    pub expected_capacity_revision: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
enum Action {
    Prepare(PrepareExperiment),
    Positive(ExperimentPositiveControlRequest),
    Restricted(ExperimentRestrictedCanaryRequest),
}
impl Action {
    fn id(&self) -> Uuid {
        match self {
            Self::Prepare(r) => r.command_id,
            Self::Positive(r) => r.command_id,
            Self::Restricted(r) => r.command_id,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExperimentPhase {
    Checking,
    Preparing,
    Prepared,
    PositiveRunning,
    PositiveObserved,
    RestrictedRunning,
    RestrictedObserved,
    PersistencePending,
    Stopped,
    PreflightUnavailable,
    ReservationUncertain,
    HistoryOnly,
    ReconciliationRequired,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExperimentIssue {
    SigningUnavailable,
    CandidateUnavailable,
    CandidateMismatch,
    Stopped,
    Persistence,
    ReservationUncertain,
    HistoricalReservation,
    OwnerLost,
    NativeUncertain,
    SourceUnavailable,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EvidencePhase {
    Reserved,
    Intent,
    AllocationStarted,
    AllocationObserved,
    PreparationStarted,
    Prepared,
    StagingStarted,
    Staged,
    Claimed,
    Observed,
    Stopped,
    ReconciliationRequired,
}
/// Bounded acknowledged facts only, never raw paths/frames/generated filenames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StageEvidence {
    pub revision: u64,
    pub phase: EvidencePhase,
    pub command_id: String,
    pub event_id: String,
    pub event_sequence: u64,
    pub record_digest: String,
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ExperimentEvidence {
    pub reservation: Option<StageEvidence>,
    pub preparation: Option<StageEvidence>,
    pub configuration: Option<StageEvidence>,
    pub intent: Option<StageEvidence>,
    pub positive: Option<StageEvidence>,
    pub restricted: Option<StageEvidence>,
}
#[derive(Debug, Clone)]
pub(crate) struct ExperimentView {
    pub revision: u64,
    pub prepare: PrepareExperiment,
    pub experiment_id: Uuid,
    pub volume_id: Uuid,
    pub workspace_id: Uuid,
    pub phase: ExperimentPhase,
    pub running: bool,
    pub owner_retained: bool,
    pub stop_requested: bool,
    pub active_command_id: Option<Uuid>,
    pub positive_command_id: Option<Uuid>,
    pub restricted_command_id: Option<Uuid>,
    pub persistence_pending: bool,
    pub issue: Option<ExperimentIssue>,
    pub evidence: ExperimentEvidence,
    pub execution_available: bool,
}
#[derive(Debug, Clone)]
pub(crate) struct ExperimentHistory {
    pub read_core: Uuid,
    pub read_generation: u64,
    pub experiment_id: Option<Uuid>,
    pub volume_id: Option<Uuid>,
    pub workspace_id: Option<Uuid>,
    pub originating_core: Option<Uuid>,
    pub originating_generation: Option<u64>,
    pub evidence: ExperimentEvidence,
    pub execution_available: bool,
}

#[derive(Default)]
struct Controls {
    stop: VolumeCancellation,
    original: Mutex<Option<VolumeCancellation>>,
    shutdown: AtomicBool,
}
impl Controls {
    fn cancel(&self) {
        self.stop.cancel();
        if let Ok(original) = self.original.lock() {
            if let Some(token) = original.as_ref() {
                token.cancel();
            }
        }
    }
    fn cancelled(&self) -> bool {
        self.stop.is_cancelled()
            || self
                .original
                .lock()
                .map(|v| v.as_ref().is_some_and(VolumeCancellation::is_cancelled))
                .unwrap_or(true)
    }
    fn bind(&self, token: VolumeCancellation) -> Result<(), ()> {
        let mut original = self.original.lock().map_err(|_| ())?;
        if original.is_some() {
            return Err(());
        }
        if self.stop.is_cancelled() {
            token.cancel();
        }
        *original = Some(token);
        Ok(())
    }
}
type InstalledLane = (Receiver<Action>, Arc<Controls>);

struct Entry {
    view: ExperimentView,
    controls: Arc<Controls>,
    sender: Option<SyncSender<Action>>,
    // At most the original Prepare, Positive and Restricted command.
    commands: Vec<Action>,
    suspended: Option<Action>,
}
#[derive(Default)]
pub(crate) struct DesktopExperimentBroker {
    entry: Mutex<Option<Entry>>,
}
struct Inputs {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    directory: PathBuf,
    application_lock: crate::application_lock::ApplicationLockLease,
}
impl Inputs {
    fn capture(runtime: &Arc<Mutex<DesktopRuntime>>) -> Result<Self, String> {
        let r = runtime.lock().map_err(|_| UNAVAILABLE)?;
        Ok(Self {
            service: r.service.clone(),
            session: r.execution_session.clone(),
            directory: r.application_directory.clone(),
            application_lock: r._application_lock.try_clone().map_err(|_| UNAVAILABLE)?,
        })
    }
}
#[derive(Clone)]
struct Identities {
    experiment: Uuid,
    volume: Uuid,
    workspace: Uuid,
    intent: Uuid,
    attempt: Uuid,
}
impl Identities {
    fn fresh() -> Self {
        Self {
            experiment: Uuid::new_v4(),
            volume: Uuid::new_v4(),
            workspace: Uuid::new_v4(),
            intent: Uuid::new_v4(),
            attempt: Uuid::new_v4(),
        }
    }
}

impl DesktopExperimentBroker {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
    pub(crate) fn status(&self) -> Result<Option<ExperimentView>, String> {
        Ok(self
            .entry
            .lock()
            .map_err(|_| UNAVAILABLE)?
            .as_ref()
            .map(|e| {
                let mut view = e.view.clone();
                view.stop_requested |= e.controls.cancelled();
                view
            }))
    }
    /// Store-only historical authentication, no measurement or owner creation.
    pub(crate) fn history(
        &self,
        runtime: &Arc<Mutex<DesktopRuntime>>,
    ) -> Result<ExperimentHistory, String> {
        let (service, session) = {
            let r = runtime.lock().map_err(|_| UNAVAILABLE)?;
            (r.service.clone(), r.execution_session.clone())
        };
        native::history(&service, &session).map_err(|_| UNAVAILABLE.into())
    }
    pub(crate) fn prepare(
        self: &Arc<Self>,
        runtime: &Arc<Mutex<DesktopRuntime>>,
        request: PrepareExperiment,
    ) -> Result<ExperimentView, String> {
        if request.command_id.is_nil() || request.expected_capacity_revision != 0 {
            return Err(STALE.into());
        }
        if self.status()?.is_some() {
            return self.enqueue(Action::Prepare(request));
        }
        let inputs = Inputs::capture(runtime)?;
        let ids = Identities::fresh();
        let (receiver, controls) = match self.install(request.clone(), &ids)? {
            Some(v) => v,
            None => return self.enqueue(Action::Prepare(request)),
        };
        let broker = self.clone();
        let worker_ids = ids.clone();
        if thread::Builder::new()
            .name("qualification-experiment-owner".into())
            .spawn(move || {
                native::run(inputs, &broker, worker_ids, controls, receiver, request);
            })
            .is_err()
        {
            self.fail_before_owner(
                ids.experiment,
                ExperimentPhase::PreflightUnavailable,
                ExperimentIssue::OwnerLost,
                None,
            );
        }
        self.status()?.ok_or_else(|| UNAVAILABLE.into())
    }
    pub(crate) fn positive(
        &self,
        request: ExperimentPositiveControlRequest,
    ) -> Result<ExperimentView, String> {
        if request.command_id.is_nil()
            || request.expected_intent_revision != 1
            || !hash_valid(&request.expected_intent_digest)
        {
            return Err(STALE.into());
        }
        self.enqueue(Action::Positive(request))
    }
    pub(crate) fn restricted(
        &self,
        request: ExperimentRestrictedCanaryRequest,
    ) -> Result<ExperimentView, String> {
        if request.command_id.is_nil()
            || request.expected_intent_revision != 1
            || request.expected_positive_revision != 2
            || !hash_valid(&request.expected_intent_digest)
            || !hash_valid(&request.expected_positive_digest)
        {
            return Err(STALE.into());
        }
        self.enqueue(Action::Restricted(request))
    }
    fn install(
        &self,
        request: PrepareExperiment,
        ids: &Identities,
    ) -> Result<Option<InstalledLane>, String> {
        let mut entry = self.entry.lock().map_err(|_| UNAVAILABLE)?;
        if entry.is_some() {
            return Ok(None);
        }
        let controls = Arc::new(Controls::default());
        let (sender, receiver) = mpsc::sync_channel(1);
        *entry = Some(Entry {
            view: ExperimentView {
                revision: 1,
                prepare: request.clone(),
                experiment_id: ids.experiment,
                volume_id: ids.volume,
                workspace_id: ids.workspace,
                phase: ExperimentPhase::Checking,
                running: true,
                owner_retained: false,
                stop_requested: false,
                active_command_id: Some(request.command_id),
                positive_command_id: None,
                restricted_command_id: None,
                persistence_pending: false,
                issue: None,
                evidence: ExperimentEvidence::default(),
                execution_available: false,
            },
            controls: controls.clone(),
            sender: Some(sender),
            commands: vec![Action::Prepare(request)],
            suspended: None,
        });
        Ok(Some((receiver, controls)))
    }
    fn enqueue(&self, action: Action) -> Result<ExperimentView, String> {
        let mut guard = self.entry.lock().map_err(|_| UNAVAILABLE)?;
        let e = guard.as_mut().ok_or(UNAVAILABLE)?;
        if let Some(prior) = e.commands.iter().find(|a| a.id() == action.id()) {
            if prior != &action {
                return Err(STALE.into());
            }
            // Only an explicit same-command request resumes retained SQL ACKs.
            if e.suspended.as_ref() != Some(&action) || e.view.running {
                return Ok(e.view.clone());
            }
        } else {
            if e.commands.len() >= 3
                || e.view.running
                || e.suspended.is_some()
                || !e.view.owner_retained
                || e.controls.cancelled()
            {
                return Err(STALE.into());
            }
            let matches = match &action {
                Action::Positive(r) => {
                    e.view.phase == ExperimentPhase::Prepared
                        && e.view.evidence.intent.as_ref().is_some_and(|v| {
                            v.revision == r.expected_intent_revision
                                && v.record_digest == r.expected_intent_digest
                        })
                }
                Action::Restricted(r) => {
                    e.view.phase == ExperimentPhase::PositiveObserved
                        && e.view
                            .evidence
                            .intent
                            .as_ref()
                            .is_some_and(|v| v.record_digest == r.expected_intent_digest)
                        && e.view.evidence.positive.as_ref().is_some_and(|v| {
                            v.revision == r.expected_positive_revision
                                && v.record_digest == r.expected_positive_digest
                        })
                }
                Action::Prepare(_) => false,
            };
            if !matches {
                return Err(STALE.into());
            }
        }
        if e.sender
            .as_ref()
            .ok_or(UNAVAILABLE)?
            .try_send(action.clone())
            .is_err()
        {
            return Err(UNAVAILABLE.into());
        }
        if !e.commands.iter().any(|a| a.id() == action.id()) {
            e.commands.push(action.clone());
        }
        match &action {
            Action::Positive(r) => e.view.positive_command_id = Some(r.command_id),
            Action::Restricted(r) => e.view.restricted_command_id = Some(r.command_id),
            Action::Prepare(_) => {}
        }
        e.suspended = None;
        e.view.running = true;
        e.view.active_command_id = Some(action.id());
        e.view.phase = running_phase(&action);
        e.view.issue = None;
        e.view.revision = e.view.revision.saturating_add(1);
        Ok(e.view.clone())
    }
    pub(crate) fn stop(&self, experiment_id: Uuid) -> Result<ExperimentView, String> {
        let mut guard = self.entry.lock().map_err(|_| UNAVAILABLE)?;
        let e = guard.as_mut().ok_or(UNAVAILABLE)?;
        if e.view.experiment_id != experiment_id {
            return Err(STALE.into());
        }
        e.controls.cancel();
        e.view.stop_requested = true;
        e.view.revision = e.view.revision.saturating_add(1);
        if !e.view.running
            && matches!(
                e.view.phase,
                ExperimentPhase::Prepared
                    | ExperimentPhase::PositiveObserved
                    | ExperimentPhase::RestrictedObserved
            )
        {
            e.view.phase = ExperimentPhase::Stopped;
        }
        Ok(e.view.clone())
    }
    pub(crate) fn shutdown(&self) {
        if let Ok(entry) = self.entry.lock() {
            if let Some(e) = entry.as_ref() {
                e.controls.shutdown.store(true, Ordering::Release);
                e.controls.cancel();
            }
        }
    }
    fn publish(
        &self,
        id: Uuid,
        action: &Action,
        evidence: ExperimentEvidence,
        outcome: Step,
    ) -> Result<(), ()> {
        let mut guard = self.entry.lock().map_err(|_| ())?;
        let e = guard
            .as_mut()
            .filter(|e| e.view.experiment_id == id)
            .ok_or(())?;
        e.view.evidence = evidence;
        e.view.owner_retained = true;
        e.view.stop_requested |= e.controls.cancelled();
        e.view.persistence_pending = matches!(outcome, Step::Persistence);
        e.view.running = matches!(outcome, Step::Continue);
        e.view.active_command_id = e.view.running.then_some(action.id());
        e.view.phase = match outcome {
            Step::Continue => running_phase(action),
            Step::Complete => completed_phase(action),
            Step::Persistence => ExperimentPhase::PersistencePending,
            Step::Failed => ExperimentPhase::ReconciliationRequired,
        };
        if e.view.stop_requested && matches!(outcome, Step::Complete) {
            e.view.phase = ExperimentPhase::Stopped;
        }
        e.view.issue = match outcome {
            Step::Persistence => Some(ExperimentIssue::Persistence),
            Step::Failed => Some(ExperimentIssue::NativeUncertain),
            _ => None,
        };
        e.suspended = matches!(outcome, Step::Persistence).then_some(action.clone());
        e.view.revision = e.view.revision.saturating_add(1);
        Ok(())
    }
    fn quarantine(&self, id: Uuid) {
        if let Ok(mut entry) = self.entry.lock() {
            if let Some(e) = entry.as_mut().filter(|e| e.view.experiment_id == id) {
                e.controls.cancel();
                e.view.stop_requested = true;
                e.view.running = false;
                e.view.owner_retained = true;
                e.view.active_command_id = None;
                e.view.phase = ExperimentPhase::ReconciliationRequired;
                e.view.issue = Some(ExperimentIssue::NativeUncertain);
                e.suspended = None;
                e.view.revision = e.view.revision.saturating_add(1);
            }
        }
    }
    fn owner_ended(&self, id: Uuid) {
        if let Ok(mut entry) = self.entry.lock() {
            if let Some(e) = entry.as_mut().filter(|e| e.view.experiment_id == id) {
                e.controls.cancel();
                e.view.stop_requested = true;
                e.view.running = false;
                e.view.owner_retained = false;
                e.view.active_command_id = None;
                // This is owner loss after a Stop request, not a native terminal.
                e.view.phase = ExperimentPhase::HistoryOnly;
                e.view.issue = Some(ExperimentIssue::OwnerLost);
                e.sender = None;
                e.view.revision = e.view.revision.saturating_add(1);
            }
        }
    }
    fn fail_before_owner(
        &self,
        id: Uuid,
        phase: ExperimentPhase,
        issue: ExperimentIssue,
        evidence: Option<ExperimentEvidence>,
    ) {
        if let Ok(mut entry) = self.entry.lock() {
            if let Some(e) = entry.as_mut().filter(|e| e.view.experiment_id == id) {
                e.view.phase = phase;
                e.view.issue = Some(issue);
                e.view.running = false;
                e.view.active_command_id = None;
                e.view.stop_requested |= e.controls.cancelled();
                if let Some(v) = evidence {
                    e.view.evidence = v;
                }
                e.view.revision = e.view.revision.saturating_add(1);
                e.sender = None;
            }
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Continue,
    Complete,
    Persistence,
    Failed,
}
// Private production adaptation; only cfg(test) code may inject an alternative.
trait RetainedOwner {
    fn token(&self) -> VolumeCancellation;
    fn step(&mut self, action: &Action) -> Step;
    fn evidence(&self) -> Result<ExperimentEvidence, ()>;
}
fn drive<O: RetainedOwner>(
    broker: &DesktopExperimentBroker,
    id: Uuid,
    controls: &Controls,
    receiver: Receiver<Action>,
    mut owner: O,
    first: Action,
) {
    let bound = controls.bind(owner.token()).is_ok();
    if !bound {
        owner.token().cancel();
        controls.cancel();
    }
    let initial = catch_unwind(AssertUnwindSafe(|| owner.evidence()))
        .ok()
        .and_then(Result::ok);
    let mut active = if !bound {
        broker.quarantine(id);
        None
    } else if let Some(evidence) = initial {
        if broker.publish(id, &first, evidence, Step::Continue).is_ok() {
            Some(first)
        } else {
            controls.cancel();
            None
        }
    } else {
        broker.quarantine(id);
        None
    };
    loop {
        if controls.shutdown.load(Ordering::Acquire) {
            controls.cancel();
            break;
        }
        if let Some(action) = active.as_ref() {
            let step = catch_unwind(AssertUnwindSafe(|| owner.step(action))).unwrap_or_else(|_| {
                controls.cancel();
                Step::Failed
            });
            if matches!(step, Step::Failed) {
                controls.cancel();
            }
            let evidence = catch_unwind(AssertUnwindSafe(|| owner.evidence()))
                .ok()
                .and_then(Result::ok);
            if let Some(evidence) = evidence {
                if broker.publish(id, action, evidence, step).is_err() {
                    controls.cancel();
                    active = None;
                } else if !matches!(step, Step::Continue) {
                    active = None;
                }
            } else {
                broker.quarantine(id);
                active = None;
            }
            if active.is_some() {
                thread::sleep(POLL);
            }
        } else {
            match receiver.recv_timeout(POLL) {
                Ok(action) => active = Some(action),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    controls.cancel();
                    break;
                }
            }
        }
    }
    broker.owner_ended(id);
    // Original owner drops only here, after Stop. Native Drop never detaches or
    // deletes the quarantined workspace, and its key worker retains app-lock.
}
fn running_phase(a: &Action) -> ExperimentPhase {
    match a {
        Action::Prepare(_) => ExperimentPhase::Preparing,
        Action::Positive(_) => ExperimentPhase::PositiveRunning,
        Action::Restricted(_) => ExperimentPhase::RestrictedRunning,
    }
}
fn completed_phase(a: &Action) -> ExperimentPhase {
    match a {
        Action::Prepare(_) => ExperimentPhase::Prepared,
        Action::Positive(_) => ExperimentPhase::PositiveObserved,
        Action::Restricted(_) => ExperimentPhase::RestrictedObserved,
    }
}
fn hash_valid(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[cfg(test)]
#[path = "experiment_broker_tests.rs"]
mod tests;
