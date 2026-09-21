//! Fixed zero-inference research only; never a production qualification owner.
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
const POLICY: &[u8] = include_bytes!("outer_codex_app_server_v2.sb");
#[path = "outer_codex_app_server_v1_guard.rs"]
mod frozen_guard;
#[path = "outer_codex_app_server_v4_guard.rs"]
mod guard;
#[path = "outer_codex_app_server_v4_protocol.rs"]
mod protocol;
const V3_RESULT_SHA256: &str = "498c67e1e3d69871ba13a8f3e62dad0126d33a057d14f610cec37882de5819c4";
const V2_POLICY_SHA256: &str = "43fdbe5e7b864d3e60d07fa1a971f1ea674c4fc2ebbb84eabc31f9588e003dce";
const V2_RESULT_SHA256: &str = "a0b886922663f1c07d2640f918711f89b1e9649a3c0acca862605ad4db84f947";
const V1_POLICY: &[u8] = include_bytes!("outer_codex_app_server_v1.sb");
const V1_POLICY_SHA256: &str = "d3ee79385f37b4195206474a673fe751831c714c81af4b24b94814d61e70a36c";
const V1_RESULT_SHA256: &str = "0f973a4ae804cbeee264c8ac19a21640843e5590c8dc6debfe869a738eeba358";
const EXPECTED_HELPER_SHA256: &str =
    "b901e6a92bb7dda0c22fcddfe75330834cbd9950bc094ec2693dfb5df5c25981";
const WRAPPER: &str = "/usr/bin/sandbox-exec";
const MAX_EXECUTABLE: u64 = 256 * 1024 * 1024;
const RUNTIME: &str = "/opt/homebrew/Caskroom/codex/0.153.4/bin/codex";
const EXPECTED_RUNTIME_SHA256: &str =
    "b973d440acac501fd2594a43e7ca9ce41e0a65b9dfb28d0d7a7837c99e1261e3";
const TOTAL_DEADLINE: Duration = Duration::from_secs(30);
const STDERR_CAP: usize = 4096;
const DEADLINE: Duration = Duration::from_secs(5);
const DRAIN: Duration = Duration::from_secs(1);
const REAP_BUDGET: Duration = Duration::from_millis(250);
const MAX_REPORT: usize = 1024 * 1024;
static STOP: AtomicBool = AtomicBool::new(false);

fn problem(message: &'static str) -> io::Error {
    io::Error::other(message)
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn verify_helper_digest(actual: &str) -> Result<()> {
    if actual != EXPECTED_HELPER_SHA256 {
        return Err(problem("Experiment requires the original measured fixed helper").into());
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
            .prefix("codeswitch-outer-app-server-v4-")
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

// One retained bridge connects signal/deadline cancellation to the existing
// filesystem token. Drop wakes it; no blocking join or per-check thread exists.
struct StopBridge(std::sync::mpsc::Sender<()>);
impl StopBridge {
    fn start(deadline: Instant, stop: VolumeCancellation) -> Result<Self> {
        let (sender, receiver) = std::sync::mpsc::channel();
        thread::Builder::new()
            .name("outer-research-stop".into())
            .spawn(move || loop {
                if STOP.load(Ordering::SeqCst) || Instant::now() >= deadline {
                    STOP.store(true, Ordering::SeqCst);
                    stop.cancel();
                    break;
                }
                match receiver.recv_timeout(Duration::from_millis(5)) {
                    Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                }
            })?;
        Ok(Self(sender))
    }
}
impl Drop for StopBridge {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}
fn remaining(deadline: Instant) -> Result<Duration> {
    if STOP.load(Ordering::SeqCst) {
        return Err(problem("Original Stop requested").into());
    }
    let value = deadline.saturating_duration_since(Instant::now());
    if value.is_zero() {
        STOP.store(true, Ordering::SeqCst);
        return Err(problem("Original experiment deadline expired").into());
    }
    Ok(value)
}
fn server_argv(policy: &Path, parameters: &[(String, String)]) -> Vec<OsString> {
    let mut args = vec![OsString::from("-f"), policy.as_os_str().into()];
    for (key, value) in parameters {
        args.extend([OsString::from("-D"), format!("{key}={value}").into()]);
    }
    args.extend(
        [
            RUNTIME,
            "app-server",
            "--stdio",
            "--strict-config",
            "-c",
            "cli_auth_credentials_store=\"file\"",
        ]
        .map(OsString::from),
    );
    args
}
struct ServerInput<'a> {
    policy: &'a Path,
    params: &'a [(String, String)],
    environment: &'a std::collections::BTreeMap<String, String>,
    cwd: &'a Path,
    cwd_fd: BorrowedFd<'a>,
    frames: Vec<Vec<u8>>,
    configuration: Vec<u8>,
    configuration_path: PathBuf,
    pair: &'a CanaryPairExpectations,
    deadline: Instant,
}
struct ServerObservation {
    record: Value,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    accepted: Option<CollectedCanaryReply>,
}
fn observe_server(
    input: ServerInput<'_>,
    mut guard_before_command: impl FnMut() -> Result<()>,
) -> Result<ServerObservation> {
    let args = server_argv(input.policy, input.params);
    let mut parser = protocol::Protocol::new(
        input.environment["CODEX_HOME"].clone(),
        input.configuration_path,
        input.configuration,
        input.frames,
    )?;
    let mut command = Command::new(WRAPPER);
    command
        .args(&args)
        .env_clear()
        .envs(input.environment)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let descriptor = input.cwd_fd.as_raw_fd();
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
    remaining(input.deadline)?;
    let mut stdout = BoundedStream::new(protocol::STREAM_CAP);
    let mut stderr = BoundedStream::new(16 * 1024);
    let mut issue: Option<&'static str> = None;
    let mut status = None;
    let mut pid = None;
    let mut ownership = None;
    let mut killed = false;
    let mut kill_errno = None;
    let mut closed = false;
    let mut close_attempted = false;
    let mut guard_checked = false;
    let mut writes = Vec::new();
    let mut input_bytes = Vec::new();
    let mut timed_out = false;
    let mut stopped = false;
    match command.spawn() {
        Err(_) => issue = Some("spawnFailed"),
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
                .ok_or_else(|| problem("Missing server stdout"))?;
            let mut err = live
                .child
                .stderr
                .take()
                .ok_or_else(|| problem("Missing server stderr"))?;
            let mut stdin = Some(
                live.child
                    .stdin
                    .take()
                    .ok_or_else(|| problem("Missing server stdin"))?,
            );
            let pipes_ready = nonblocking(out.as_raw_fd())
                .and_then(|()| nonblocking(err.as_raw_fd()))
                .and_then(|()| nonblocking(stdin.as_ref().unwrap().as_raw_fd()))
                .is_ok();
            if !pipes_ready {
                issue = Some("nonblockingSetupFailed");
            }
            let mut active: Option<(usize, usize)> = None;
            let mut drain: Option<Instant> = None;
            loop {
                stopped |= STOP.load(Ordering::SeqCst);
                timed_out |= Instant::now() >= input.deadline;
                if timed_out {
                    STOP.store(true, Ordering::SeqCst);
                }
                if pipes_ready {
                    for (reader, buffer, is_stderr) in [
                        (&mut out as &mut dyn Read, &mut stdout, false),
                        (&mut err as &mut dyn Read, &mut stderr, true),
                    ] {
                        if buffer.eof {
                            continue;
                        }
                        let mut b = [0u8; 4096];
                        match reader.read(&mut b) {
                            Ok(0) => buffer.eof = true,
                            Ok(n) => {
                                buffer.push(&b[..n]);
                                if is_stderr || buffer.count > buffer.raw.len() as u64 {
                                    issue.get_or_insert("stderrOrStreamLimit");
                                }
                                if !is_stderr && issue.is_none() && parser.push(&b[..n]).is_err() {
                                    issue = Some("protocolRejected");
                                }
                            }
                            Err(e)
                                if matches!(
                                    e.kind(),
                                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                                ) => {}
                            Err(_) => {
                                issue.get_or_insert("pipeReadFailed");
                            }
                        }
                    }
                    if stdout.count.saturating_add(stderr.count) > protocol::STREAM_CAP as u64 {
                        issue.get_or_insert("aggregateStreamLimit");
                    }
                }
                match live.peek() {
                    Ok(Some(s)) => status = Some(s),
                    Ok(None) => {}
                    Err(_) => {
                        issue.get_or_insert("leaderOwnershipLost");
                    }
                }
                // All pre-command checks run once, before the frame is attempted.
                if issue.is_none() && !stopped && !timed_out && status.is_none() {
                    if active.is_none() {
                        if let Some(i) = parser.next_frame() {
                            if i == 4 && !guard_checked {
                                guard_checked = true;
                                if guard_before_command().is_err() {
                                    issue = Some("preCommandGuardRejected");
                                }
                            }
                            if issue.is_none() && remaining(input.deadline).is_ok() {
                                if parser.attempt(i).is_err() {
                                    issue = Some("inputAttemptRejected");
                                } else {
                                    active = Some((i, 0));
                                }
                            }
                        }
                    }
                    if let Some((i, offset)) = active {
                        if issue.is_none() && remaining(input.deadline).is_ok() {
                            let frame = parser.frame(i);
                            let end = (offset + protocol::WRITE_CHUNK).min(frame.len());
                            if writes.len() >= 256 {
                                issue = Some("inputWriteCountLimit");
                            } else if let Some(pipe) = stdin.as_mut() {
                                // Only successful pipe writes advance offsets. EAGAIN/EINTR
                                // write no bytes; ambiguous errors permanently stop this frame.
                                match pipe.write(&frame[offset..end]) {
                                    Ok(0) => issue = Some("zeroByteInputWrite"),
                                    Ok(n) => {
                                        writes.push(json!({"frameIndex":i,"offset":offset,"bytes":n,"sha256":digest(&frame[offset..offset+n]),"observation":"pipeWriteCompleted"}));
                                        input_bytes.extend_from_slice(&frame[offset..offset + n]);
                                        if offset + n == frame.len() {
                                            active = None;
                                            if parser.written(i).is_err() {
                                                issue = Some("replyRejectedAfterWrite");
                                            }
                                        } else {
                                            active = Some((i, offset + n));
                                        }
                                    }
                                    Err(e)
                                        if matches!(
                                            e.kind(),
                                            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                                        ) => {}
                                    Err(_) => issue = Some("inputWriteAmbiguous"),
                                }
                            } else {
                                issue = Some("inputAlreadyClosed");
                            }
                        }
                    }
                    if issue.is_none() && parser.ready_to_close() && !close_attempted {
                        close_attempted = true;
                        drop(stdin.take());
                        closed = true;
                    }
                }
                if status.is_some() && !closed {
                    issue.get_or_insert("serverExitedBeforeInputClose");
                }
                if stdout.eof && stderr.eof && status.is_some() {
                    break;
                }
                stopped |= STOP.load(Ordering::SeqCst);
                timed_out |= Instant::now() >= input.deadline;
                if issue.is_some() || stopped || timed_out {
                    // Close on failure is transport shutdown, never a successful
                    // ordered EOF claim. closed stays false unless normal close won.
                    drop(stdin.take());
                    live.cancel();
                    if drain.get_or_insert_with(Instant::now).elapsed() >= DRAIN {
                        break;
                    }
                }
                thread::sleep(Duration::from_millis(5));
            }
            match live.finalize() {
                Ok(Some(s)) => {
                    if status.is_some_and(|before| before != s) {
                        issue.get_or_insert("terminalChanged");
                    }
                    status = Some(s);
                }
                Ok(None) => {
                    issue.get_or_insert("reapUnresolved");
                }
                Err(_) => {
                    issue.get_or_insert("reapFailed");
                }
            }
            ownership = Some(live.ownership);
            killed = live.killed;
            kill_errno = live.kill_errno;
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
    let clean = issue.is_none()
        && !killed
        && ownership == Some(ChildOwnership::Reaped)
        && closed
        && guard_checked
        && terminal.exit_code == Some(0)
        && terminal.signal.is_none()
        && terminal.stdout_eof
        && terminal.stderr_eof
        && !terminal.timed_out
        && !terminal.stopped
        && !terminal.output_truncated
        && stderr.count == 0;
    let mut accepted = None;
    let mut transcript = None;
    match parser.finish() {
        Ok(data) if clean => {
            let reported = data["commandReported"]["stdout"]
                .as_str()
                .ok_or_else(|| problem("Validated command stdout missing"))?;
            let mut collector = input.pair.collector(CanaryRunStage::Restricted);
            // These are COMPLETE SUPPLIED BUFFER claims for provider-reported
            // command output. They are not independent nested native EOF facts.
            let claims = CanaryTerminalClaims {
                exit_code: Some(0),
                signal: None,
                stdout_eof: true,
                stderr_eof: true,
                timed_out: false,
                stopped: false,
                output_truncated: false,
            };
            match collector
                .push_stdout(reported.as_bytes())
                .and_then(|()| collector.finish(claims))
            {
                Ok(value) => accepted = Some(value),
                Err(_) => issue = Some("reportedCanaryRejected"),
            }
            transcript = Some(data);
        }
        _ => {
            issue.get_or_insert("incompleteOuterProof");
        }
    }
    let record = json!({"program":WRAPPER,"argv":args,"environment":input.environment,"cwd":input.cwd,"processId":pid,
        "elapsedMs":started.elapsed().as_millis(),"stdout":stdout.record(),"stderr":stderr.record(),"actualOuterTerminal":terminal,
        "ownership":ownership,"leaderReaped":ownership==Some(ChildOwnership::Reaped),"killRequested":killed,"killErrno":kill_errno,
        "writes":writes,"actualInputBytes":input_bytes.len(),"actualInputSha256":digest(&input_bytes),"orderedCloseAttempted":close_attempted,
        "parentInputClosed":closed,"childInputClosedAcknowledged":false,"guardBeforeCommandPassed":guard_checked&&issue.is_none(),
        "issue":issue,"transcript":transcript,"nestedOutputProvenance":"providerReported","nestedNativeEofObserved":false,
        "collectorSuppliedBufferComplete":accepted.is_some(),"collectorProvenanceUnverified":true,"descendantsQuiescent":false});
    Ok(ServerObservation {
        record,
        stdout: stdout.raw,
        stderr: stderr.raw,
        accepted,
    })
}

pub fn run() -> Result<(PathBuf, bool)> {
    let evidence = EvidenceDirectory::create()?;
    eprintln!(
        "Original research directory retained: {}",
        evidence.path.display()
    );
    let mut report = json!({"protocol":"codeswitch-outer-codex-app-server-research-v4","executionAvailable":false,"productionQualification":false,
        "matrixAccepted":false,"capturedProxyDirectlyObserved":false,"keychainAccepted":false,"apfsAccepted":false,
        "networkDenialTested":false,"actualByteWritesTested":false,"descendantQuiescenceVerified":false,
        "parentAppServerV1":{"policySha256":V1_POLICY_SHA256,"resultSha256":V1_RESULT_SHA256},
        "parentAppServerV2":{"policySha256":V2_POLICY_SHA256,"resultSha256":V2_RESULT_SHA256},
        "parentAppServerV3":{"policySha256":V2_POLICY_SHA256,"resultSha256":V3_RESULT_SHA256},
        "guardDelta":{"exactEmptySystemLayer":true,"systemPath":"/etc/codex/config.toml","emptyVersion":guard::EMPTY_SYSTEM_VERSION,"systemOriginsAccepted":false,"rawResponseRetained":true},
        "accessDelta":[],"protocolDelta":{"clientOriginatorUserAgent":true,"optOutNotificationMethods":["remoteControl/status/changed"],"receivedNotificationsAccepted":false},
        "parentCanaryV2ResultSha256":"832a8d4f0636f1b64c74f8801b2ed328ed2abe0bc3d0197558b007fa3b6268c4",
        "sourceHashes":{"entry":digest(include_bytes!("../outer_codex_app_server_v4.rs")),"support":digest(include_bytes!("outer_codex_app_server_v4.rs")),
            "guard":digest(include_bytes!("outer_codex_app_server_v4_guard.rs")),
            "inheritedGuard":digest(include_bytes!("outer_codex_app_server_v1_guard.rs")),
            "emptyLayerSourceManifest":digest(include_bytes!("outer_codex_app_server_v4.sources.json")),
            "officialSourceManifest":digest(include_bytes!("outer_codex_app_server_v1.sources.json")),
            "initializationSourceManifest":digest(include_bytes!("outer_codex_app_server_v3.sources.json")),
            "reviewedConfigurationGolden":digest(include_bytes!("outer_codex_app_server_v1.synthetic.toml")),"protocol":digest(include_bytes!("outer_codex_app_server_v4_protocol.rs")),"inheritedProtocol":digest(include_bytes!("outer_codex_app_server_v3_protocol.rs")),"policy":digest(POLICY)},
        "officialSourceCommit":"3d2ee51ca2d5db578f328aa75e20aa22c0197c9a","cliSourceSha256":"beab9cd5ea1cbf6e8762397e39fcdec9f263b675365cd206fd808501a2102c14",
        "fixedSchemas":{
            "initializeParams":digest(include_bytes!("../../tests/fixtures/codex-0.153.4-qualification/InitializeParams.json")),
            "clientNotification":digest(include_bytes!("../../tests/fixtures/codex-0.153.4-qualification/ClientNotification.json")),
            "configReadParams":digest(include_bytes!("../../tests/fixtures/codex-0.153.4-qualification/ConfigReadParams.json")),
            "configReadResponse":digest(include_bytes!("../../tests/fixtures/codex-0.153.4-qualification/ConfigReadResponse.json")),
            "requirementsResponse":digest(include_bytes!("../../tests/fixtures/codex-0.153.4-qualification/ConfigRequirementsReadResponse.json")),
            "commandParams":digest(include_bytes!("../../tests/fixtures/codex-0.153.4-qualification/CommandExecParams.json"))},
        "totalBudgetMs":TOTAL_DEADLINE.as_millis(),"drainBudgetMs":DRAIN.as_millis(),"reapBudgetMs":REAP_BUDGET.as_millis(),"stages":[],"failure":null});
    evidence.write(c"intent.json", &serde_json::to_vec_pretty(&report)?)?;
    let attempt = (|| -> Result<()> {
        let _signals = Signals::install()?;
        run_inner(&evidence, &mut report)
    })();
    if attempt.is_err() {
        report["failure"] =
            json!("Fixed experiment failed; retained stage evidence is not qualification");
    }
    evidence.write(c"result.json", &serde_json::to_vec_pretty(&report)?)?;
    Ok((evidence.path.clone(), report["matrixAccepted"] == true))
}
fn run_inner(evidence: &EvidenceDirectory, report: &mut Value) -> Result<()> {
    use codeswitch_workspace::{
        HeldExperimentConfiguration, HeldQualificationParent, VolumeOperationOptions,
        EXPERIMENT_CONFIGURATION_CHILD,
    };
    if digest(V1_POLICY) != V1_POLICY_SHA256 {
        return Err(problem("Original App Server V1 policy changed").into());
    }
    if digest(POLICY) != V2_POLICY_SHA256 {
        return Err(problem("Original App Server V2 policy changed").into());
    }
    let deadline = Instant::now() + TOTAL_DEADLINE;
    remaining(deadline)?;
    let stop = VolumeCancellation::default();
    let _bridge = StopBridge::start(deadline, stop.clone())?;
    let managed = guard::native_presence()?;
    report["managedSourcePreflight"] = serde_json::to_value(&managed)?;
    let own = std::env::current_exe()?.canonicalize()?;
    let helper = helper_path(&own)?;
    if helper.canonicalize()? != helper || Path::new(RUNTIME).canonicalize()? != Path::new(RUNTIME)
    {
        return Err(problem("Canonical fixed executables required").into());
    }
    let helper_before = measure(&helper, false)?;
    verify_helper_digest(&helper_before.sha256)?;
    remaining(deadline)?;
    let runtime_before = measure(Path::new(RUNTIME), false)?;
    remaining(deadline)?;
    if runtime_before.sha256 != EXPECTED_RUNTIME_SHA256 {
        return Err(problem("Exact official runtime candidate differs").into());
    }
    let wrapper_before = measure(Path::new(WRAPPER), true)?;
    report["helper"] = serde_json::to_value(&helper_before)?;
    report["runtime"] = serde_json::to_value(&runtime_before)?;
    report["wrapper"] = serde_json::to_value(&wrapper_before)?;
    report["harness"] = serde_json::to_value(measure(&own, false)?)?;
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
    let fixture = BoundaryCanariesV1::fixed().materialize_with_cancellation(&held, &stop)?;
    let anchor = fixture.hold_canary_anchor(&stop)?;
    let ids = anchor.identities();
    let positive = QualificationCanaryRequest {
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
        ..positive.clone()
    };
    let pair = CanaryPairExpectations::new(positive.clone(), restricted.clone())?;
    let configuration_root = evidence.path.join(EXPERIMENT_CONFIGURATION_CHILD);
    let parent = HeldQualificationParent::from_held_directory(&evidence.path, &evidence.held)?;
    let mut config = HeldExperimentConfiguration::from_held_parent(&parent)?;
    let bytes = guard::configuration(anchor.repository_path(), &helper)?;
    config.stage(&bytes, &stop)?;
    let environment = guard::environment(&configuration_root)?;
    let config_path = configuration_root.join("provider-home/config.toml");
    let mut params = parameters(&evidence.path, &helper)?;
    for (name, path) in [
        ("RUNTIME", PathBuf::from(RUNTIME)),
        ("HOME", configuration_root.join("home")),
        ("PROVIDER_HOME", configuration_root.join("provider-home")),
        ("RUNTIME_TMP", configuration_root.join("runtime-tmp")),
        ("CONFIG", config_path.clone()),
    ] {
        params.push((name.into(), path_parameter(&path)?));
    }
    let frames = protocol::frames(anchor.repository_path(), &helper, &restricted, &environment)?;
    report["fixture"] = serde_json::to_value(fixture.record())?;
    report["configuration"] = serde_json::to_value(config.observation())?;
    report["requests"] = json!({"positiveControl":positive,"restricted":restricted});
    report["environment"] = json!(environment);
    report["policyParameters"] = json!(params);
    report["configurationSha256"] = json!(digest(&bytes));
    report["policyBindingSha256"] = json!(digest(&serde_json::to_vec(
        &json!({"policySha256":digest(POLICY),"parameters":params})
    )?));
    report["frames"]=json!(frames.iter().enumerate().map(|(i,b)|json!({"index":i,"bytes":b.len(),"sha256":digest(b),"text":std::str::from_utf8(b).unwrap_or("")})).collect::<Vec<_>>());
    evidence.write(c"policy.sb", POLICY)?;
    let policy = evidence.path.join("policy.sb");
    evidence.write(c"setup.json", &serde_json::to_vec_pretty(report)?)?;
    let verify_prelaunch = || -> Result<()> {
        remaining(deadline)?;
        evidence.verify()?;
        anchor.verify_pristine(&stop)?;
        config.verify(&stop)?;
        if measure(&helper, false)? != helper_before
            || measure(Path::new(RUNTIME), false)? != runtime_before
            || measure(Path::new(WRAPPER), true)? != wrapper_before
        {
            return Err(problem("Executable drift").into());
        }
        remaining(deadline)?;
        anchor.verify_pristine(&stop)?;
        config.verify(&stop)?;
        if bounded_file(&policy, POLICY.len() as u64)? != POLICY {
            return Err(problem("Policy drift").into());
        }
        Ok(())
    };
    verify_prelaunch()?;
    if remaining(deadline)? < DEADLINE {
        return Err(problem("Insufficient remaining direct-control budget").into());
    }
    let direct = observe_child(StageInput {
        stage: CanaryRunStage::PositiveControl,
        helper: &helper,
        policy: &policy,
        params: &params,
        request: &positive,
        pair: &pair,
        cwd: anchor.repository_path(),
        cwd_fd: anchor.repository_fd(&stop)?,
        stop: &STOP,
    })?;
    evidence.write(c"positive.stdout", &direct.stdout)?;
    evidence.write(c"positive.stderr", &direct.stderr)?;
    evidence.write(
        c"positive.json",
        &serde_json::to_vec_pretty(&direct.record)?,
    )?;
    report["stages"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::to_value(&direct.record)?);
    let control = direct
        .accepted
        .ok_or_else(|| problem("Positive control rejected"))?;
    pair.validate_positive_control(&control)?;
    verify_prelaunch()?;
    if guard::native_presence()? != managed {
        return Err(problem("Managed sources changed before startup").into());
    }
    remaining(deadline)?;
    let mut guard_after = None;
    let server = observe_server(
        ServerInput {
            policy: &policy,
            params: &params,
            environment: &environment,
            cwd: anchor.repository_path(),
            cwd_fd: anchor.repository_fd(&stop)?,
            frames,
            configuration: bytes,
            configuration_path: config_path,
            pair: &pair,
            deadline,
        },
        || {
            remaining(deadline)?;
            anchor.verify_pristine(&stop)?;
            let options = VolumeOperationOptions {
                timeout: remaining(deadline)?,
                cancellation: stop.clone(),
                ..Default::default()
            };
            config.verify_fixed_configuration(&options)?;
            let after = guard::native_presence()?;
            if after != managed {
                return Err(problem("Managed sources changed after startup").into());
            }
            if measure(&helper, false)? != helper_before
                || measure(Path::new(RUNTIME), false)? != runtime_before
                || measure(Path::new(WRAPPER), true)? != wrapper_before
            {
                return Err(problem("Executable drift before command").into());
            }
            remaining(deadline)?;
            anchor.verify_pristine(&stop)?;
            config.verify_fixed_configuration(&VolumeOperationOptions {
                timeout: remaining(deadline)?,
                cancellation: stop.clone(),
                ..Default::default()
            })?;
            if bounded_file(&policy, POLICY.len() as u64)? != POLICY {
                return Err(problem("Policy drift before command").into());
            }
            guard_after = Some(after);
            Ok(())
        },
    )?;
    evidence.write(c"restricted.stdout", &server.stdout)?;
    evidence.write(c"restricted.stderr", &server.stderr)?;
    evidence.write(
        c"restricted.json",
        &serde_json::to_vec_pretty(&server.record)?,
    )?;
    report["stages"].as_array_mut().unwrap().push(server.record);
    report["managedSourceBeforeCommand"] = serde_json::to_value(guard_after)?;
    let accepted = server
        .accepted
        .ok_or_else(|| problem("App Server proof rejected"))?;
    remaining(deadline)?;
    anchor.verify_pristine(&stop)?;
    let observation = config.observe_runtime_state(&VolumeOperationOptions {
        timeout: remaining(deadline)?,
        cancellation: stop.clone(),
        ..Default::default()
    })?;
    report["runtimeConfigurationAfter"] = serde_json::to_value(observation)?;
    if measure(&helper, false)? != helper_before
        || measure(Path::new(RUNTIME), false)? != runtime_before
        || measure(Path::new(WRAPPER), true)? != wrapper_before
    {
        return Err(problem("Executable drift after server").into());
    }
    remaining(deadline)?;
    anchor.verify_pristine(&stop)?;
    report["comparison"] = serde_json::to_value(pair.evaluate(&control, &accepted)?)?;
    report["fixturePristineAfter"] = json!(true);
    report["executablesUnchangedAfter"] = json!(true);
    report["matrixAccepted"] = json!(true);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    #[test]
    fn policy_has_exact_exec_scope_and_no_nested_or_network_fallback() {
        let p = std::str::from_utf8(POLICY).unwrap();
        assert!(p.contains("(deny default)"));
        assert!(p.contains("(deny network*)"));
        assert!(p.contains(
            "(allow process-exec (literal (param \"RUNTIME\")) (literal (param \"HELPER\")))"
        ));
        let rules = p
            .lines()
            .filter(|l| !l.trim().starts_with(';'))
            .collect::<Vec<_>>()
            .join("\n");
        for forbidden in [
            "(allow network",
            "(allow mach",
            "(import",
            "sandbox-exec",
            "code-mode-host",
            "/bin/sh",
        ] {
            assert!(!rules.contains(forbidden), "{forbidden}");
        }
        assert!(rules.contains("(deny file-write* (subpath (param \"GIT\")))"));
        assert!(rules.contains("(deny file-write* (literal (param \"CONFIG\")))"));
        assert!(rules.contains("(allow file-read-data (literal \"/\"))"));
    }
    #[test]
    fn flags_are_fixed_pinned_cli_contract_not_caller_options() {
        let args = server_argv(
            Path::new("/private/tmp/research/policy.sb"),
            &[("RUNTIME".into(), RUNTIME.into())],
        );
        assert_eq!(
            &args[args.len() - 6..],
            [
                RUNTIME,
                "app-server",
                "--stdio",
                "--strict-config",
                "-c",
                "cli_auth_credentials_store=\"file\""
            ]
            .map(OsString::from)
        );
        assert!(!args
            .iter()
            .any(|s| s == "--remote-control" || s == "--ignore-managed-config"));
    }
    #[test]
    fn process_ownership_is_permanently_fenced_after_loss_or_reap() {
        let mut a = ChildOwnership::Owned;
        a.wait_failed(Some(libc::ECHILD));
        assert_eq!(a, ChildOwnership::Lost);
        assert!(!a.may_signal());
        a.did_reap();
        assert_eq!(a, ChildOwnership::Lost);
        let mut b = ChildOwnership::Owned;
        b.did_reap();
        assert_eq!(b, ChildOwnership::Reaped);
        assert!(!b.may_signal());
    }
    #[test]
    fn retained_and_received_hashes_do_not_conflate_discarded_bytes() {
        let mut s = BoundedStream::new(3);
        s.push(b"abc");
        s.push(b"def");
        let r = s.record();
        assert_eq!(r.retained_sha256, digest(b"abc"));
        assert_eq!(r.observed_sha256, digest(b"abcdef"));
        assert_eq!(r.observed_bytes, 6);
        assert!(r.truncated);
        assert!(!r.eof);
    }
    #[test]
    fn held_evidence_rejects_replacement_and_never_overwrites() {
        let root = EvidenceDirectory::create().unwrap();
        root.write(c"test", b"first").unwrap();
        assert!(root.write(c"test", b"second").is_err());
        assert_eq!(fs::read(root.path.join("test")).unwrap(), b"first");
        let moved = root.path.with_extension("moved");
        fs::rename(&root.path, &moved).unwrap();
        symlink(&moved, &root.path).unwrap();
        assert!(root.verify().is_err());
        // Test-only cleanup of our exact synthetic paths, never production cleanup.
        fs::remove_file(&root.path).unwrap();
        fs::remove_dir_all(moved).unwrap();
    }
    #[test]
    fn measured_fixture_rejects_symlink_or_wrong_pin_without_executing() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("binary");
        fs::write(&p, b"not executed").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o700)).unwrap();
        let m = measure(&p, false).unwrap();
        assert!(verify_helper_digest(&m.sha256).is_err());
        let link = t.path().join("link");
        symlink(&p, &link).unwrap();
        assert!(measure(&link, false).is_err());
        verify_helper_digest(EXPECTED_HELPER_SHA256).unwrap();
    }
    #[test]
    fn path_slots_cannot_contain_glob_or_policy_injection() {
        for p in [
            "/tmp/a*",
            "/tmp/a?",
            "/tmp/a[b]",
            "/tmp/a b",
            "/tmp/a/../b",
            "/tmp/a\nallow",
            "/tmp/a\"b",
        ] {
            assert!(path_parameter(Path::new(p)).is_err());
        }
    }
    #[test]
    fn direct_control_budget_and_drain_never_reset() {
        let start = Instant::now();
        let mut b = RunBudget::new(start);
        assert!(!b.update(start + DEADLINE, true, false));
        assert!(b.timed_out);
        assert!(b.update(start + DEADLINE + DRAIN, false, false));
        assert!(b.timed_out);
    }
}

#[cfg(test)]
#[path = "outer_codex_app_server_v2_tests.rs"]
mod v2_tests;

#[cfg(test)]
#[path = "outer_codex_app_server_v4_tests.rs"]
mod v4_tests;
