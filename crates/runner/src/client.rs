//! Trusted parent endpoint. A correlated process observation is not authority,
//! containment, validated effects, or permission to release a workspace writer.
use crate::directory::HeldDirectory;
use crate::protocol::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{
    collections::VecDeque,
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, BorrowedFd},
        unix::process::CommandExt,
    },
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use thiserror::Error;

pub const MAX_CLIENT_POLL: Duration = Duration::from_secs(1);
const STARTUP_TIMEOUT: Duration = Duration::from_secs(5);
const WRITE_TIMEOUT: Duration = Duration::from_millis(200);
const FINISH_TIMEOUT: Duration = Duration::from_secs(2);
const TICK: Duration = Duration::from_millis(2);

/// Fixed categories deliberately exclude commands, environment, paths and raw
/// helper diagnostics. Any transport failure after launch can have effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ClientError {
    #[error("Invalid runner launch configuration")]
    InvalidLaunch,
    #[error("Unable to start runner helper")]
    LaunchFailed,
    #[error("Runner private channel failed")]
    ChannelFailed,
    #[error("Runner private channel exceeded its write deadline")]
    WriteTimeout,
    #[error("Runner result protocol is invalid")]
    ProtocolViolation,
    #[error("Runner did not start within its deadline")]
    StartupTimeout,
    #[error("Runner did not finish within its deadline")]
    FinishTimeout,
    #[error("Runner helper exited unsuccessfully")]
    HelperFailed,
    #[error("Runner poll exceeds the one-second limit")]
    InvalidPollTimeout,
    #[error("Runner client is closed")]
    Closed,
    #[error("Runner input is unavailable or exceeds its bound")]
    InvalidInput,
    #[error("Runner input queue is full")]
    InputBackpressure,
    #[error("Runner result queue is full")]
    OutputBackpressure,
}

#[derive(Debug)]
pub enum ClientPoll {
    Pending,
    /// Process spawn only; this does not acknowledge a durable action result.
    Started {
        process_id: u32,
    },
    Output {
        sequence: u64,
        stream: OutputStream,
        bytes: Vec<u8>,
    },
    InputWritten {
        sequence: u64,
        control_sequence: u64,
        byte_count: usize,
    },
    InputClosed {
        sequence: u64,
        control_sequence: u64,
    },
    /// Returned once, only after a valid terminal frame, EOF and helper exit 0.
    Terminal(Box<TerminalObservation>),
}

/// One helper and one immutable action, with no background heartbeats. The
/// caller must keep polling (or cancel) while its core authority remains valid.
/// Dropping or failing the client closes its private pipes and requests cleanup.
/// Neither cleanup nor a successful terminal proves descendant quiescence.
pub struct RunnerClient {
    child: Child,
    input: Option<ChildStdin>,
    output: Option<ChildStdout>,
    binding: RunnerBinding,
    launch_spec: RunnerLaunch,
    directory_identity: Option<RunnerDirectoryIdentity>,
    poll_called: bool,
    max_output_bytes: usize,
    heartbeat_timeout: Duration,
    heartbeat_interval: Duration,
    max_runtime: Duration,
    started_deadline: Instant,
    absolute_deadline: Instant,
    approval_runtime_deadline: Instant,
    last_control_sent: Instant,
    sequence: u64,
    pending_write: Option<PendingWrite>,
    pending_bytes: Vec<u8>,
    process_id: Option<u32>,
    started_delivered: bool,
    terminal: Option<TerminalObservation>,
    finish_deadline: Option<Instant>,
    cancel_requested: bool,
    stop_sent: bool,
    eof: bool,
    reaped: bool,
    closed: bool,
    io_mode: RunnerIoMode,
    events: VecDeque<ClientPoll>,
    event_bytes: usize,
    stream: StreamObservation,
    pending_inputs: VecDeque<(u64, Option<usize>)>,
    sent_input_bytes: u64,
    pending_input_bytes: usize,
    input_close_requested: bool,
    stream_capture_stdout: Vec<u8>,
    stream_capture_stderr: Vec<u8>,
}

struct PendingWrite {
    bytes: Vec<u8>,
    offset: usize,
    deadline: Instant,
    is_stop: bool,
    heartbeat: bool,
}

impl RunnerClient {
    /// The caller supplies its trusted packaged helper path. This validates the
    /// protocol, not helper authenticity or a durable execution permit. No
    /// provider credentials or parent environment are inherited by the helper.
    pub fn launch(helper_path: &Path, launch: RunnerLaunch) -> Result<Self, ClientError> {
        Self::launch_inner(helper_path, launch, None)
    }

    /// Anchor the actual provider cwd to a borrowed directory object. The caller
    /// retains managed-volume ownership and must validate current authority.
    /// This provides no filesystem confinement or permission to execute.
    pub fn launch_anchored(
        helper_path: &Path,
        launch: RunnerLaunch,
        directory: BorrowedFd<'_>,
    ) -> Result<Self, ClientError> {
        launch.validate().map_err(|_| ClientError::InvalidLaunch)?;
        let held = HeldDirectory::for_launch(directory, &launch.command.working_directory)
            .map_err(|_| ClientError::InvalidLaunch)?;
        Self::launch_inner(helper_path, launch, Some(held))
    }

    fn launch_inner(
        helper_path: &Path,
        launch: RunnerLaunch,
        directory: Option<HeldDirectory>,
    ) -> Result<Self, ClientError> {
        // Legacy callers still stop/drop the original failed owner here.
        Self::launch_inner_retained(helper_path, launch, directory)
            .map_err(|(error, _original_owner)| error)
    }

    /// Retains the actual client after every post-spawn setup failure. `None`
    /// means spawn returned no Child; it is not proof about arbitrary descendants.
    /// A returned owner is already fenced and offers no retry of launch/setup.
    pub fn launch_anchored_retained(
        helper_path: &Path,
        launch: RunnerLaunch,
        directory: BorrowedFd<'_>,
    ) -> Result<Self, (ClientError, Option<Box<Self>>)> {
        launch
            .validate()
            .map_err(|_| (ClientError::InvalidLaunch, None))?;
        let held = HeldDirectory::for_launch(directory, &launch.command.working_directory)
            .map_err(|_| (ClientError::InvalidLaunch, None))?;
        Self::launch_inner_retained(helper_path, launch, Some(held))
    }

    fn launch_inner_retained(
        helper_path: &Path,
        launch: RunnerLaunch,
        directory: Option<HeldDirectory>,
    ) -> Result<Self, (ClientError, Option<Box<Self>>)> {
        launch
            .validate()
            .map_err(|_| (ClientError::InvalidLaunch, None))?;
        if !helper_path.is_absolute() {
            return Err((ClientError::InvalidLaunch, None));
        }
        let start = match directory.as_ref() {
            Some(directory) => ControlFrame::StartAnchored {
                launch: launch.clone(),
                directory: directory.descriptor(),
            },
            None => ControlFrame::Start {
                launch: launch.clone(),
            },
        };
        let bytes = encode_control(&start).map_err(|_| (ClientError::InvalidLaunch, None))?;
        let now = Instant::now();
        // Conservatively starts before helper/provider setup. Approval waiting
        // must not borrow startup or shutdown grace from the watchdog.
        let approval_runtime_deadline = now
            .checked_add(Duration::from_millis(launch.policy.max_runtime_ms))
            .ok_or((ClientError::InvalidLaunch, None))?;
        let mut command = Command::new(helper_path);
        command
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0);
        if let Some(directory) = directory.as_ref() {
            let fd = directory.fd().as_raw_fd();
            // Only the child copy is inheritable. The owned duplicate is alive
            // until spawn returns and cannot collide with subsequently allocated
            // stdio/error pipes. Never change descriptor flags in the parent.
            unsafe {
                command.pre_exec(move || {
                    let flags = libc::fcntl(fd, libc::F_GETFD);
                    if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        let mut child = command
            .spawn()
            .map_err(|_| (ClientError::LaunchFailed, None))?;
        let mut client = Self {
            input: child.stdin.take(),
            output: child.stdout.take(),
            child,
            launch_spec: launch.clone(),
            directory_identity: directory.as_ref().map(|held| held.descriptor().identity),
            poll_called: false,
            binding: launch.binding,
            max_output_bytes: launch.policy.max_output_bytes,
            heartbeat_timeout: Duration::from_millis(launch.policy.heartbeat_timeout_ms),
            heartbeat_interval: Duration::from_millis(launch.policy.heartbeat_timeout_ms / 3),
            max_runtime: Duration::from_millis(launch.policy.max_runtime_ms),
            started_deadline: now + STARTUP_TIMEOUT,
            approval_runtime_deadline,
            absolute_deadline: now
                + STARTUP_TIMEOUT
                + Duration::from_millis(launch.policy.max_runtime_ms)
                + FINISH_TIMEOUT,
            last_control_sent: now,
            sequence: 0,
            pending_write: Some(PendingWrite {
                bytes,
                offset: 0,
                deadline: now + WRITE_TIMEOUT,
                is_stop: false,
                heartbeat: true,
            }),
            pending_bytes: Vec::new(),
            process_id: None,
            started_delivered: false,
            terminal: None,
            finish_deadline: None,
            cancel_requested: false,
            stop_sent: false,
            eof: false,
            reaped: false,
            closed: false,
            io_mode: launch.policy.io_mode,
            events: VecDeque::new(),
            event_bytes: 0,
            stream: StreamObservation::default(),
            pending_inputs: VecDeque::new(),
            sent_input_bytes: 0,
            pending_input_bytes: 0,
            input_close_requested: false,
            stream_capture_stdout: Vec::new(),
            stream_capture_stderr: Vec::new(),
        };
        #[cfg(test)]
        tests::fault_after_spawn(&mut client);
        let setup = (|| {
            nonblocking(client.input.as_ref().ok_or(ClientError::ChannelFailed)?)?;
            nonblocking(client.output.as_ref().ok_or(ClientError::ChannelFailed)?)?;
            while client.pending_write.is_some() {
                client.flush_control()?;
                if client.pending_write.is_some() {
                    thread::sleep(TICK);
                }
            }
            Ok(())
        })();
        if let Err(error) = setup {
            client.fail_closed();
            return Err((error, Some(Box::new(client))));
        }
        Ok(client)
    }

    pub fn binding(&self) -> &RunnerBinding {
        &self.binding
    }

    /// Exact immutable launch supplied to this helper. This records the request;
    /// callers must separately qualify the executable, environment and scope.
    pub fn launch_spec(&self) -> &RunnerLaunch {
        &self.launch_spec
    }

    /// Conservative remaining runtime for bounded core waiting. This starts at
    /// launch and never includes startup/finish grace or resets on observation.
    pub fn remaining_runtime(&self) -> Duration {
        self.approval_runtime_deadline
            .saturating_duration_since(Instant::now())
    }

    /// Present only when launch_anchored supplied an actual inherited cwd.
    pub fn directory_identity(&self) -> Option<&RunnerDirectoryIdentity> {
        self.directory_identity.as_ref()
    }

    /// An adapter must attach before any polling or explicit control operation,
    /// so it cannot silently miss a Started/input/output observation.
    pub fn is_fresh_transport(&self) -> bool {
        !self.poll_called && !self.closed && !self.cancel_requested && self.sequence == 0
    }

    /// Sends at most 16 KiB to the helper within 200 ms. The returned control
    /// sequence means only that the private control frame was written; wait
    /// for InputWritten to observe the child pipe write. This is not provider
    /// acceptance. A partial-write failure closes the whole client: never retry.
    pub fn write_input(&mut self, bytes: &[u8]) -> Result<u64, ClientError> {
        if bytes.is_empty() || bytes.len() > MAX_IO_CHUNK_BYTES {
            return Err(ClientError::InvalidInput);
        }
        self.send_input(Some(bytes))
    }

    /// Requests ordered EOF after preceding inputs. InputClosed observes the
    /// actual pipe close; no further inputs are permitted in this session.
    pub fn close_input(&mut self) -> Result<u64, ClientError> {
        self.send_input(None)
    }

    fn send_input(&mut self, bytes: Option<&[u8]>) -> Result<u64, ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if self.io_mode != RunnerIoMode::Duplex
            || self.process_id.is_none()
            || self.input_close_requested
            || self.cancel_requested
            || self.terminal.is_some()
            || self.input.is_none()
        {
            return Err(ClientError::InvalidInput);
        }
        let count = bytes.map_or(0, |bytes| bytes.len());
        // This refusal sends no bytes and can be retried after polling. It is
        // not an execution retry; an already sent frame is never sent again.
        if self.pending_inputs.len() >= MAX_PENDING_INPUT_FRAMES
            || self.pending_input_bytes.saturating_add(count) > MAX_PENDING_INPUT_BYTES
        {
            return Err(ClientError::InputBackpressure);
        }
        let result = (|| {
            let deadline = Instant::now() + WRITE_TIMEOUT;
            self.check_deadlines()?;
            self.service_control()?;
            while self.pending_write.is_some() {
                self.check_deadlines()?;
                if Instant::now() >= deadline {
                    return Err(ClientError::WriteTimeout);
                }
                self.read_results()?;
                if self.terminal.is_some() {
                    return Err(ClientError::Closed);
                }
                self.service_control()?;
                thread::sleep(TICK);
            }
            if self.input.is_none() || self.terminal.is_some() {
                return Err(ClientError::Closed);
            }
            self.sequence = self
                .sequence
                .checked_add(1)
                .ok_or(ClientError::ProtocolViolation)?;
            let sequence = self.sequence;
            let frame = if let Some(bytes) = bytes {
                ControlFrame::Input {
                    binding: self.binding.clone(),
                    sequence,
                    bytes_base64: STANDARD.encode(bytes),
                }
            } else {
                ControlFrame::CloseInput {
                    binding: self.binding.clone(),
                    sequence,
                }
            };
            self.pending_inputs
                .push_back((sequence, bytes.map(|bytes| bytes.len())));
            self.pending_input_bytes += count;
            self.sent_input_bytes = self
                .sent_input_bytes
                .checked_add(count as u64)
                .ok_or(ClientError::ProtocolViolation)?;
            self.input_close_requested = bytes.is_none();
            self.pending_write = Some(PendingWrite {
                bytes: encode_control(&frame).map_err(|_| ClientError::ProtocolViolation)?,
                offset: 0,
                deadline: Instant::now() + WRITE_TIMEOUT.min(self.heartbeat_interval),
                is_stop: false,
                heartbeat: false,
            });
            while self.pending_write.is_some() {
                self.check_deadlines()?;
                if Instant::now() >= deadline {
                    return Err(ClientError::WriteTimeout);
                }
                self.read_results()?;
                if self.terminal.is_some() {
                    return Err(ClientError::Closed);
                }
                self.service_control()?;
                if self.pending_write.is_some() {
                    thread::sleep(TICK);
                }
            }
            if self.input.is_none() {
                return Err(ClientError::Closed);
            }
            Ok(sequence)
        })();
        if result.is_err() {
            self.fail_closed();
        }
        result
    }

    /// Services results and heartbeats for at most `timeout` (0–1 second).
    /// The caller must return before the configured heartbeat timeout between
    /// calls; time spent inside poll is serviced automatically. Once that gap
    /// expires this client closes control, even if a stalled helper resumes.
    pub fn poll(&mut self, timeout: Duration) -> Result<ClientPoll, ClientError> {
        self.poll_called = true;
        if self.closed {
            return Err(ClientError::Closed);
        }
        if timeout > MAX_CLIENT_POLL {
            self.fail_closed();
            return Err(ClientError::InvalidPollTimeout);
        }
        let result = self.poll_inner(timeout);
        if result.is_err() {
            self.fail_closed();
        }
        result
    }

    /// Requests an explicit stop with the original binding and a fresh sequence.
    /// Bounded to 200 ms, retaining any read results for the next `poll`. The
    /// caller must poll for a terminal observation; this method proves no stop.
    pub fn cancel(&mut self) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Closed);
        }
        if self.cancel_requested {
            return Ok(());
        }
        self.cancel_requested = true;
        self.finish_deadline
            .get_or_insert(Instant::now() + FINISH_TIMEOUT);
        let deadline = Instant::now() + WRITE_TIMEOUT;
        let result = (|| loop {
            self.check_deadlines()?;
            self.read_results()?;
            if self.terminal.is_some() || self.stop_sent || self.input.is_none() {
                return Ok(());
            }
            self.service_control()?;
            if self.stop_sent {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(ClientError::WriteTimeout);
            }
            thread::sleep(TICK);
        })();
        if result.is_err() {
            self.fail_closed();
        }
        result
    }

    fn poll_inner(&mut self, timeout: Duration) -> Result<ClientPoll, ClientError> {
        let deadline = Instant::now() + timeout;
        loop {
            self.check_deadlines()?;
            self.read_results()?;
            self.check_deadlines()?;
            self.service_control()?;
            if !self.started_delivered {
                if let Some(process_id) = self.process_id {
                    self.started_delivered = true;
                    return Ok(ClientPoll::Started { process_id });
                }
            }
            if let Some(event) = self.events.pop_front() {
                if let ClientPoll::Output { bytes, .. } = &event {
                    self.event_bytes -= bytes.len();
                }
                return Ok(event);
            }
            if self.eof {
                if let Some(status) = self
                    .child
                    .try_wait()
                    .map_err(|_| ClientError::ChannelFailed)?
                {
                    self.reaped = true;
                    if !status.success() {
                        return Err(ClientError::HelperFailed);
                    }
                    let terminal = self.terminal.take().ok_or(ClientError::ProtocolViolation)?;
                    self.input.take();
                    self.output.take();
                    self.closed = true;
                    return Ok(ClientPoll::Terminal(Box::new(terminal)));
                }
            }
            if Instant::now() >= deadline {
                return Ok(ClientPoll::Pending);
            }
            thread::sleep(TICK.min(deadline.saturating_duration_since(Instant::now())));
        }
    }

    fn read_results(&mut self) -> Result<(), ClientError> {
        if self.eof || !self.events.is_empty() {
            return Ok(());
        }
        let mut bytes = [0; 8192];
        // Stop reading once an observation is available. Poll consumers apply
        // backpressure rather than reading faster than events can be delivered.
        for _ in 0..34 {
            let result = self
                .output
                .as_mut()
                .ok_or(ClientError::ChannelFailed)?
                .read(&mut bytes);
            match result {
                Ok(0) => {
                    if !self.pending_bytes.is_empty() || self.terminal.is_none() {
                        return Err(ClientError::ProtocolViolation);
                    }
                    self.eof = true;
                    return Ok(());
                }
                Ok(count) => {
                    self.decode_results(&bytes[..count])?;
                    if !self.events.is_empty() {
                        return Ok(());
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(ClientError::ChannelFailed),
            }
        }
        Ok(())
    }

    fn decode_results(&mut self, bytes: &[u8]) -> Result<(), ClientError> {
        for part in bytes.split_inclusive(|byte| *byte == b'\n') {
            // Even a partial byte after a terminal is a protocol violation.
            if self.terminal.is_some() {
                return Err(ClientError::ProtocolViolation);
            }
            let terminated = part.last() == Some(&b'\n');
            let content = if terminated {
                &part[..part.len() - 1]
            } else {
                part
            };
            if self.pending_bytes.len().saturating_add(content.len()) > MAX_RESULT_FRAME_BYTES {
                return Err(ClientError::ProtocolViolation);
            }
            self.pending_bytes.extend_from_slice(content);
            if terminated {
                let frame: ResultFrame = serde_json::from_slice(&self.pending_bytes)
                    .map_err(|_| ClientError::ProtocolViolation)?;
                self.pending_bytes.clear();
                self.accept_result(frame)?;
            }
        }
        Ok(())
    }

    fn accept_result(&mut self, frame: ResultFrame) -> Result<(), ClientError> {
        match frame {
            ResultFrame::Started {
                binding,
                process_id,
            } => {
                if binding != self.binding
                    || self.process_id.is_some()
                    || process_id == 0
                    || process_id > i32::MAX as u32
                {
                    return Err(ClientError::ProtocolViolation);
                }
                self.process_id = Some(process_id);
                self.absolute_deadline = self
                    .absolute_deadline
                    .min(Instant::now() + self.max_runtime + FINISH_TIMEOUT);
            }
            ResultFrame::Terminal { observation } => {
                self.validate_terminal(&observation)?;
                self.terminal = Some(observation);
                self.finish_deadline
                    .get_or_insert(Instant::now() + FINISH_TIMEOUT);
            }
            ResultFrame::Output {
                binding,
                sequence,
                stream,
                bytes_base64,
            } => {
                self.validate_stream_frame(&binding, sequence)?;
                let bytes = STANDARD
                    .decode(bytes_base64)
                    .map_err(|_| ClientError::ProtocolViolation)?;
                if bytes.is_empty() || bytes.len() > MAX_IO_CHUNK_BYTES {
                    return Err(ClientError::ProtocolViolation);
                }
                let keep = bytes.len().min(self.max_output_bytes.saturating_sub(
                    self.stream_capture_stdout.len() + self.stream_capture_stderr.len(),
                ));
                match stream {
                    OutputStream::Stdout => {
                        self.stream_capture_stdout.extend_from_slice(&bytes[..keep])
                    }
                    OutputStream::Stderr => {
                        self.stream_capture_stderr.extend_from_slice(&bytes[..keep])
                    }
                }
                let total = match stream {
                    OutputStream::Stdout => &mut self.stream.stdout_bytes,
                    OutputStream::Stderr => &mut self.stream.stderr_bytes,
                };
                *total = total
                    .checked_add(bytes.len() as u64)
                    .ok_or(ClientError::ProtocolViolation)?;
                self.queue_event(ClientPoll::Output {
                    sequence,
                    stream,
                    bytes,
                })?;
                self.stream.last_sequence = sequence;
            }
            ResultFrame::InputWritten {
                binding,
                sequence,
                control_sequence,
                byte_count,
            } => {
                self.validate_stream_frame(&binding, sequence)?;
                if self.pending_inputs.front() != Some(&(control_sequence, Some(byte_count)))
                    || byte_count == 0
                    || byte_count > MAX_IO_CHUNK_BYTES
                    || self.stream.input_closed
                {
                    return Err(ClientError::ProtocolViolation);
                }
                self.pending_inputs.pop_front();
                self.pending_input_bytes -= byte_count;
                self.stream.input_bytes = self
                    .stream
                    .input_bytes
                    .checked_add(byte_count as u64)
                    .ok_or(ClientError::ProtocolViolation)?;
                self.queue_event(ClientPoll::InputWritten {
                    sequence,
                    control_sequence,
                    byte_count,
                })?;
                self.stream.last_sequence = sequence;
            }
            ResultFrame::InputClosed {
                binding,
                sequence,
                control_sequence,
            } => {
                self.validate_stream_frame(&binding, sequence)?;
                if self.pending_inputs.front() != Some(&(control_sequence, None))
                    || self.stream.input_closed
                {
                    return Err(ClientError::ProtocolViolation);
                }
                self.pending_inputs.pop_front();
                self.stream.input_closed = true;
                self.queue_event(ClientPoll::InputClosed {
                    sequence,
                    control_sequence,
                })?;
                self.stream.last_sequence = sequence;
            }
        }
        Ok(())
    }

    fn validate_stream_frame(
        &self,
        binding: &RunnerBinding,
        sequence: u64,
    ) -> Result<(), ClientError> {
        if self.io_mode != RunnerIoMode::Duplex
            || self.process_id.is_none()
            || binding != &self.binding
            || self.stream.last_sequence.checked_add(1) != Some(sequence)
        {
            Err(ClientError::ProtocolViolation)
        } else {
            Ok(())
        }
    }

    fn queue_event(&mut self, event: ClientPoll) -> Result<(), ClientError> {
        let count = match &event {
            ClientPoll::Output { bytes, .. } => bytes.len(),
            _ => 0,
        };
        if self.events.len() >= MAX_PENDING_RESULT_FRAMES
            || self.event_bytes.saturating_add(count) > MAX_PENDING_RESULT_BYTES
        {
            return Err(ClientError::OutputBackpressure);
        }
        self.event_bytes += count;
        self.events.push_back(event);
        Ok(())
    }

    fn validate_terminal(&self, result: &TerminalObservation) -> Result<(), ClientError> {
        let invalid = ClientError::ProtocolViolation;
        match (self.io_mode, &result.stream) {
            (RunnerIoMode::TerminalCapture, None) => {}
            (RunnerIoMode::Duplex, Some(stream)) => {
                if stream.last_sequence != self.stream.last_sequence
                    || stream.stdout_bytes < self.stream.stdout_bytes
                    || stream.stderr_bytes < self.stream.stderr_bytes
                    || stream.input_bytes < self.stream.input_bytes
                    || stream.input_bytes > self.sent_input_bytes
                    || stream.input_closed != self.stream.input_closed
                    || (stream.complete
                        && (stream.stdout_bytes != self.stream.stdout_bytes
                            || stream.stderr_bytes != self.stream.stderr_bytes))
                    || (self.process_id.is_none() && (stream != &StreamObservation::default()))
                    || (result.reason == StopReason::ProcessExited && !stream.complete)
                {
                    return Err(invalid);
                }
            }
            _ => return Err(invalid),
        }
        if result.binding.as_ref() != Some(&self.binding)
            || result.process_id != self.process_id
            || result.descendant_quiescence_verified
            || result.workspace_reconciled
            || (result.exit_code.is_some() && result.signal.is_some())
            || result
                .exit_code
                .is_some_and(|code| !(0..=255).contains(&code))
            || result
                .signal
                .is_some_and(|signal| signal <= 0 || signal > 127)
            || result.reason == StopReason::StartupExpired
        {
            return Err(invalid);
        }
        let stdout = STANDARD
            .decode(&result.output.stdout_base64)
            .map_err(|_| invalid)?;
        let stderr = STANDARD
            .decode(&result.output.stderr_base64)
            .map_err(|_| invalid)?;
        if let Some(stream) = &result.stream {
            if stream.complete {
                let total = stream
                    .stdout_bytes
                    .checked_add(stream.stderr_bytes)
                    .ok_or(invalid)?;
                let discarded = total
                    .checked_sub((stdout.len() + stderr.len()) as u64)
                    .ok_or(invalid)?;
                if stdout != self.stream_capture_stdout
                    || stderr != self.stream_capture_stderr
                    || result.output.discarded_bytes != discarded
                    || result.output.capture_complete != (discarded == 0)
                {
                    return Err(invalid);
                }
            }
        }
        if stdout.len().saturating_add(stderr.len()) > self.max_output_bytes
            || (result.output.capture_complete && result.output.discarded_bytes > 0)
        {
            return Err(invalid);
        }
        if self.process_id.is_some() {
            if result.effect_outcome != EffectOutcome::Unknown
                || result.cleanup == CleanupObservation::NotNeeded
                || result.reason == StopReason::SpawnFailed
                || (result.cleanup == CleanupObservation::ProcessGroupStopCompleted
                    && result.exit_code.is_none()
                    && result.signal.is_none())
                || (result.cleanup == CleanupObservation::Unknown
                    && (result.exit_code.is_some()
                        || result.signal.is_some()
                        || !stdout.is_empty()
                        || !stderr.is_empty()
                        || result.output.discarded_bytes != 0
                        || result.output.capture_complete))
            {
                return Err(invalid);
            }
        } else {
            if result.exit_code.is_some()
                || result.signal.is_some()
                || !stdout.is_empty()
                || !stderr.is_empty()
                || result.output.discarded_bytes != 0
                || result.output.capture_complete
                || matches!(
                    result.reason,
                    StopReason::ProcessExited | StopReason::RuntimeExpired
                )
            {
                return Err(invalid);
            }
            let expected = if result.reason == StopReason::SpawnFailed {
                (EffectOutcome::Unknown, CleanupObservation::Unknown)
            } else {
                (EffectOutcome::NotExecuted, CleanupObservation::NotNeeded)
            };
            if (result.effect_outcome, result.cleanup) != expected {
                return Err(invalid);
            }
        }
        Ok(())
    }

    fn service_control(&mut self) -> Result<(), ClientError> {
        if self.terminal.is_some() || self.eof || self.input.is_none() || self.stop_sent {
            return Ok(());
        }
        let now = Instant::now();
        if now.duration_since(self.last_control_sent) >= self.heartbeat_timeout {
            self.input.take();
            self.pending_write.take();
            self.finish_deadline.get_or_insert(now + FINISH_TIMEOUT);
            return Ok(());
        }
        if self.pending_write.is_none()
            && (self.cancel_requested
                || now.duration_since(self.last_control_sent) >= self.heartbeat_interval)
        {
            self.sequence = self
                .sequence
                .checked_add(1)
                .ok_or(ClientError::ProtocolViolation)?;
            let frame = if self.cancel_requested {
                ControlFrame::Stop {
                    binding: self.binding.clone(),
                    sequence: self.sequence,
                }
            } else {
                ControlFrame::Heartbeat {
                    binding: self.binding.clone(),
                    sequence: self.sequence,
                }
            };
            self.pending_write = Some(PendingWrite {
                bytes: encode_control(&frame).map_err(|_| ClientError::ProtocolViolation)?,
                offset: 0,
                deadline: now + WRITE_TIMEOUT.min(self.heartbeat_interval),
                is_stop: self.cancel_requested,
                heartbeat: !self.cancel_requested,
            });
        }
        self.flush_control()
    }

    fn flush_control(&mut self) -> Result<(), ClientError> {
        let Some(pending) = self.pending_write.as_mut() else {
            return Ok(());
        };
        if Instant::now() >= pending.deadline {
            return Err(ClientError::WriteTimeout);
        }
        for _ in 0..16 {
            let result = self
                .input
                .as_mut()
                .ok_or(ClientError::ChannelFailed)?
                .write(&pending.bytes[pending.offset..]);
            match result {
                Ok(0) => return Err(ClientError::ChannelFailed),
                Ok(count) => pending.offset += count,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error)
                    if error.kind() == io::ErrorKind::BrokenPipe
                        && (pending.is_stop || (pending.heartbeat && self.sequence != 0)) =>
                {
                    // A helper can close control after the child exits while
                    // valid observations are still buffered on its result pipe.
                    // Stop sending, but preserve those observations for normal
                    // binding/stream/terminal/EOF/exit validation. This is never
                    // allowed for an Input or CloseInput write: partial model
                    // input remains a fatal, non-retryable uncertainty.
                    // Start also initializes the heartbeat clock, but sequence
                    // zero is launch input and must retain fatal write errors.
                    self.input.take();
                    self.pending_write.take();
                    self.cancel_requested = true;
                    self.finish_deadline
                        .get_or_insert(Instant::now() + FINISH_TIMEOUT);
                    return Ok(());
                }
                Err(_) => return Err(ClientError::ChannelFailed),
            }
            if pending.offset == pending.bytes.len() {
                if pending.heartbeat {
                    self.last_control_sent = Instant::now();
                }
                self.stop_sent = pending.is_stop;
                self.pending_write.take();
                return Ok(());
            }
        }
        Ok(())
    }

    fn check_deadlines(&self) -> Result<(), ClientError> {
        let now = Instant::now();
        if now >= self.absolute_deadline || self.finish_deadline.is_some_and(|end| now >= end) {
            return Err(ClientError::FinishTimeout);
        }
        if self.process_id.is_none() && self.terminal.is_none() && now >= self.started_deadline {
            return Err(ClientError::StartupTimeout);
        }
        Ok(())
    }

    fn fail_closed(&mut self) {
        self.input.take();
        self.output.take();
        self.pending_write.take();
        self.terminal.take();
        self.pending_bytes.clear();
        self.events.clear();
        self.pending_inputs.clear();
        self.stream_capture_stdout.fill(0);
        self.stream_capture_stderr.fill(0);
        self.stream_capture_stdout.clear();
        self.stream_capture_stderr.clear();
        self.closed = true;
    }
}

impl Drop for RunnerClient {
    fn drop(&mut self) {
        self.input.take();
        self.output.take();
        if self.reaped {
            return;
        }
        // Let the watchdog close its action group first. Never wait() without a
        // deadline: SIGKILL cannot force uninterruptible kernel work to finish.
        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) if Instant::now() < deadline => thread::sleep(TICK),
                Ok(None) => break,
                // If another reaper or an OS error invalidated our child
                // observation, do not signal an uncertain numeric PID.
                Err(_) => return,
            }
        }
        let _ = self.child.kill();
        let deadline = Instant::now() + Duration::from_millis(250);
        while Instant::now() < deadline {
            match self.child.try_wait() {
                Ok(Some(_)) | Err(_) => return,
                Ok(None) => thread::sleep(TICK),
            }
        }
        // No cleanup proof is emitted. A stuck helper remains an unresolved
        // external action for the durable core's containment/recovery policy.
    }
}

fn nonblocking(pipe: &impl AsRawFd) -> Result<(), ClientError> {
    let fd = pipe.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        Err(ClientError::ChannelFailed)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn closed_control_during_start_is_a_fatal_launch_write_error() {
        let launch = RunnerLaunch {
            protocol_version: PROTOCOL_VERSION,
            binding: RunnerBinding {
                core_instance: Uuid::new_v4(),
                core_generation: 1,
                run_id: Uuid::new_v4(),
                action_id: Uuid::new_v4(),
                dispatch_id: Uuid::new_v4(),
                runner_instance: Uuid::new_v4(),
                scope: RunnerScope::ProjectWriter { generation: 1 },
                authority_digest: "a".repeat(64),
            },
            command: RunnerCommand {
                program: "/bin/true".into(),
                arguments: vec![],
                working_directory: "/".into(),
                environment: Default::default(),
            },
            policy: RunnerPolicy {
                heartbeat_timeout_ms: 500,
                max_runtime_ms: 5_000,
                stop_grace_ms: 50,
                max_output_bytes: MAX_CAPTURE_BYTES,
                io_mode: RunnerIoMode::TerminalCapture,
            },
        };
        // A system cat process supplies a real pipe without executing a provider
        // or needing timed shell fixtures. Reap it before exercising the write
        // boundary, so EPIPE is deterministic even on large-pipe kernels.
        let mut client = RunnerClient::launch(Path::new("/bin/cat"), launch.clone()).unwrap();
        client.child.kill().unwrap();
        client.child.wait().unwrap();
        client.reaped = true;
        client.pending_write = Some(PendingWrite {
            bytes: encode_control(&ControlFrame::Start { launch }).unwrap(),
            offset: 0,
            deadline: Instant::now() + WRITE_TIMEOUT,
            is_stop: false,
            heartbeat: true,
        });
        assert_eq!(client.flush_control(), Err(ClientError::ChannelFailed));
        assert!(!client.cancel_requested);
        assert!(client.finish_deadline.is_none());
    }
    thread_local! {
        static PIPE_FAULT: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
        static SPAWNED_HELPER: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
    }
    struct PipeFault;
    impl PipeFault {
        fn install(input: bool) -> Self {
            assert!(PIPE_FAULT.replace(Some(input)).is_none());
            SPAWNED_HELPER.set(None);
            Self
        }
    }
    impl Drop for PipeFault {
        fn drop(&mut self) {
            PIPE_FAULT.set(None);
            SPAWNED_HELPER.set(None);
        }
    }
    pub(super) fn fault_after_spawn(client: &mut RunnerClient) {
        if let Some(input) = PIPE_FAULT.take() {
            SPAWNED_HELPER.set(Some(client.child.id()));
            if input {
                client.input.take();
            } else {
                client.output.take();
            }
        }
    }
    fn retained_fixture_launch(root: &Path) -> RunnerLaunch {
        RunnerLaunch {
            protocol_version: PROTOCOL_VERSION,
            binding: RunnerBinding {
                core_instance: Uuid::new_v4(),
                core_generation: 1,
                run_id: Uuid::new_v4(),
                action_id: Uuid::new_v4(),
                dispatch_id: Uuid::new_v4(),
                runner_instance: Uuid::new_v4(),
                scope: RunnerScope::Supervisor { generation: 1 },
                authority_digest: "a".repeat(64),
            },
            command: RunnerCommand {
                program: "/bin/true".into(),
                arguments: vec![],
                working_directory: root.into(),
                environment: Default::default(),
            },
            policy: RunnerPolicy {
                heartbeat_timeout_ms: 500,
                max_runtime_ms: 5000,
                stop_grace_ms: 50,
                max_output_bytes: MAX_CAPTURE_BYTES,
                io_mode: RunnerIoMode::Duplex,
            },
        }
    }
    #[test]
    fn retained_launch_pipe_failures_return_original_child_and_directory_without_cleanup_proof() {
        use std::os::{fd::AsFd, unix::fs::MetadataExt};
        for input in [true, false] {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path().canonicalize().unwrap();
            let held = std::fs::File::open(&root).unwrap();
            let launch = retained_fixture_launch(&root);
            let _fault = PipeFault::install(input);
            let (error, owner) = match RunnerClient::launch_anchored_retained(
                Path::new("/bin/cat"),
                launch.clone(),
                held.as_fd(),
            ) {
                Err(pair) => pair,
                Ok(_) => panic!("fault must fail setup"),
            };
            assert_eq!(error, ClientError::ChannelFailed);
            let mut owner = owner.expect("actual Child exists before injected pipe loss");
            assert_eq!(Some(owner.child.id()), SPAWNED_HELPER.get());
            assert_eq!(owner.binding(), &launch.binding);
            assert_eq!(
                serde_json::to_value(owner.launch_spec()).unwrap(),
                serde_json::to_value(&launch).unwrap()
            );
            let identity = owner.directory_identity().unwrap();
            assert_eq!(identity.device, held.metadata().unwrap().dev());
            assert_eq!(identity.inode, held.metadata().unwrap().ino());
            assert!(owner.closed && owner.terminal.is_none());
            assert!(owner.process_id.is_none());
            assert_eq!(owner.poll(Duration::ZERO).unwrap_err(), ClientError::Closed);
            // Cleanup concerns only this fixture's actual held /bin/cat Child.
            // No effect/descendant reconciliation evidence is created.
            if owner.child.try_wait().unwrap().is_none() {
                owner.child.kill().unwrap();
            }
            let deadline = Instant::now() + Duration::from_secs(2);
            while owner.child.try_wait().unwrap().is_none() {
                assert!(Instant::now() < deadline, "fixture child did not reap");
                thread::sleep(TICK);
            }
            owner.reaped = true;
        }
    }
    #[test]
    fn retained_launch_pre_spawn_rejection_has_no_original_child() {
        use std::os::fd::AsFd;
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let held = std::fs::File::open(&root).unwrap();
        for invalid in [true, false] {
            let _fault = PipeFault::install(true);
            let mut launch = retained_fixture_launch(&root);
            if invalid {
                launch.binding.core_generation = 0;
            }
            let nonexistent = root.join("no-helper");
            let helper = if invalid {
                Path::new("/bin/cat")
            } else {
                nonexistent.as_path()
            };
            let (error, owner) =
                match RunnerClient::launch_anchored_retained(helper, launch, held.as_fd()) {
                    Err(pair) => pair,
                    Ok(_) => panic!("invalid fixture launched"),
                };
            assert_eq!(
                error,
                if invalid {
                    ClientError::InvalidLaunch
                } else {
                    ClientError::LaunchFailed
                }
            );
            assert!(owner.is_none());
            assert!(SPAWNED_HELPER.get().is_none());
        }
    }
    #[test]
    fn legacy_launch_pipe_failure_keeps_original_error_and_drops_original_helper() {
        use std::os::fd::AsFd;
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let held = std::fs::File::open(&root).unwrap();
        let _fault = PipeFault::install(false);
        let before = Instant::now();
        let result = RunnerClient::launch_anchored(
            Path::new("/bin/cat"),
            retained_fixture_launch(&root),
            held.as_fd(),
        );
        assert!(matches!(result, Err(ClientError::ChannelFailed)));
        let pid = SPAWNED_HELPER.get().expect("actual helper was spawned");
        assert!(before.elapsed() < Duration::from_secs(3));
        // Read-only check of the already dropped/reaped fixture's direct PID.
        assert_eq!(unsafe { libc::kill(pid as i32, 0) }, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
    }
}
