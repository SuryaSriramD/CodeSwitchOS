use crate::directory::HeldDirectory;
use crate::protocol::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use codeswitch_providers::runner::{CommandSpec, NativeRunner, OutputChunk, ProcessStream};
use std::{
    collections::VecDeque,
    io::{self, Read, Write},
    os::{fd::RawFd, unix::process::ExitStatusExt},
    thread,
    time::{Duration, Instant},
};

const STARTUP_TIMEOUT: Duration = Duration::from_secs(5);
const RESULT_FLUSH_TIMEOUT: Duration = Duration::from_millis(200);
// Once cleanup has returned, a large terminal capture may need several reads
// while the coordinator checks durable state. This window permits only final
// evidence delivery; it never services another action, input or heartbeat.
const TERMINAL_FLUSH_TIMEOUT: Duration = Duration::from_secs(1);
const POLL_INTERVAL: Duration = Duration::from_millis(3);
const INPUT_WRITE_TIMEOUT: Duration = Duration::from_secs(1);

/// Entry point for the isolated helper process only. Requires inherited pipe
/// descriptors 0/1, never opens a listening endpoint, and writes no diagnostics.
/// This must not be called inside the desktop process: it changes stdio flags.
pub fn serve_stdio() -> u8 {
    if configure_pipe(0).is_err() || configure_pipe(1).is_err() {
        return 2;
    }
    // A disappearing coordinator must produce EPIPE rather than kill this
    // watchdog before it cancels the owned process group.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    // Avoid stdio line buffering: the watchdog accounts for every partial write.
    let mut reader = Pipe(0);
    let mut writer = Pipe(1);
    let mut decoder = FrameDecoder::default();
    let mut output = ResultQueue::default();
    let mut session = Session::new();

    let reason = loop {
        if let Some(reason) = session.expired() {
            break reason;
        }
        let batch = read_control(&mut reader, &mut decoder);
        let (frames, eof) = match batch {
            Ok(batch) => batch,
            Err(_) => break StopReason::ProtocolViolation,
        };
        let mut stop = None;
        for frame in frames {
            match session.accept(frame) {
                Ok(Some(reason)) => {
                    stop = Some(reason);
                    break;
                }
                Ok(None) => {}
                Err(_) => {
                    stop = Some(StopReason::ProtocolViolation);
                    break;
                }
            }
        }
        if let Some(reason) = stop {
            break reason;
        }
        // Handle EOF before admission, even if the final read contained Start.
        if eof {
            break StopReason::ControlEof;
        }
        if !result_reader_present() {
            break StopReason::ResultChannelLost;
        }
        if output.flush(&mut writer).is_err() {
            break StopReason::ResultChannelLost;
        }

        if session.launch.is_some() && !session.spawn_attempted {
            match session.spawn() {
                Ok(frame) => {
                    if output.push(frame).is_err() {
                        break StopReason::InternalFailure;
                    }
                }
                Err(_) => break StopReason::SpawnFailed,
            }
        }
        if let Some(reason) = session.service_input(&mut output) {
            break reason;
        }
        if let Some(reason) = session.service_output(&mut output, &mut writer) {
            break reason;
        }
        // A blocked result channel cannot allow the action to keep running
        // without a working observer, including while child stdin is blocked.
        if output
            .oldest_age()
            .is_some_and(|age| age >= RESULT_FLUSH_TIMEOUT)
        {
            break StopReason::ResultChannelLost;
        }
        thread::sleep(POLL_INTERVAL);
    };

    // Cleanup precedes the terminal result. Even if stdout is closed or
    // permanently full, no pipe operation can defer child cleanup.
    let observation = session.finish(reason, &mut output, &mut writer);
    if output.push(ResultFrame::Terminal { observation }).is_err() {
        return 1;
    }
    let deadline = Instant::now() + TERMINAL_FLUSH_TIMEOUT;
    loop {
        if output.flush(&mut writer).is_err() {
            return 1;
        }
        if output.is_empty() {
            return 0;
        }
        if Instant::now() >= deadline {
            return 1;
        }
        thread::sleep(POLL_INTERVAL);
    }
}

struct Session {
    launch: Option<RunnerLaunch>,
    directory: Option<HeldDirectory>,
    runner: Option<NativeRunner>,
    spawn_attempted: bool,
    process_id: Option<u32>,
    created: Instant,
    last_heartbeat: Instant,
    last_sequence: u64,
    started: Option<Instant>,
    input: VecDeque<PendingInput>,
    pending_input_bytes: usize,
    input_close_requested: bool,
    stream: StreamObservation,
}

struct PendingInput {
    sequence: u64,
    bytes: Option<Vec<u8>>,
    offset: usize,
    queued_at: Instant,
}

impl Session {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            launch: None,
            directory: None,
            runner: None,
            spawn_attempted: false,
            process_id: None,
            created: now,
            last_heartbeat: now,
            last_sequence: 0,
            started: None,
            input: VecDeque::new(),
            pending_input_bytes: 0,
            input_close_requested: false,
            stream: StreamObservation::default(),
        }
    }

    fn expired(&self) -> Option<StopReason> {
        if let Some(launch) = &self.launch {
            if self.last_heartbeat.elapsed()
                >= Duration::from_millis(launch.policy.heartbeat_timeout_ms)
            {
                return Some(StopReason::HeartbeatExpired);
            }
            if self.started.is_some_and(|started| {
                started.elapsed() >= Duration::from_millis(launch.policy.max_runtime_ms)
            }) {
                return Some(StopReason::RuntimeExpired);
            }
        } else if self.created.elapsed() >= STARTUP_TIMEOUT {
            return Some(StopReason::StartupExpired);
        }
        None
    }

    fn accept(&mut self, frame: ControlFrame) -> Result<Option<StopReason>, ProtocolError> {
        match frame {
            ControlFrame::Start { launch } => {
                if self.launch.is_some() || self.spawn_attempted {
                    return Err(ProtocolError::Invalid);
                }
                launch.validate()?;
                self.launch = Some(launch);
                self.last_heartbeat = Instant::now();
                Ok(None)
            }
            ControlFrame::StartAnchored { launch, directory } => {
                if self.launch.is_some() || self.spawn_attempted {
                    return Err(ProtocolError::Invalid);
                }
                launch.validate()?;
                let directory =
                    HeldDirectory::from_inherited(directory, &launch.command.working_directory)
                        .map_err(|_| ProtocolError::Invalid)?;
                self.directory = Some(directory);
                self.launch = Some(launch);
                self.last_heartbeat = Instant::now();
                Ok(None)
            }
            ControlFrame::Heartbeat { binding, sequence } => {
                self.control_sequence(binding, sequence)?;
                self.last_heartbeat = Instant::now();
                Ok(None)
            }
            ControlFrame::Stop { binding, sequence } => {
                self.control_sequence(binding, sequence)?;
                Ok(Some(StopReason::StopRequested))
            }
            ControlFrame::Input {
                binding,
                sequence,
                bytes_base64,
            } => {
                self.control_sequence(binding, sequence)?;
                self.validate_input_state()?;
                let bytes = STANDARD
                    .decode(bytes_base64)
                    .map_err(|_| ProtocolError::Invalid)?;
                if bytes.is_empty() || bytes.len() > MAX_IO_CHUNK_BYTES {
                    return Err(ProtocolError::Invalid);
                }
                if self.pending_input_bytes.saturating_add(bytes.len()) > MAX_PENDING_INPUT_BYTES
                    || self.input.len() >= MAX_PENDING_INPUT_FRAMES
                {
                    return Ok(Some(StopReason::InputBackpressure));
                }
                self.pending_input_bytes += bytes.len();
                self.input.push_back(PendingInput {
                    sequence,
                    bytes: Some(bytes),
                    offset: 0,
                    queued_at: Instant::now(),
                });
                Ok(None)
            }
            ControlFrame::CloseInput { binding, sequence } => {
                self.control_sequence(binding, sequence)?;
                self.validate_input_state()?;
                if self.input.len() >= MAX_PENDING_INPUT_FRAMES {
                    return Ok(Some(StopReason::InputBackpressure));
                }
                self.input_close_requested = true;
                self.input.push_back(PendingInput {
                    sequence,
                    bytes: None,
                    offset: 0,
                    queued_at: Instant::now(),
                });
                Ok(None)
            }
        }
    }

    fn control_sequence(
        &mut self,
        binding: RunnerBinding,
        sequence: u64,
    ) -> Result<(), ProtocolError> {
        let launch = self.launch.as_ref().ok_or(ProtocolError::Invalid)?;
        if binding != launch.binding || self.last_sequence.checked_add(1) != Some(sequence) {
            return Err(ProtocolError::Invalid);
        }
        self.last_sequence = sequence;
        Ok(())
    }

    fn validate_input_state(&self) -> Result<(), ProtocolError> {
        if self.runner.is_none()
            || self.input_close_requested
            || self
                .launch
                .as_ref()
                .is_none_or(|launch| launch.policy.io_mode != RunnerIoMode::Duplex)
        {
            Err(ProtocolError::Invalid)
        } else {
            Ok(())
        }
    }

    fn service_input(&mut self, output: &mut ResultQueue) -> Option<StopReason> {
        let binding = self.launch.as_ref()?.binding.clone();
        let runner = self.runner.as_mut()?;
        for _ in 0..16 {
            let pending = self.input.front_mut()?;
            if pending.queued_at.elapsed() >= INPUT_WRITE_TIMEOUT {
                return Some(StopReason::InputBackpressure);
            }
            let next = match self.stream.last_sequence.checked_add(1) {
                Some(next) => next,
                None => return Some(StopReason::InternalFailure),
            };
            let frame = if let Some(bytes) = &pending.bytes {
                match runner.try_write_stdin(&bytes[pending.offset..]) {
                    Ok(0) => return Some(StopReason::InputClosed),
                    Ok(count) => {
                        pending.offset += count;
                        self.pending_input_bytes -= count;
                        self.stream.input_bytes =
                            match self.stream.input_bytes.checked_add(count as u64) {
                                Some(total) => total,
                                None => return Some(StopReason::InternalFailure),
                            };
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => return None,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => return Some(StopReason::InputClosed),
                }
                if pending.offset != bytes.len() {
                    continue;
                }
                ResultFrame::InputWritten {
                    binding: binding.clone(),
                    sequence: next,
                    control_sequence: pending.sequence,
                    byte_count: bytes.len(),
                }
            } else {
                runner.close_stdin();
                ResultFrame::InputClosed {
                    binding: binding.clone(),
                    sequence: next,
                    control_sequence: pending.sequence,
                }
            };
            if output.push(frame).is_err() {
                return Some(StopReason::OutputBackpressure);
            }
            if pending.bytes.is_none() {
                self.stream.input_closed = true;
            }
            self.stream.last_sequence = next;
            self.input.pop_front();
        }
        None
    }

    fn service_output(
        &mut self,
        output: &mut ResultQueue,
        writer: &mut impl Write,
    ) -> Option<StopReason> {
        let runner = self.runner.as_mut()?;
        let exited = match runner.poll() {
            Ok(status) => status.is_some(),
            Err(_) => return Some(StopReason::InternalFailure),
        };
        let binding = &self.launch.as_ref()?.binding;
        for chunk in runner.take_stream_chunks() {
            if push_chunk(binding, &mut self.stream, output, writer, chunk).is_err() {
                return Some(StopReason::OutputBackpressure);
            }
        }
        exited.then_some(StopReason::ProcessExited)
    }

    fn spawn(&mut self) -> io::Result<ResultFrame> {
        let launch = self.launch.as_ref().ok_or(io::ErrorKind::InvalidInput)?;
        if let Some(directory) = self.directory.as_ref() {
            directory.verify(&launch.command.working_directory)?;
        }
        self.spawn_attempted = true;
        self.started = Some(Instant::now());
        let command = CommandSpec {
            program: launch.command.program.clone(),
            args: launch.command.arguments.iter().map(Into::into).collect(),
            cwd: launch.command.working_directory.clone(),
            environment: launch
                .command
                .environment
                .iter()
                .map(|(key, value)| (key.into(), value.into()))
                .collect(),
            max_output_bytes: launch.policy.max_output_bytes,
        };
        let runner = match (launch.policy.io_mode, self.directory.as_ref()) {
            (RunnerIoMode::TerminalCapture, None) => NativeRunner::spawn(&command),
            (RunnerIoMode::Duplex, None) => NativeRunner::spawn_duplex(&command),
            (RunnerIoMode::TerminalCapture, Some(directory)) => {
                NativeRunner::spawn_in_directory(&command, directory.fd())
            }
            (RunnerIoMode::Duplex, Some(directory)) => {
                NativeRunner::spawn_duplex_in_directory(&command, directory.fd())
            }
        }?;
        let process_id = runner.id();
        self.process_id = Some(process_id);
        self.runner = Some(runner);
        Ok(ResultFrame::Started {
            binding: launch.binding.clone(),
            process_id,
        })
    }

    fn finish(
        mut self,
        reason: StopReason,
        output: &mut ResultQueue,
        writer: &mut impl Write,
    ) -> TerminalObservation {
        let mut observation = TerminalObservation {
            binding: self.launch.as_ref().map(|launch| launch.binding.clone()),
            reason,
            process_id: self.process_id,
            exit_code: None,
            signal: None,
            effect_outcome: if self.spawn_attempted {
                EffectOutcome::Unknown
            } else {
                EffectOutcome::NotExecuted
            },
            cleanup: if self.spawn_attempted {
                CleanupObservation::Unknown
            } else {
                CleanupObservation::NotNeeded
            },
            descendant_quiescence_verified: false,
            workspace_reconciled: false,
            output: CapturedBytes::default(),
            stream: self
                .launch
                .as_ref()
                .filter(|launch| launch.policy.io_mode == RunnerIoMode::Duplex)
                .map(|_| self.stream.clone()),
        };
        if let Some(runner) = self.runner.take() {
            let grace = self
                .launch
                .as_ref()
                .map_or(0, |launch| launch.policy.stop_grace_ms);
            let result = if observation.stream.is_some() {
                let binding = &self
                    .launch
                    .as_ref()
                    .expect("spawned session has a launch")
                    .binding;
                let mut sink = |chunk| push_chunk(binding, &mut self.stream, output, writer, chunk);
                if reason == StopReason::ProcessExited {
                    runner.finish_exited_with_stream(&mut sink)
                } else {
                    runner.stop_with_stream(Duration::from_millis(grace), &mut sink)
                }
            } else if reason == StopReason::ProcessExited {
                runner.wait(Duration::from_millis(100))
            } else {
                runner.stop(Duration::from_millis(grace))
            };
            if let Ok(mut result) = result {
                observation.cleanup = CleanupObservation::ProcessGroupStopCompleted;
                observation.exit_code = result.status.code();
                observation.signal = result.status.signal();
                observation.output = CapturedBytes {
                    stdout_base64: STANDARD.encode(&result.output.stdout),
                    stderr_base64: STANDARD.encode(&result.output.stderr),
                    discarded_bytes: result.output.discarded_bytes,
                    capture_complete: result.output.capture_complete,
                };
                if let Some(summary) = result.stream {
                    self.stream.complete = summary.complete
                        && self.stream.stdout_bytes == summary.stdout_bytes
                        && self.stream.stderr_bytes == summary.stderr_bytes;
                    // These are read-byte totals, including any bytes whose
                    // events could not be retained; false completeness is explicit.
                    self.stream.stdout_bytes = summary.stdout_bytes;
                    self.stream.stderr_bytes = summary.stderr_bytes;
                    if !self.stream.complete && reason == StopReason::ProcessExited {
                        observation.reason = StopReason::OutputIncomplete;
                    }
                    observation.stream = Some(self.stream.clone());
                }
                result.output.stdout.fill(0);
                result.output.stderr.fill(0);
            }
        }
        observation
    }
}

fn push_chunk(
    binding: &RunnerBinding,
    stream: &mut StreamObservation,
    output: &mut ResultQueue,
    writer: &mut impl Write,
    chunk: OutputChunk,
) -> io::Result<()> {
    let sequence = stream
        .last_sequence
        .checked_add(1)
        .ok_or(io::ErrorKind::InvalidData)?;
    let total = match chunk.stream {
        ProcessStream::Stdout => &mut stream.stdout_bytes,
        ProcessStream::Stderr => &mut stream.stderr_bytes,
    };
    let new_total = total
        .checked_add(chunk.bytes.len() as u64)
        .ok_or(io::ErrorKind::InvalidData)?;
    output
        .push(ResultFrame::Output {
            binding: binding.clone(),
            sequence,
            stream: match chunk.stream {
                ProcessStream::Stdout => OutputStream::Stdout,
                ProcessStream::Stderr => OutputStream::Stderr,
            },
            bytes_base64: STANDARD.encode(chunk.bytes),
        })
        .map_err(|_| io::Error::from(io::ErrorKind::OutOfMemory))?;
    stream.last_sequence = sequence;
    *total = new_total;
    output.flush(writer)
}

fn read_control(
    reader: &mut impl Read,
    decoder: &mut FrameDecoder,
) -> Result<(Vec<ControlFrame>, bool), ProtocolError> {
    let mut buffer = [0u8; 4096];
    let mut frames = Vec::new();
    for _ in 0..16 {
        match reader.read(&mut buffer) {
            Ok(0) => {
                decoder.finish()?;
                return Ok((frames, true));
            }
            Ok(count) => {
                frames.extend(decoder.push(&buffer[..count])?);
                if frames.len() > 64 {
                    return Err(ProtocolError::Oversized);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(ProtocolError::Invalid),
        }
    }
    Ok((frames, false))
}

fn configure_pipe(fd: RawFd) -> io::Result<()> {
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut stat) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if stat.st_mode & libc::S_IFMT != libc::S_IFIFO {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags == -1 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

struct Pipe(RawFd);

impl Read for Pipe {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let result = unsafe { libc::read(self.0, bytes.as_mut_ptr().cast(), bytes.len()) };
        if result < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(result as usize)
        }
    }
}

impl Write for Pipe {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let result = unsafe { libc::write(self.0, bytes.as_ptr().cast(), bytes.len()) };
        if result < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(result as usize)
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn result_reader_present() -> bool {
    let mut descriptor = libc::pollfd {
        fd: 1,
        events: libc::POLLOUT,
        revents: 0,
    };
    let status = unsafe { libc::poll(&mut descriptor, 1, 0) };
    status >= 0 && descriptor.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) == 0
}

#[derive(Default)]
struct ResultQueue {
    frames: VecDeque<(Vec<u8>, Instant)>,
    offset: usize,
    queued_bytes: usize,
}

impl ResultQueue {
    fn push(&mut self, frame: ResultFrame) -> Result<(), ProtocolError> {
        let mut bytes = serde_json::to_vec(&frame).map_err(|_| ProtocolError::Invalid)?;
        let terminal = matches!(frame, ResultFrame::Terminal { .. });
        let maximum_bytes = MAX_PENDING_RESULT_BYTES
            + if terminal {
                MAX_RESULT_FRAME_BYTES + 1
            } else {
                0
            };
        let maximum_frames = MAX_PENDING_RESULT_FRAMES + usize::from(terminal);
        if self.frames.len() >= maximum_frames
            || bytes.len() > MAX_RESULT_FRAME_BYTES
            || self.queued_bytes.saturating_add(bytes.len() + 1) > maximum_bytes
        {
            return Err(ProtocolError::Oversized);
        }
        bytes.push(b'\n');
        self.queued_bytes += bytes.len();
        self.frames.push_back((bytes, Instant::now()));
        Ok(())
    }

    fn flush(&mut self, writer: &mut impl Write) -> io::Result<()> {
        for _ in 0..16 {
            let Some((front, _)) = self.frames.front() else {
                return Ok(());
            };
            match writer.write(&front[self.offset..]) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(count) => {
                    self.offset += count;
                    self.queued_bytes -= count;
                    if self.offset == front.len() {
                        self.frames.pop_front();
                        self.offset = 0;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }
    fn oldest_age(&self) -> Option<Duration> {
        self.frames.front().map(|(_, time)| time.elapsed())
    }
}
