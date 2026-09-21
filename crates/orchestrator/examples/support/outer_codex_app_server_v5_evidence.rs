//! Local research observations only; progress bytes cannot recreate process ownership.
use super::*;
use std::cell::RefCell;

pub(super) const PROGRESS_CAP: usize = 96;
pub(super) const PROGRESS_BYTES: usize = 4096;
// 17 coarse phase pairs + 16 executable-measurement pairs + two processes'
// attempt/returned/settled triples + five frame attempt/completion pairs +
// ordered input close + final summary = 84. At most four failure/settlement
// observations can replace/extend an interrupted path; no per-poll records.
pub(super) const MAX_SUCCESS_EVENTS: usize = 17 * 2 + 16 * 2 + 2 * 3 + 5 * 2 + 1 + 1;
pub(super) const MAX_FAILURE_EVENTS: usize = MAX_SUCCESS_EVENTS + 4;
const _: () = assert!(MAX_FAILURE_EVENTS <= PROGRESS_CAP);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Phase {
    Run,
    Signals,
    PolicyPins,
    Presence,
    InitialMeasurements,
    HelperMeasurement,
    RuntimeMeasurement,
    WrapperMeasurement,
    HarnessMeasurement,
    Platform,
    Fixture,
    Configuration,
    SetupEvidence,
    DirectPrelaunch,
    DirectControl,
    RestrictedPrelaunch,
    StartupPresence,
    RestrictedServer,
    PreCommand,
    PostServer,
    Comparison,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Event {
    Entered,
    Completed,
    Failed,
    SpawnEntered,
    SpawnReturned,
    Settled,
    FrameEntered,
    FrameWritten,
    InputClosed,
    Finished,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum FailureKind {
    OperationRejected,
    CheckpointFailed,
    Panicked,
    SpawnFailed,
    MissingPipe,
    NonblockingSetup,
    ProtocolOrTransport,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Failure {
    phase: Phase,
    kind: FailureKind,
    errno: Option<i32>,
    deadline_expired_at_observation: bool,
    stop_observed: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum ProcessStage {
    Direct,
    Restricted,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum ProcessState {
    NotAttempted,
    SpawnEntered,
    SpawnReturnedError,
    Owned,
    OwnershipLost,
    Reaped,
    Unresolved,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProcessSnapshot {
    state: ProcessState,
    transport_observed_at_event: Option<Event>,
    pid: Option<u32>,
    exit_code: Option<i32>,
    signal: Option<i32>,
    kill_requested: bool,
    kill_errno: Option<i32>,
    stdout_eof: bool,
    stderr_eof: bool,
    input_bytes: usize,
    input_sha256: Option<String>,
    stdout_observed_bytes: u64,
    stdout_observed_sha256: Option<String>,
    stderr_observed_bytes: u64,
    stderr_observed_sha256: Option<String>,
    ordered_input_closed: bool,
    descendants_quiescent: bool,
}
impl Default for ProcessSnapshot {
    fn default() -> Self {
        Self {
            state: ProcessState::NotAttempted,
            transport_observed_at_event: None,
            pid: None,
            exit_code: None,
            signal: None,
            kill_requested: false,
            kill_errno: None,
            stdout_eof: false,
            stderr_eof: false,
            input_bytes: 0,
            input_sha256: None,
            stdout_observed_bytes: 0,
            stdout_observed_sha256: None,
            stderr_observed_bytes: 0,
            stderr_observed_sha256: None,
            ordered_input_closed: false,
            descendants_quiescent: false,
        }
    }
}
struct State {
    attempted: usize,
    last_sequence: Option<usize>,
    last_hash: Option<String>,
    phase: Phase,
    last_entered: Phase,
    last_completed: Option<Phase>,
    failure: Option<Failure>,
    publication_complete: bool,
    processes: [ProcessSnapshot; 2],
}
pub(super) struct Settlement<'a> {
    pub(super) status: Option<ExitStatus>,
    pub(super) stdout: &'a BoundedStream,
    pub(super) stderr: &'a BoundedStream,
    pub(super) input_bytes: usize,
    pub(super) input_sha256: String,
    pub(super) closed: bool,
}
pub(super) struct Progress<'a> {
    evidence: &'a EvidenceDirectory,
    run_id: Uuid,
    started: Instant,
    deadline: Instant,
    inner: RefCell<State>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Record<'a> {
    version: u32,
    run_id: Uuid,
    evidence_device: u64,
    evidence_inode: u64,
    sequence: usize,
    previous_sha256: &'a Option<String>,
    elapsed_ms: u128,
    remaining_ms: u128,
    phase: Phase,
    event: Event,
    frame_index: Option<usize>,
    last_completed: Option<Phase>,
    failure: &'a Option<Failure>,
    processes: &'a [ProcessSnapshot; 2],
    publication_complete: bool,
    observation_only: bool,
}
struct BoundedBytes(Vec<u8>);
impl Write for BoundedBytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > PROGRESS_BYTES.saturating_sub(self.0.len()) {
            return Err(problem("Fixed progress byte cap"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl<'a> Progress<'a> {
    pub(super) fn new(evidence: &'a EvidenceDirectory, deadline: Instant) -> Self {
        Self {
            evidence,
            run_id: Uuid::new_v4(),
            started: Instant::now(),
            deadline,
            inner: RefCell::new(State {
                attempted: 0,
                last_sequence: None,
                last_hash: None,
                phase: Phase::Run,
                last_entered: Phase::Run,
                last_completed: None,
                failure: None,
                publication_complete: true,
                processes: [ProcessSnapshot::default(), ProcessSnapshot::default()],
            }),
        }
    }
    fn failure_value(&self, phase: Phase, kind: FailureKind, errno: Option<i32>) -> Failure {
        Failure {
            phase,
            kind,
            errno,
            deadline_expired_at_observation: Instant::now() >= self.deadline,
            stop_observed: STOP.load(Ordering::SeqCst),
        }
    }
    pub(super) fn healthy(&self) -> Result<()> {
        if !self.inner.borrow().publication_complete {
            return Err(problem("Progress publication failed; further effects fenced").into());
        }
        Ok(())
    }
    pub(super) fn before_effect(&self) -> Result<()> {
        self.healthy()?;
        remaining(self.deadline)?;
        Ok(())
    }
    pub(super) fn emit(
        &self,
        phase: Phase,
        event: Event,
        frame_index: Option<usize>,
    ) -> Result<()> {
        let mut state = self.inner.borrow_mut();
        state.phase = phase;
        if event == Event::Entered {
            state.last_entered = phase;
        }
        if event == Event::Completed {
            state.last_completed = Some(phase);
        }
        let result = (|| -> Result<String> {
            if state.attempted >= PROGRESS_CAP || frame_index.is_some_and(|i| i >= 5) {
                return Err(problem("Fixed progress event cap").into());
            }
            state.attempted += 1;
            let sequence = state.attempted;
            let record = Record {
                version: 1,
                run_id: self.run_id,
                evidence_device: self.evidence.identity.0,
                evidence_inode: self.evidence.identity.1,
                sequence,
                previous_sha256: &state.last_hash,
                elapsed_ms: self.started.elapsed().as_millis(),
                remaining_ms: self
                    .deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis(),
                phase,
                event,
                frame_index,
                last_completed: state.last_completed,
                failure: &state.failure,
                processes: &state.processes,
                publication_complete: state.publication_complete,
                observation_only: true,
            };
            let mut out = BoundedBytes(Vec::new());
            serde_json::to_writer(&mut out, &record)?;
            let name = std::ffi::CString::new(format!("progress-{sequence:03}.json"))?;
            self.evidence.write_progress(&name, &out.0)?;
            Ok(digest(&out.0))
        })();
        match result {
            Ok(hash) => {
                state.last_sequence = Some(state.attempted);
                state.last_hash = Some(hash);
                Ok(())
            }
            Err(error) => {
                state.publication_complete = false;
                state.failure.get_or_insert_with(|| {
                    self.failure_value(
                        phase,
                        FailureKind::CheckpointFailed,
                        error
                            .downcast_ref::<io::Error>()
                            .and_then(io::Error::raw_os_error),
                    )
                });
                Err(problem("Original progress checkpoint failed").into())
            }
        }
    }
    pub(super) fn fail(&self, phase: Phase, kind: FailureKind, errno: Option<i32>) {
        self.inner
            .borrow_mut()
            .failure
            .get_or_insert_with(|| self.failure_value(phase, kind, errno));
        let _ = self.emit(phase, Event::Failed, None);
    }
    pub(super) fn step<T>(&self, phase: Phase, operation: impl FnOnce() -> Result<T>) -> Result<T> {
        self.healthy()?;
        self.emit(phase, Event::Entered, None)?;
        match self.before_effect().and_then(|()| operation()) {
            Ok(value) => {
                self.emit(phase, Event::Completed, None)?;
                Ok(value)
            }
            Err(error) => {
                let failed_phase = self.inner.borrow().phase;
                self.fail(
                    failed_phase,
                    FailureKind::OperationRejected,
                    error
                        .downcast_ref::<io::Error>()
                        .and_then(io::Error::raw_os_error),
                );
                Err(error)
            }
        }
    }
    fn index(stage: ProcessStage) -> usize {
        match stage {
            ProcessStage::Direct => 0,
            ProcessStage::Restricted => 1,
        }
    }
    fn phase(stage: ProcessStage) -> Phase {
        match stage {
            ProcessStage::Direct => Phase::DirectControl,
            ProcessStage::Restricted => Phase::RestrictedServer,
        }
    }
    pub(super) fn spawn_entered(&self, stage: ProcessStage) -> Result<()> {
        self.healthy()?;
        self.inner.borrow_mut().processes[Self::index(stage)].state = ProcessState::SpawnEntered;
        self.emit(Self::phase(stage), Event::SpawnEntered, None)
    }
    pub(super) fn spawn_returned(
        &self,
        stage: ProcessStage,
        pid: Option<u32>,
        errno: Option<i32>,
    ) -> Result<()> {
        {
            let mut state = self.inner.borrow_mut();
            let p = &mut state.processes[Self::index(stage)];
            p.pid = pid;
            p.state = if pid.is_some() {
                ProcessState::Owned
            } else {
                ProcessState::SpawnReturnedError
            };
            p.transport_observed_at_event = Some(Event::SpawnReturned);
        }
        if pid.is_none() {
            self.inner.borrow_mut().failure.get_or_insert_with(|| {
                self.failure_value(Self::phase(stage), FailureKind::SpawnFailed, errno)
            });
        }
        self.emit(Self::phase(stage), Event::SpawnReturned, None)
    }
    pub(super) fn input_observed(
        &self,
        frame: Option<usize>,
        input: &[u8],
        stdout: &BoundedStream,
        stderr: &BoundedStream,
        closed: bool,
    ) -> Result<()> {
        let event = if closed {
            Event::InputClosed
        } else {
            Event::FrameWritten
        };
        {
            let mut state = self.inner.borrow_mut();
            let p = &mut state.processes[Self::index(ProcessStage::Restricted)];
            p.transport_observed_at_event = Some(event);
            p.input_bytes = input.len();
            p.input_sha256 = Some(digest(input));
            p.ordered_input_closed = closed;
            p.stdout_eof = stdout.eof;
            p.stderr_eof = stderr.eof;
            p.stdout_observed_bytes = stdout.count;
            p.stdout_observed_sha256 = Some(format!("{:x}", stdout.hash.clone().finalize()));
            p.stderr_observed_bytes = stderr.count;
            p.stderr_observed_sha256 = Some(format!("{:x}", stderr.hash.clone().finalize()));
        }
        self.emit(Phase::RestrictedServer, event, frame)
    }
    pub(super) fn settled(
        &self,
        stage: ProcessStage,
        live: &LiveChild,
        captured: Settlement<'_>,
    ) -> Result<()> {
        let Settlement {
            status,
            stdout,
            stderr,
            input_bytes,
            input_sha256,
            closed,
        } = captured;
        self.inner.borrow_mut().processes[Self::index(stage)] = ProcessSnapshot {
            state: match live.ownership {
                ChildOwnership::Owned => ProcessState::Unresolved,
                ChildOwnership::Lost => ProcessState::OwnershipLost,
                ChildOwnership::Reaped => ProcessState::Reaped,
            },
            transport_observed_at_event: Some(Event::Settled),
            pid: Some(live.child.id()),
            exit_code: status.as_ref().and_then(ExitStatus::code),
            signal: status.as_ref().and_then(ExitStatusExt::signal),
            kill_requested: live.killed,
            kill_errno: live.kill_errno,
            stdout_eof: stdout.eof,
            stderr_eof: stderr.eof,
            input_bytes,
            input_sha256: Some(input_sha256),
            stdout_observed_bytes: stdout.count,
            stdout_observed_sha256: Some(format!("{:x}", stdout.hash.clone().finalize())),
            stderr_observed_bytes: stderr.count,
            stderr_observed_sha256: Some(format!("{:x}", stderr.hash.clone().finalize())),
            ordered_input_closed: closed,
            descendants_quiescent: false,
        };
        self.emit(Self::phase(stage), Event::Settled, None)
    }
    pub(super) fn summary(&self) -> Value {
        let s = self.inner.borrow();
        json!({"version":1,"runId":self.run_id,"evidenceDevice":self.evidence.identity.0,
            "evidenceInode":self.evidence.identity.1,"attemptedRecords":s.attempted,
            "lastPublishedSequence":s.last_sequence,"lastPublishedSha256":s.last_hash,
            "lastEnteredPhase":s.last_entered,"lastObservedPhase":s.phase,"lastCompletedPhase":s.last_completed,"failure":s.failure,
            "publicationComplete":s.publication_complete,"processes":s.processes,
            "processesAreObservationsThroughRecordedBoundary":true,"absenceProvesNoSpawn":false,
            "descendantQuiescenceVerified":false})
    }
}
