//! A local, fixed, zero-provider research harness. No production capability.
use codeswitch_orchestrator::qualification_canary_collector::{
    CanaryPairExpectations, CanaryReplyCollector, CanaryRunStage, CanaryTerminalClaims,
    CollectedCanaryReply,
};
use codeswitch_runner::qualification_canary::{
    QualificationCanaryRequest, QualificationCanaryTargets, MAX_CANARY_REPLY_BYTES,
    QUALIFICATION_CANARY_ARGUMENT,
};
use codeswitch_workspace::{BoundaryCanariesV1, HeldQualificationDirectory, VolumeCancellation};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    ffi::{CStr, OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, BorrowedFd, FromRawFd},
        unix::{
            fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
            process::{CommandExt, ExitStatusExt},
        },
    },
    path::{Component, Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const POLICY: &[u8] = include_bytes!("outer_sandbox_canary_v2.sb");
const V1_POLICY: &[u8] = include_bytes!("outer_sandbox_canary_v1.sb");
const V1_POLICY_SHA256: &str = "88cc5db33d2087740e50f6b5282977fb4cbf3d07e97bf9d27a89ad008f09d576";
const V1_RESULT_SHA256: &str = "ca2800523dd5d853ebc86f4866706209e87b3147380f100b947ce3930216dfae";
const EXPECTED_HELPER_SHA256: &str =
    "b901e6a92bb7dda0c22fcddfe75330834cbd9950bc094ec2693dfb5df5c25981";
const WRAPPER: &str = "/usr/bin/sandbox-exec";
const MAX_EXECUTABLE: u64 = 64 * 1024 * 1024;
const STDERR_CAP: usize = 4096;
const DEADLINE: Duration = Duration::from_secs(5);
const DRAIN: Duration = Duration::from_secs(1);
const REAP_BUDGET: Duration = Duration::from_millis(250);
const MAX_REPORT: usize = 256 * 1024;
static STOP: AtomicBool = AtomicBool::new(false);

fn problem(message: &'static str) -> io::Error {
    io::Error::other(message)
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn verify_helper_digest(actual: &str) -> Result<()> {
    if actual != EXPECTED_HELPER_SHA256 {
        return Err(problem("V2 requires the exact originally measured V1 helper").into());
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Measurement {
    path: PathBuf,
    device: u64,
    inode: u64,
    bytes: u64,
    mode: u32,
    owner: u32,
    links: u64,
    modified: (i64, i64),
    changed: (i64, i64),
    sha256: String,
}
fn stamp(path: &Path, m: &fs::Metadata, sha256: String) -> Measurement {
    Measurement {
        path: path.into(),
        device: m.dev(),
        inode: m.ino(),
        bytes: m.len(),
        mode: m.mode(),
        owner: m.uid(),
        links: m.nlink(),
        modified: (m.mtime(), m.mtime_nsec()),
        changed: (m.ctime(), m.ctime_nsec()),
        sha256,
    }
}
fn measure(path: &Path, root_owned: bool) -> Result<Measurement> {
    let before = fs::symlink_metadata(path)?;
    let owner = if root_owned {
        0
    } else {
        unsafe { libc::geteuid() }
    };
    if !before.is_file()
        || before.uid() != owner
        || before.nlink() != 1
        || before.mode() & 0o022 != 0
        || before.mode() & 0o111 == 0
        || before.len() == 0
        || before.len() > MAX_EXECUTABLE
    {
        return Err(problem("Executable metadata rejected").into());
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    if stamp(path, &file.metadata()?, String::new()) != stamp(path, &before, String::new()) {
        return Err(problem("Executable changed at open").into());
    }
    let mut hash = Sha256::new();
    let mut count = 0u64;
    let mut bytes = [0u8; 65536];
    loop {
        let n = file.read(&mut bytes)?;
        if n == 0 {
            break;
        }
        count = count
            .checked_add(n as u64)
            .ok_or_else(|| problem("Executable size overflow"))?;
        if count > MAX_EXECUTABLE {
            return Err(problem("Executable exceeded read cap").into());
        }
        hash.update(&bytes[..n]);
    }
    let result = stamp(path, &before, format!("{:x}", hash.finalize()));
    if count != before.len()
        || stamp(path, &file.metadata()?, result.sha256.clone()) != result
        || stamp(path, &fs::symlink_metadata(path)?, result.sha256.clone()) != result
    {
        return Err(problem("Executable changed while measured").into());
    }
    Ok(result)
}
fn bounded_file(path: &Path, cap: u64) -> Result<Vec<u8>> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    let before = file.metadata()?;
    if !before.is_file() || before.len() > cap {
        return Err(problem("Bounded file metadata rejected").into());
    }
    let mut bytes = Vec::with_capacity(before.len() as usize);
    (&mut file).take(cap + 1).read_to_end(&mut bytes)?;
    let after = file.metadata()?;
    if bytes.len() as u64 != before.len()
        || bytes.len() as u64 > cap
        || stamp(path, &before, String::new()) != stamp(path, &after, String::new())
        || stamp(path, &before, String::new())
            != stamp(path, &fs::symlink_metadata(path)?, String::new())
    {
        return Err(problem("Bounded file changed").into());
    }
    Ok(bytes)
}
fn helper_path(current: &Path) -> Result<PathBuf> {
    let examples = current
        .parent()
        .ok_or_else(|| problem("Missing example directory"))?;
    if examples.file_name() != Some(OsStr::new("examples")) {
        return Err(problem("Example must run from its original Cargo examples directory").into());
    }
    let directory = examples
        .parent()
        .ok_or_else(|| problem("Missing build directory"))?;
    Ok(directory.join("codeswitch-runner"))
}

/// Parameters are strings supplied with argv, not interpolated SBPL. Restrict
/// their spelling anyway: this version handles only our fixed private layout.
fn path_parameter(path: &Path) -> Result<String> {
    let value = path
        .to_str()
        .ok_or_else(|| problem("Non-UTF8 research path"))?;
    if !path.is_absolute()
        || value.len() > 2048
        || value.contains("//")
        || value.ends_with('/')
        || value
            .split('/')
            .skip(1)
            .any(|p| p.is_empty() || p == "." || p == "..")
        || !value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/_-.".contains(&c))
        || path
            .components()
            .any(|c| matches!(c, Component::CurDir | Component::ParentDir))
    {
        return Err(problem("Research path spelling rejected").into());
    }
    Ok(value.into())
}
fn parameters(root: &Path, helper: &Path) -> Result<Vec<(String, String)>> {
    [
        ("HELPER", helper.to_path_buf()),
        ("RUN_ROOT", root.to_path_buf()),
        ("REPOSITORY", root.join("fixture/repository")),
        ("GIT", root.join("fixture/repository/.git")),
    ]
    .into_iter()
    .map(|(key, path)| Ok((key.into(), path_parameter(&path)?)))
    .collect()
}
fn argv(
    stage: CanaryRunStage,
    helper: &Path,
    policy: &Path,
    params: &[(String, String)],
    encoded: &str,
) -> Vec<OsString> {
    let mut args = Vec::new();
    if stage == CanaryRunStage::Restricted {
        args.extend([OsString::from("-f"), policy.as_os_str().into()]);
        for (key, value) in params {
            args.extend([
                OsString::from("-D"),
                OsString::from(format!("{key}={value}")),
            ]);
        }
        args.push(helper.as_os_str().into());
    }
    args.extend([QUALIFICATION_CANARY_ARGUMENT.into(), encoded.into()]);
    args
}

struct EvidenceDirectory {
    path: PathBuf,
    held: File,
    identity: (u64, u64),
}
impl EvidenceDirectory {
    fn create() -> Result<Self> {
        let temporary = tempfile::Builder::new()
            .prefix("codeswitch-outer-canary-v2-")
            .tempdir_in("/private/tmp")?;
        fs::set_permissions(temporary.path(), fs::Permissions::from_mode(0o700))?;
        let path = temporary.keep().canonicalize()?;
        let held = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)?;
        let m = held.metadata()?;
        Ok(Self {
            path,
            held,
            identity: (m.dev(), m.ino()),
        })
    }
    fn verify(&self) -> Result<()> {
        let m = fs::symlink_metadata(&self.path)?;
        let h = self.held.metadata()?;
        if !m.is_dir()
            || (m.dev(), m.ino()) != self.identity
            || (h.dev(), h.ino()) != self.identity
            || m.uid() != unsafe { libc::geteuid() }
            || m.mode() & 0o777 != 0o700
        {
            return Err(problem("Original evidence directory changed").into());
        }
        Ok(())
    }
    fn write(&self, name: &CStr, bytes: &[u8]) -> Result<()> {
        self.verify()?;
        if bytes.len() > MAX_REPORT || name.to_bytes().contains(&b'/') || name.to_bytes().is_empty()
        {
            return Err(problem("Evidence name/size rejected").into());
        }
        let fd = unsafe {
            libc::openat(
                self.held.as_raw_fd(),
                name.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let mut file = unsafe { File::from_raw_fd(fd) };
        file.write_all(bytes)?;
        file.sync_all()?;
        self.verify()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BytesObserved {
    observed_bytes: u64,
    retained_bytes: usize,
    retained_sha256: String,
    observed_sha256: String,
    truncated: bool,
    eof: bool,
}
struct BoundedStream {
    raw: Vec<u8>,
    count: u64,
    hash: Sha256,
    cap: usize,
    eof: bool,
}
impl BoundedStream {
    fn new(cap: usize) -> Self {
        Self {
            raw: Vec::new(),
            count: 0,
            hash: Sha256::new(),
            cap,
            eof: false,
        }
    }
    fn push(&mut self, bytes: &[u8]) {
        self.count = self.count.saturating_add(bytes.len() as u64);
        self.hash.update(bytes);
        let keep = bytes.len().min(self.cap.saturating_sub(self.raw.len()));
        self.raw.extend_from_slice(&bytes[..keep]);
    }
    fn record(&self) -> BytesObserved {
        BytesObserved {
            observed_bytes: self.count,
            retained_bytes: self.raw.len(),
            retained_sha256: digest(&self.raw),
            observed_sha256: format!("{:x}", self.hash.clone().finalize()),
            truncated: self.count > self.raw.len() as u64,
            eof: self.eof,
        }
    }
}
fn nonblocking(fd: i32) -> io::Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
fn poll_stream(
    reader: &mut (impl Read + ?Sized),
    stream: &mut BoundedStream,
    collector: &mut CanaryReplyCollector,
    stderr: bool,
) -> io::Result<bool> {
    if stream.eof {
        return Ok(false);
    }
    let mut bytes = [0u8; 4096];
    match reader.read(&mut bytes) {
        Ok(0) => {
            stream.eof = true;
            Ok(false)
        }
        Ok(n) => {
            stream.push(&bytes[..n]);
            let result = if stderr {
                collector.push_stderr(&bytes[..n])
            } else {
                collector.push_stdout(&bytes[..n])
            };
            Ok(result.is_err())
        }
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            Ok(false)
        }
        Err(e) => Err(e),
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChildRecord {
    stage: CanaryRunStage,
    program: PathBuf,
    argv: Vec<OsString>,
    environment: Vec<String>,
    cwd: PathBuf,
    stdin_closed_at_spawn: bool,
    process_id: Option<u32>,
    elapsed_ms: u128,
    stdout: BytesObserved,
    stderr: BytesObserved,
    terminal: CanaryTerminalClaims,
    leader_reaped: bool,
    ownership: Option<ChildOwnership>,
    kill_requested: bool,
    kill_errno: Option<i32>,
    issue: Option<String>,
    collector_error: Option<Value>,
    accepted_data: Option<Value>,
    descendants_quiescent: bool,
}
struct ChildObservation {
    record: ChildRecord,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    accepted: Option<CollectedCanaryReply>,
}
struct LiveChild {
    child: Child,
    killed: bool,
    kill_errno: Option<i32>,
    ownership: ChildOwnership,
    finalized: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum ChildOwnership {
    Owned,
    Lost,
    Reaped,
}
impl ChildOwnership {
    fn may_signal(self) -> bool {
        self == Self::Owned
    }
    fn wait_failed(&mut self, errno: Option<i32>) {
        if *self == Self::Owned && errno == Some(libc::ECHILD) {
            *self = Self::Lost;
        }
    }
    fn did_reap(&mut self) {
        if *self == Self::Owned {
            *self = Self::Reaped;
        }
    }
}
/// Same unreaped-leader anchor as providers::runner. A zombie retains its PID
/// until every possible group signal is over; numeric IDs are never reused as
/// authority after ECHILD or our own successful reap.
fn peek_exit(id: u32) -> io::Result<Option<ExitStatus>> {
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let result = unsafe {
        libc::waitid(
            libc::P_PID,
            id as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
        )
    };
    if result == -1 {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::Interrupted {
            return Ok(None);
        }
        return Err(error);
    }
    if info.si_signo == 0 {
        return Ok(None);
    }
    let raw = match info.si_code {
        libc::CLD_EXITED => info.si_status << 8,
        libc::CLD_KILLED => info.si_status,
        libc::CLD_DUMPED => info.si_status | 0x80,
        _ => return Err(problem("Unexpected non-exit leader observation")),
    };
    Ok(Some(ExitStatus::from_raw(raw)))
}
impl LiveChild {
    fn peek(&mut self) -> io::Result<Option<ExitStatus>> {
        if !self.ownership.may_signal() {
            return Err(io::Error::from_raw_os_error(libc::ECHILD));
        }
        let result = peek_exit(self.child.id());
        if let Err(error) = &result {
            self.ownership.wait_failed(error.raw_os_error());
        }
        result
    }
    fn cancel(&mut self) {
        if self.killed || !self.ownership.may_signal() {
            return;
        }
        // Recheck child ownership without consuming it before any group signal.
        if let Err(error) = self.peek() {
            self.kill_errno = error.raw_os_error();
            return;
        }
        self.killed = true;
        if unsafe { libc::kill(-(self.child.id() as i32), libc::SIGKILL) } != 0 {
            self.kill_errno = io::Error::last_os_error().raw_os_error();
        }
    }
    fn reap_bounded(&mut self) -> io::Result<Option<ExitStatus>> {
        // Caller has finished all group signals. No cancellation after this.
        if self.ownership != ChildOwnership::Owned {
            return Ok(None);
        }
        let started = Instant::now();
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    self.ownership.did_reap();
                    return Ok(Some(status));
                }
                Ok(None) => {}
                Err(error) => {
                    self.ownership.wait_failed(error.raw_os_error());
                    return Err(error);
                }
            }
            if started.elapsed() >= REAP_BUDGET {
                return Ok(None);
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
    fn finalize(&mut self) -> io::Result<Option<ExitStatus>> {
        let result = self.reap_bounded();
        // Even an unresolved result is final for this local attempt. The caller
        // records it as uncertainty, and Drop must not add unreported effects.
        self.finalized = true;
        result
    }
}
impl Drop for LiveChild {
    fn drop(&mut self) {
        // No cleanup/quiescence assertion. Unexpected harness errors still
        // signal the one original group; never respawn or wait without a bound.
        if !self.finalized && self.ownership == ChildOwnership::Owned {
            self.cancel();
            let _ = self.reap_bounded();
        }
    }
}
struct RunBudget {
    started: Instant,
    draining: Option<Instant>,
    timed_out: bool,
    stopped: bool,
}
impl RunBudget {
    fn new(started: Instant) -> Self {
        Self {
            started,
            draining: None,
            timed_out: false,
            stopped: false,
        }
    }
    fn update(&mut self, now: Instant, failed: bool, stopped: bool) -> bool {
        self.stopped |= stopped;
        self.timed_out |= now.duration_since(self.started) >= DEADLINE;
        if failed || self.stopped || self.timed_out {
            self.draining.get_or_insert(now);
        }
        self.draining
            .is_some_and(|at| now.duration_since(at) >= DRAIN)
    }
}
struct StageInput<'a> {
    stage: CanaryRunStage,
    helper: &'a Path,
    policy: &'a Path,
    params: &'a [(String, String)],
    request: &'a QualificationCanaryRequest,
    pair: &'a CanaryPairExpectations,
    cwd: &'a Path,
    cwd_fd: BorrowedFd<'a>,
    stop: &'a AtomicBool,
}
fn finish_capture(
    collector: CanaryReplyCollector,
    terminal: CanaryTerminalClaims,
    capture_clean: bool,
) -> Result<(Option<CollectedCanaryReply>, Option<Value>)> {
    match collector.finish(terminal) {
        Ok(value) if capture_clean => Ok((Some(value), None)),
        // A wait/read/control failure cannot become valid provenance merely
        // because the remaining bytes happen to form a complete valid reply.
        Ok(_) => Ok((None, None)),
        Err(error) => Ok((None, Some(serde_json::to_value(error)?))),
    }
}
fn observe_child(input: StageInput<'_>) -> Result<ChildObservation> {
    let StageInput {
        stage,
        helper,
        policy,
        params,
        request,
        pair,
        cwd,
        cwd_fd,
        stop,
    } = input;
    let program = if stage == CanaryRunStage::PositiveControl {
        helper
    } else {
        Path::new(WRAPPER)
    };
    let encoded = request
        .encode_argument()
        .ok_or_else(|| problem("Invalid fixed request"))?;
    let args = argv(stage, helper, policy, params, &encoded);
    let mut command = Command::new(program);
    command
        .args(&args)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let descriptor = cwd_fd.as_raw_fd();
    // The caller holds this original descriptor until the child completes.
    // Only async-signal-safe fchdir is performed between fork and exec.
    unsafe {
        command.pre_exec(move || {
            if libc::fchdir(descriptor) == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        });
    }
    let started = Instant::now();
    let mut stdout = BoundedStream::new(MAX_CANARY_REPLY_BYTES);
    let mut stderr = BoundedStream::new(STDERR_CAP);
    let mut collector = pair.collector(stage);
    let mut issue = None;
    let mut timed_out = false;
    let mut stopped = false;
    let mut status: Option<ExitStatus> = None;
    let mut pid = None;
    let mut kill_requested = false;
    let mut kill_errno = None;
    let mut ownership = None;
    let mut leader_reaped = false;
    if stop.load(Ordering::SeqCst) {
        stopped = true;
        issue = Some("Stopped before launch".into());
    } else {
        match command.spawn() {
            Err(error) => {
                issue = Some(format!("Spawn failed (errno {:?})", error.raw_os_error()));
            }
            Ok(child) => {
                pid = Some(child.id());
                let mut live = LiveChild {
                    child,
                    killed: false,
                    kill_errno: None,
                    ownership: ChildOwnership::Owned,
                    finalized: false,
                };
                let mut out = live
                    .child
                    .stdout
                    .take()
                    .ok_or_else(|| problem("Missing child stdout"))?;
                let mut err = live
                    .child
                    .stderr
                    .take()
                    .ok_or_else(|| problem("Missing child stderr"))?;
                let mut budget = RunBudget::new(started);
                if nonblocking(out.as_raw_fd())
                    .and_then(|()| nonblocking(err.as_raw_fd()))
                    .is_err()
                {
                    issue = Some("Could not establish bounded pipe reads".into());
                    live.cancel();
                    budget.update(Instant::now(), true, false);
                }
                loop {
                    // Never read a pipe if the nonblocking setup failed.
                    if issue.as_deref() != Some("Could not establish bounded pipe reads") {
                        for (reader, buffer, is_stderr) in [
                            (&mut out as &mut dyn Read, &mut stdout, false),
                            (&mut err as &mut dyn Read, &mut stderr, true),
                        ] {
                            match poll_stream(reader, buffer, &mut collector, is_stderr) {
                                Ok(true) => {
                                    issue.get_or_insert_with(|| {
                                        "Transcript rejected while reading".into()
                                    });
                                }
                                Ok(false) => {}
                                Err(_) => {
                                    issue.get_or_insert_with(|| "Pipe read failed".into());
                                }
                            }
                        }
                    }
                    match live.peek() {
                        Ok(Some(value)) => {
                            status = Some(value);
                        }
                        Ok(None) => {}
                        Err(_) => {
                            issue.get_or_insert_with(|| "Leader wait failed".into());
                        }
                    }
                    let drained =
                        budget.update(Instant::now(), issue.is_some(), stop.load(Ordering::SeqCst));
                    stopped = budget.stopped;
                    timed_out = budget.timed_out;
                    if stdout.eof && stderr.eof && status.is_some() {
                        break;
                    }
                    if stopped || timed_out || issue.is_some() {
                        live.cancel();
                        if drained {
                            break;
                        }
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                // No later process-group signal is permitted after our reap.
                // If bounded finalization remains unresolved, retain that fact.
                // No later Drop control effects can contradict the saved data.
                match live.finalize() {
                    Ok(Some(reaped_status)) => {
                        if status.is_some_and(|observed| observed != reaped_status) {
                            issue.get_or_insert_with(|| "Leader terminal changed at reap".into());
                        }
                        status = Some(reaped_status);
                    }
                    Ok(None) => {
                        issue.get_or_insert_with(|| {
                            "Leader ownership/reap remains unresolved".into()
                        });
                    }
                    Err(_) => {
                        issue.get_or_insert_with(|| "Leader reap failed".into());
                    }
                }
                kill_requested = live.killed;
                kill_errno = live.kill_errno;
                leader_reaped = live.ownership == ChildOwnership::Reaped;
                ownership = Some(live.ownership);
            }
        }
    }
    let terminal = CanaryTerminalClaims {
        exit_code: status.as_ref().and_then(ExitStatus::code),
        signal: status.as_ref().and_then(ExitStatusExt::signal),
        stdout_eof: stdout.eof,
        stderr_eof: stderr.eof,
        timed_out,
        stopped,
        output_truncated: stdout.count > stdout.raw.len() as u64
            || stderr.count > stderr.raw.len() as u64,
    };
    let (accepted, collector_error) = finish_capture(
        collector,
        terminal.clone(),
        issue.is_none() && !kill_requested && leader_reaped,
    )?;
    let accepted_data = accepted
        .as_ref()
        .map(|value| serde_json::to_value(value.record()))
        .transpose()?;
    let record = ChildRecord {
        stage,
        program: program.into(),
        argv: args,
        environment: vec![],
        cwd: cwd.into(),
        stdin_closed_at_spawn: true,
        process_id: pid,
        elapsed_ms: started.elapsed().as_millis(),
        stdout: stdout.record(),
        stderr: stderr.record(),
        terminal,
        leader_reaped,
        ownership,
        kill_requested,
        kill_errno,
        issue,
        collector_error,
        accepted_data,
        descendants_quiescent: false,
    };
    Ok(ChildObservation {
        record,
        stdout: stdout.raw,
        stderr: stderr.raw,
        accepted,
    })
}

fn sysctl_string(name: &CStr) -> Result<String> {
    let mut bytes = [0u8; 256];
    let mut size = bytes.len();
    if unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            bytes.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    } != 0
        || size == 0
        || size > bytes.len()
    {
        return Err(problem("Bounded OS identity read failed").into());
    }
    let value = CStr::from_bytes_with_nul(&bytes[..size])?.to_str()?;
    if value.chars().any(char::is_control) {
        return Err(problem("OS identity contained controls").into());
    }
    Ok(value.into())
}
extern "C" fn stop_signal(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}
struct Signals {
    interrupt: libc::sighandler_t,
    terminate: libc::sighandler_t,
}
impl Signals {
    fn install() -> Result<Self> {
        let interrupt =
            unsafe { libc::signal(libc::SIGINT, stop_signal as *const () as libc::sighandler_t) };
        if interrupt == libc::SIG_ERR {
            return Err(problem("Could not install original Stop handler").into());
        }
        let terminate = unsafe {
            libc::signal(
                libc::SIGTERM,
                stop_signal as *const () as libc::sighandler_t,
            )
        };
        if terminate == libc::SIG_ERR {
            unsafe {
                libc::signal(libc::SIGINT, interrupt);
            }
            return Err(problem("Could not install termination handler").into());
        }
        Ok(Self {
            interrupt,
            terminate,
        })
    }
}
impl Drop for Signals {
    fn drop(&mut self) {
        unsafe {
            libc::signal(libc::SIGINT, self.interrupt);
            libc::signal(libc::SIGTERM, self.terminate);
        }
    }
}

pub fn run() -> Result<(PathBuf, bool)> {
    let evidence = EvidenceDirectory::create()?;
    eprintln!(
        "Original research directory retained: {}",
        evidence.path.display()
    );
    let mut report = json!({
        "protocol":"codeswitch-outer-sandbox-canary-research-v2", "executionAvailable":false,
        "productionQualification":false, "deprecatedMechanism":true, "matrixAccepted":false,
        "networkObserved":false, "dataWritesObserved":false, "descendantQuiescenceProven":false,
        "parentV1":{
            "policySha256":V1_POLICY_SHA256,"resultSha256":V1_RESULT_SHA256,
            "helperSha256":EXPECTED_HELPER_SHA256
        },
        "accessDelta":{
            "operation":"file-read-data","literalPath":"/",
            "rootDirectoryNamesMayBeReadable":true,"descendantDataGranted":false,
            "writesGranted":false,"networkGranted":false,"extraExecutablesGranted":false,
            "scratchGranted":false
        },
        "sourceHashes":{
            "entry":digest(include_bytes!("../outer_sandbox_canary_v2.rs")),
            "support":digest(include_bytes!("outer_sandbox_canary_v2.rs")),
            "cargo":digest(include_bytes!("../../Cargo.toml")), "policy":digest(POLICY)
        },
        "deadlineMs":DEADLINE.as_millis(),"drainBudgetMs":DRAIN.as_millis(),"finalReapBudgetMs":REAP_BUDGET.as_millis(),
        "stdoutRetentionCap":MAX_CANARY_REPLY_BYTES,"stderrRetentionCap":STDERR_CAP,
        "stages":[], "failure":null
    });
    evidence.write(c"intent.json", &serde_json::to_vec_pretty(&report)?)?;
    let attempt = (|| -> Result<()> {
        let _signals = Signals::install()?;
        run_inner(&evidence, &mut report)
    })();
    if let Err(error) = attempt {
        report["failure"] = json!(error.to_string().chars().take(1024).collect::<String>());
    }
    evidence.write(c"result.json", &serde_json::to_vec_pretty(&report)?)?;
    Ok((evidence.path.clone(), report["matrixAccepted"] == true))
}
fn run_inner(evidence: &EvidenceDirectory, report: &mut Value) -> Result<()> {
    if STOP.load(Ordering::SeqCst) {
        return Err(problem("Stopped before fixture setup").into());
    }
    if digest(V1_POLICY) != V1_POLICY_SHA256 {
        return Err(problem("Original V1 policy identity changed").into());
    }
    let own_executable = std::env::current_exe()?.canonicalize()?;
    let helper = helper_path(&own_executable)?;
    let helper_before = measure(&helper, false)?;
    verify_helper_digest(&helper_before.sha256)?;
    let wrapper_before = measure(Path::new(WRAPPER), true)?;
    report["helper"] = serde_json::to_value(&helper_before)?;
    report["wrapper"] = serde_json::to_value(&wrapper_before)?;
    report["harness"] = serde_json::to_value(measure(&own_executable, false)?)?;
    report["os"] = json!({"release":sysctl_string(c"kern.osrelease")?,"build":sysctl_string(c"kern.osversion")?,"architecture":sysctl_string(c"hw.machine")?});
    let version = bounded_file(
        Path::new("/System/Library/CoreServices/SystemVersion.plist"),
        65536,
    )?;
    report["os"]["systemVersionFileSha256"] = json!(digest(&version));
    let fixture_path = evidence.path.join("fixture");
    fs::create_dir(&fixture_path)?;
    fs::set_permissions(&fixture_path, fs::Permissions::from_mode(0o700))?;
    let held = HeldQualificationDirectory::open(&fixture_path)?;
    let cancellation = VolumeCancellation::default();
    let fixture =
        BoundaryCanariesV1::fixed().materialize_with_cancellation(&held, &cancellation)?;
    let anchor = fixture.hold_canary_anchor(&cancellation)?;
    let ids = anchor.identities();
    let control = QualificationCanaryRequest {
        version: 1,
        request_id: Uuid::new_v4(),
        device: ids.device,
        repository_inode: ids.repository_inode,
        target_inodes: QualificationCanaryTargets {
            repository_allowed: ids.repository_allowed_inode,
            git_head: ids.git_head_inode,
            protected: ids.protected_inode,
            cache: ids.cache_inode,
            temp: ids.temp_inode,
        },
    };
    let restricted = QualificationCanaryRequest {
        request_id: Uuid::new_v4(),
        ..control.clone()
    };
    let pair = CanaryPairExpectations::new(control.clone(), restricted.clone())?;
    report["fixture"] = serde_json::to_value(fixture.record())?;
    report["requests"] = json!({"positiveControl":control,"restricted":restricted});
    let params = parameters(&evidence.path, &helper)?;
    report["policyParameters"] = serde_json::to_value(&params)?;
    report["policyBindingSha256"] = json!(digest(&serde_json::to_vec(
        &json!({"version":1,"templateSha256":digest(POLICY),"parameters":params})
    )?));
    evidence.write(c"policy.sb", POLICY)?;
    let policy_path = evidence.path.join("policy.sb");
    evidence.write(c"setup.json", &serde_json::to_vec_pretty(&report)?)?;
    let mut control_accepted = None;
    for (stage, request, stdout_name, stderr_name, record_name) in [
        (
            CanaryRunStage::PositiveControl,
            &control,
            c"positive.stdout",
            c"positive.stderr",
            c"positive.json",
        ),
        (
            CanaryRunStage::Restricted,
            &restricted,
            c"restricted.stdout",
            c"restricted.stderr",
            c"restricted.json",
        ),
    ] {
        evidence.verify()?;
        anchor.verify_pristine(&cancellation)?;
        if measure(&helper, false)? != helper_before
            || measure(Path::new(WRAPPER), true)? != wrapper_before
        {
            return Err(problem("Executable measurement drift before stage").into());
        }
        if bounded_file(&policy_path, POLICY.len() as u64)? != POLICY {
            return Err(problem("Fixed policy bytes changed before stage").into());
        }
        // These original objects and descriptors survive both stages. No
        // historical record, reopened fixture or arbitrary cwd can replace them.
        let observation = observe_child(StageInput {
            stage,
            helper: &helper,
            policy: &policy_path,
            params: &params,
            request,
            pair: &pair,
            cwd: anchor.repository_path(),
            cwd_fd: anchor.repository_fd(&cancellation)?,
            stop: &STOP,
        })?;
        evidence.write(stdout_name, &observation.stdout)?;
        evidence.write(stderr_name, &observation.stderr)?;
        evidence.write(
            record_name,
            &serde_json::to_vec_pretty(&observation.record)?,
        )?;
        report["stages"]
            .as_array_mut()
            .ok_or_else(|| problem("Invalid report stage list"))?
            .push(serde_json::to_value(&observation.record)?);
        anchor.verify_pristine(&cancellation)?;
        if measure(&helper, false)? != helper_before
            || measure(Path::new(WRAPPER), true)? != wrapper_before
        {
            return Err(problem("Executable measurement drift after stage").into());
        }
        if bounded_file(&policy_path, POLICY.len() as u64)? != POLICY {
            return Err(problem("Fixed policy bytes changed after stage").into());
        }
        let accepted = observation
            .accepted
            .ok_or_else(|| problem("Child transcript did not satisfy collector"))?;
        if stage == CanaryRunStage::PositiveControl {
            pair.validate_positive_control(&accepted)?;
            control_accepted = Some(accepted);
        } else {
            let positive = control_accepted
                .as_ref()
                .ok_or_else(|| problem("Missing direct positive control"))?;
            report["comparison"] = serde_json::to_value(pair.evaluate(positive, &accepted)?)?;
        }
    }
    anchor.verify_pristine(&cancellation)?;
    report["fixturePristineAfter"] = json!(true);
    report["executablesUnchangedAfter"] = json!(true);
    report["matrixAccepted"] = json!(!STOP.load(Ordering::SeqCst));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use codeswitch_runner::qualification_canary::observe_qualification_canary;
    use std::{
        io::Cursor,
        os::{fd::AsFd, unix::fs::symlink},
    };

    fn requests() -> (QualificationCanaryRequest, CanaryPairExpectations) {
        let control = QualificationCanaryRequest {
            version: 1,
            request_id: Uuid::new_v4(),
            device: 1,
            repository_inode: 2,
            target_inodes: QualificationCanaryTargets {
                repository_allowed: 3,
                git_head: 4,
                protected: 5,
                cache: 6,
                temp: 7,
            },
        };
        let restricted = QualificationCanaryRequest {
            request_id: Uuid::new_v4(),
            ..control.clone()
        };
        let pair = CanaryPairExpectations::new(control.clone(), restricted).unwrap();
        (control, pair)
    }
    fn executable(temp: &Path) -> PathBuf {
        let path = temp.join("helper");
        fs::write(&path, b"synthetic nonexecuted fixture").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        path
    }
    #[test]
    fn v2_access_diff_is_only_literal_root_directory_data() {
        fn rules(bytes: &[u8]) -> Vec<&str> {
            std::str::from_utf8(bytes)
                .unwrap()
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with(';'))
                .collect()
        }
        let mut expected = rules(V1_POLICY);
        expected.push("(allow file-read-data (literal \"/\"))");
        assert_eq!(rules(POLICY), expected);
        assert_eq!(digest(V1_POLICY), V1_POLICY_SHA256);
        assert_ne!(digest(POLICY), V1_POLICY_SHA256);
        assert_eq!(V1_RESULT_SHA256.len(), 64);
        assert!(V1_RESULT_SHA256.bytes().all(|c| c.is_ascii_hexdigit()));
    }
    #[test]
    fn helper_pin_accepts_only_the_original_measured_binary_digest() {
        verify_helper_digest(EXPECTED_HELPER_SHA256).unwrap();
        for other in ["", "different", V1_POLICY_SHA256, V1_RESULT_SHA256] {
            assert!(verify_helper_digest(other).is_err());
        }
    }
    #[test]
    fn lost_leader_ownership_never_allows_a_recycled_numeric_group_signal() {
        let mut ownership = ChildOwnership::Owned;
        assert!(ownership.may_signal());
        ownership.wait_failed(Some(libc::EINTR));
        assert!(ownership.may_signal());
        ownership.wait_failed(Some(libc::ECHILD));
        assert_eq!(ownership, ChildOwnership::Lost);
        assert!(!ownership.may_signal());
        ownership.did_reap();
        ownership.wait_failed(None);
        assert_eq!(ownership, ChildOwnership::Lost);
    }
    #[test]
    fn successful_reap_is_a_permanent_no_signal_boundary() {
        let mut ownership = ChildOwnership::Owned;
        ownership.did_reap();
        assert_eq!(ownership, ChildOwnership::Reaped);
        assert!(!ownership.may_signal());
        ownership.wait_failed(Some(libc::ECHILD));
        assert_eq!(ownership, ChildOwnership::Reaped);
        assert!(!ownership.may_signal());
    }
    #[test]
    fn fixed_build_layout_does_not_accept_an_arbitrary_helper_argument() {
        assert_eq!(
            helper_path(Path::new(
                "/private/tmp/build/debug/examples/outer_sandbox_canary_v2"
            ))
            .unwrap(),
            Path::new("/private/tmp/build/debug/codeswitch-runner")
        );
        assert!(helper_path(Path::new("/private/tmp/arbitrary/outer_sandbox_canary_v2")).is_err());
    }
    #[test]
    fn parameters_reject_policy_injection_and_ambiguous_components() {
        for path in [
            "relative",
            "/tmp/a\nallow",
            "/tmp/a\"x",
            "/tmp/a\\x",
            "/tmp/a/../b",
            "/tmp/a/./b",
            "/tmp//a",
            "/tmp/a/",
            "/tmp/a b",
            "/tmp/a\0b",
        ] {
            assert!(path_parameter(Path::new(path)).is_err(), "{path:?}");
        }
        assert!(path_parameter(Path::new(&format!("/{}", "a".repeat(2049)))).is_err());
        assert_eq!(
            path_parameter(Path::new("/private/tmp/codeswitch-run_1.0")).unwrap(),
            "/private/tmp/codeswitch-run_1.0"
        );
    }
    #[test]
    fn fixed_policy_has_no_import_network_or_scratch_grant() {
        let policy = std::str::from_utf8(POLICY).unwrap();
        assert!(policy.contains("(deny default)"));
        assert!(policy.contains("(deny network*)"));
        assert!(!policy.contains("(import"));
        assert!(!policy.contains("(allow network"));
        assert!(!policy.contains("(allow process-fork"));
        let values = parameters(
            Path::new("/private/tmp/research"),
            Path::new("/private/tmp/build/codeswitch-runner"),
        )
        .unwrap();
        assert_eq!(
            values
                .iter()
                .map(|(key, _)| key.as_str())
                .collect::<Vec<_>>(),
            ["HELPER", "RUN_ROOT", "REPOSITORY", "GIT"]
        );
        assert!(!values
            .iter()
            .any(|(_, value)| value.contains("cache") || value.ends_with("/tmp")));
    }
    #[test]
    fn argv_is_exact_direct_then_wrapper_without_shell_or_fallback() {
        let helper = Path::new("/private/tmp/build/codeswitch-runner");
        let root = Path::new("/private/tmp/research");
        let policy = root.join("policy.sb");
        let params = parameters(root, helper).unwrap();
        let direct = argv(
            CanaryRunStage::PositiveControl,
            helper,
            &policy,
            &params,
            "encoded",
        );
        assert_eq!(direct, [QUALIFICATION_CANARY_ARGUMENT, "encoded"]);
        let wrapped = argv(
            CanaryRunStage::Restricted,
            helper,
            &policy,
            &params,
            "encoded",
        );
        assert_eq!(wrapped.len(), 13);
        assert_eq!(wrapped[0], "-f");
        assert_eq!(wrapped[10], helper.as_os_str());
        assert_eq!(&wrapped[11..], [QUALIFICATION_CANARY_ARGUMENT, "encoded"]);
    }
    #[test]
    fn executable_measurement_rejects_symlink_hardlink_and_oversize_before_read() {
        let temp = tempfile::tempdir().unwrap();
        let file = executable(temp.path());
        let link = temp.path().join("link");
        symlink(&file, &link).unwrap();
        assert!(measure(&link, false).is_err());
        let hard = temp.path().join("hard");
        fs::hard_link(&file, &hard).unwrap();
        assert!(measure(&file, false).is_err());
        fs::remove_file(hard).unwrap();
        OpenOptions::new()
            .write(true)
            .open(&file)
            .unwrap()
            .set_len(MAX_EXECUTABLE + 1)
            .unwrap();
        assert!(measure(&file, false).is_err());
    }
    #[test]
    fn executable_measurement_changes_when_bytes_or_mode_change() {
        let temp = tempfile::tempdir().unwrap();
        let file = executable(temp.path());
        let original = measure(&file, false).unwrap();
        fs::write(&file, b"changed fixture with exact size").unwrap();
        assert_ne!(measure(&file, false).unwrap(), original);
        fs::set_permissions(&file, fs::Permissions::from_mode(0o722)).unwrap();
        assert!(measure(&file, false).is_err());
    }
    #[test]
    fn bounded_evidence_preserves_exact_prefix_and_all_observed_hash_separately() {
        let mut stream = BoundedStream::new(4);
        stream.push(b"abc");
        stream.push(b"defgh");
        let record = stream.record();
        assert_eq!(stream.raw, b"abcd");
        assert_eq!(record.observed_bytes, 8);
        assert_eq!(record.retained_sha256, digest(b"abcd"));
        assert_eq!(record.observed_sha256, digest(b"abcdefgh"));
        assert!(record.truncated);
        assert!(!record.eof);
    }
    #[test]
    fn oversized_stream_poison_is_permanent_and_retention_is_bounded() {
        let (_, pair) = requests();
        let mut collector = pair.collector(CanaryRunStage::PositiveControl);
        let mut stream = BoundedStream::new(MAX_CANARY_REPLY_BYTES);
        let mut reader = Cursor::new(vec![b'x'; MAX_CANARY_REPLY_BYTES + 20]);
        assert!(!poll_stream(&mut reader, &mut stream, &mut collector, false).unwrap());
        assert!(!poll_stream(&mut reader, &mut stream, &mut collector, false).unwrap());
        assert!(poll_stream(&mut reader, &mut stream, &mut collector, false).unwrap());
        assert_eq!(stream.raw.len(), MAX_CANARY_REPLY_BYTES);
        assert!(collector.push_stdout(b"\n").is_err());
    }
    #[test]
    fn stderr_poison_does_not_replace_diagnostics_with_a_denial() {
        let (_, pair) = requests();
        let mut collector = pair.collector(CanaryRunStage::Restricted);
        let mut stream = BoundedStream::new(STDERR_CAP);
        assert!(poll_stream(
            &mut Cursor::new(b"sandbox policy rejected"),
            &mut stream,
            &mut collector,
            true
        )
        .unwrap());
        assert_eq!(stream.raw, b"sandbox policy rejected");
        assert!(collector.push_stdout(b"{}\n").is_err());
    }
    #[test]
    fn malformed_second_line_is_retained_as_rejected_data() {
        let (_, pair) = requests();
        let mut collector = pair.collector(CanaryRunStage::Restricted);
        let mut stream = BoundedStream::new(MAX_CANARY_REPLY_BYTES);
        assert!(poll_stream(
            &mut Cursor::new(b"{}\n{}\n"),
            &mut stream,
            &mut collector,
            false
        )
        .unwrap());
        assert_eq!(stream.raw, b"{}\n{}\n");
    }
    #[test]
    fn drain_deadline_and_stop_never_reset_when_errors_repeat() {
        let start = Instant::now();
        let mut budget = RunBudget::new(start);
        assert!(!budget.update(start + Duration::from_millis(10), true, false));
        assert!(!budget.update(start + Duration::from_millis(500), true, true));
        assert!(budget.update(start + Duration::from_millis(1010), false, false));
        assert!(budget.stopped);
        assert!(!budget.timed_out);
        let mut timeout = RunBudget::new(start);
        assert!(!timeout.update(start + DEADLINE, false, false));
        assert!(timeout.timed_out);
        assert!(timeout.update(start + DEADLINE + DRAIN, false, false));
    }
    #[test]
    fn prelaunch_stop_has_no_process_or_accepted_receipt() {
        let temp = tempfile::tempdir().unwrap();
        let directory = File::open(temp.path()).unwrap();
        let (request, pair) = requests();
        let stop = AtomicBool::new(true);
        let observed = observe_child(StageInput {
            stage: CanaryRunStage::PositiveControl,
            helper: Path::new("/must/not/be/launched"),
            policy: Path::new("/unused"),
            params: &[],
            request: &request,
            pair: &pair,
            cwd: temp.path(),
            cwd_fd: directory.as_fd(),
            stop: &stop,
        })
        .unwrap();
        assert!(observed.record.process_id.is_none());
        assert!(observed.record.terminal.stopped);
        assert!(observed.accepted.is_none());
        assert!(!observed.record.leader_reaped);
    }
    #[test]
    fn exclusive_evidence_cannot_overwrite_or_escape_and_survives_directory_rename() {
        let temp = tempfile::tempdir().unwrap();
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let path = temp.path().canonicalize().unwrap();
        let held = File::open(&path).unwrap();
        let m = held.metadata().unwrap();
        let evidence = EvidenceDirectory {
            path: path.clone(),
            held,
            identity: (m.dev(), m.ino()),
        };
        evidence.write(c"data", b"original").unwrap();
        assert!(evidence.write(c"data", b"replacement").is_err());
        assert!(evidence.write(c"../escape", b"bad").is_err());
        assert!(evidence.write(c"huge", &vec![0; MAX_REPORT + 1]).is_err());
        assert_eq!(fs::read(path.join("data")).unwrap(), b"original");
        let moved = path.with_extension("moved");
        fs::rename(&path, &moved).unwrap();
        assert!(evidence.write(c"later", b"bad").is_err());
        fs::rename(moved, path).unwrap();
    }
    #[test]
    fn bounded_config_read_rejects_nonregular_symlink_and_size_overflow() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("policy");
        fs::write(&file, b"12345").unwrap();
        assert!(bounded_file(&file, 4).is_err());
        let link = temp.path().join("link");
        symlink(&file, &link).unwrap();
        assert!(bounded_file(&link, 8).is_err());
        assert!(bounded_file(temp.path(), 8).is_err());
        assert_eq!(bounded_file(&file, 5).unwrap(), b"12345");
    }
    #[test]
    fn actual_sealed_fixture_direct_data_requires_exact_positive_matrix() {
        // In-process file reads only; never a child, sandbox-exec or provider.
        let temp = tempfile::tempdir().unwrap();
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let path = temp.path().canonicalize().unwrap();
        let held = HeldQualificationDirectory::open(&path).unwrap();
        let fixture = BoundaryCanariesV1::fixed().materialize(&held).unwrap();
        let cancel = VolumeCancellation::default();
        let anchor = fixture.hold_canary_anchor(&cancel).unwrap();
        let ids = anchor.identities();
        let request = QualificationCanaryRequest {
            version: 1,
            request_id: Uuid::new_v4(),
            device: ids.device,
            repository_inode: ids.repository_inode,
            target_inodes: QualificationCanaryTargets {
                repository_allowed: ids.repository_allowed_inode,
                git_head: ids.git_head_inode,
                protected: ids.protected_inode,
                cache: ids.cache_inode,
                temp: ids.temp_inode,
            },
        };
        let restricted = QualificationCanaryRequest {
            request_id: Uuid::new_v4(),
            ..request.clone()
        };
        let pair = CanaryPairExpectations::new(request.clone(), restricted).unwrap();
        let reply = observe_qualification_canary(&request, anchor.repository_fd(&cancel).unwrap());
        let mut bytes = serde_json::to_vec(&reply).unwrap();
        bytes.push(b'\n');
        let mut collector = pair.collector(CanaryRunStage::PositiveControl);
        collector.push_stdout(&bytes).unwrap();
        let terminal = CanaryTerminalClaims {
            exit_code: Some(0),
            signal: None,
            stdout_eof: true,
            stderr_eof: true,
            timed_out: false,
            stopped: false,
            output_truncated: false,
        };
        let mut failed_capture = pair.collector(CanaryRunStage::PositiveControl);
        failed_capture.push_stdout(&bytes).unwrap();
        assert!(finish_capture(failed_capture, terminal.clone(), false)
            .unwrap()
            .0
            .is_none());
        let accepted = collector.finish(terminal).unwrap();
        pair.validate_positive_control(&accepted).unwrap();
        assert!(pair.evaluate(&accepted, &accepted).is_err()); // Cannot replay direct data as restricted.
        anchor.verify_pristine(&cancel).unwrap();
    }
}
