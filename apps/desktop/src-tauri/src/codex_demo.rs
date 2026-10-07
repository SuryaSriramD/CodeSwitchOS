//! Explicit disposable-fixture demo of the official CLI. This module does not
//! enroll a production worker, reuse an experiment, or claim native qualification.
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use tauri::State;
use uuid::Uuid;

type Result<T> = std::result::Result<T, String>;
const VERSION: &str = "0.153.4";
const MAX_EVENTS: usize = 128;
const MAX_TEXT: usize = 4096;
const MAX_OUTPUT: usize = 2 * 1024 * 1024;
const MAX_DIFF: usize = 128 * 1024;
const MAX_JOURNAL: usize = 1024 * 1024;
const PROMPT: &str = "Implement the All / Open / Done task filter in task-filter.mjs. All must return every task; Open must show only tasks whose done value is false; Done must show only tasks whose done value is true. Preserve the input data and original ordering. Use the supplied tasks rather than hard-coded IDs. Modify only task-filter.mjs. Keep the interface, seeded tasks, tests, and all other files unchanged. Do not install packages, contact external services, or create background processes. From the current demo directory run exactly this command:\nnode --test filter.demo-check.mjs\nReport the result. Do not commit changes.";
const FILES: &[(&str, &str)] = &[
    (
        "index.html",
        include_str!("../../../../demo-projects/task-board/index.html"),
    ),
    (
        "styles.css",
        include_str!("../../../../demo-projects/task-board/styles.css"),
    ),
    (
        "app.mjs",
        include_str!("../../../../demo-projects/task-board/app.mjs"),
    ),
    (
        "tasks.mjs",
        include_str!("../../../../demo-projects/task-board/tasks.mjs"),
    ),
    (
        "task-filter.mjs",
        include_str!("../../../../demo-projects/task-board/task-filter.mjs"),
    ),
    (
        "filter.demo-check.mjs",
        include_str!("../../../../demo-projects/task-board/filter.demo-check.mjs"),
    ),
    (
        "README.md",
        include_str!("../../../../demo-projects/task-board/README.md"),
    ),
];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum DemoPhase {
    Preparing,
    Running,
    Completed,
    Failed,
    Stopping,
    Stopped,
    Interrupted,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum DemoEventKind {
    Message,
    Command,
    File,
    Status,
    Error,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DemoEvent {
    pub sequence: u64,
    pub kind: DemoEventKind,
    pub text: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DemoUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_input_tokens: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DemoCheck {
    pub success: bool,
    pub output: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DemoRun {
    pub id: String,
    pub phase: DemoPhase,
    pub directory: String,
    pub events: Vec<DemoEvent>,
    pub usage: Option<DemoUsage>,
    pub diff: Option<String>,
    pub error: Option<String>,
    pub check: Option<DemoCheck>,
}
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DemoStatus {
    pub runtime_available: bool,
    pub signed_in: bool,
    pub runtime_version: Option<String>,
    pub error: Option<String>,
    pub run: Option<DemoRun>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartRequest {
    pub command_id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StopRequest {
    pub run_id: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SavedRun {
    command_id: String,
    run: DemoRun,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Journal {
    revision: u64,
    runs: Vec<SavedRun>,
}
struct Inner {
    journal: Journal,
    status: DemoStatus,
    inspected: Option<Instant>,
    stop: Option<Arc<AtomicBool>>,
    storage_failed: bool,
}
struct Service {
    root: PathBuf,
    root_identity: (u64, u64),
    _lock: File,
    tools: Tools,
    inner: Mutex<Inner>,
    inspection: Mutex<()>,
}
#[derive(Clone)]
pub(crate) struct Tools {
    pub(crate) codex: Option<PathBuf>,
    pub(crate) git: Option<PathBuf>,
    pub(crate) home: PathBuf,
    pub(crate) path: OsString,
    pub(crate) timeout: Duration,
}
#[derive(Default)]
pub struct DemoBroker {
    service: Mutex<Option<Arc<Service>>>,
}

impl DemoBroker {
    fn open(&self, base: PathBuf) -> Result<Arc<Service>> {
        let mut slot = self
            .service
            .lock()
            .map_err(|_| "Demo ownership is unavailable")?;
        if let Some(service) = &*slot {
            return Ok(Arc::clone(service));
        }
        let service = Arc::new(Service::open(base.join("demo-runs"), Tools::discover())?);
        *slot = Some(Arc::clone(&service));
        Ok(service)
    }
    pub fn shutdown(&self) {
        if let Ok(slot) = self.service.lock() {
            if let Some(service) = &*slot {
                if let Ok(inner) = service.inner.lock() {
                    if let Some(stop) = &inner.stop {
                        stop.store(true, Ordering::Release);
                    }
                }
            }
        }
    }
}
fn private_directory(path: &Path) -> Result<()> {
    if !path.exists() {
        fs::create_dir_all(path).map_err(|_| "Could not create the private demo directory")?;
    }
    let meta = fs::symlink_metadata(path).map_err(|_| "Could not inspect the demo directory")?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err("Demo directory identity is invalid".into());
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        .map_err(|_| "Could not protect the demo directory".into())
}
fn identity(path: &Path) -> Result<(u64, u64)> {
    let m = fs::symlink_metadata(path).map_err(|_| "Demo directory is unavailable")?;
    if !m.is_dir() || m.file_type().is_symlink() {
        return Err("Demo directory was replaced".into());
    }
    Ok((m.dev(), m.ino()))
}
pub(crate) fn safe(bytes: &[u8], cap: usize) -> String {
    let value = String::from_utf8_lossy(&bytes[..bytes.len().min(cap)]);
    codeswitch_storage::redact_text(&value)
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .take(cap)
        .collect()
}
fn checked_uuid(value: &str) -> Result<Uuid> {
    let id = Uuid::parse_str(value).map_err(|_| "A valid demo request identity is required")?;
    if id.is_nil() || id.to_string() != value {
        return Err("A canonical demo request identity is required".into());
    }
    Ok(id)
}
fn read_file(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| "A demo file is unavailable")?;
    let before = file
        .metadata()
        .map_err(|_| "A demo file cannot be inspected")?;
    if !before.is_file() || before.nlink() != 1 || before.len() > limit as u64 {
        return Err("A demo file exceeded its permitted shape or size".into());
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "A demo file could not be read")?;
    let after = file
        .metadata()
        .map_err(|_| "A demo file cannot be inspected")?;
    let current =
        fs::symlink_metadata(path).map_err(|_| "A demo file was replaced during inspection")?;
    if bytes.len() > limit
        || before.len() != after.len()
        || before.mtime() != after.mtime()
        || before.mtime_nsec() != after.mtime_nsec()
        || before.ctime() != after.ctime()
        || before.ctime_nsec() != after.ctime_nsec()
        || current.dev() != before.dev()
        || current.ino() != before.ino()
    {
        return Err("A demo file changed during inspection".into());
    }
    Ok(bytes)
}
impl Service {
    fn open(root: PathBuf, tools: Tools) -> Result<Self> {
        private_directory(&root)?;
        let root = root
            .canonicalize()
            .map_err(|_| "Demo directory is unavailable")?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(root.join("owner.lock"))
            .map_err(|_| "Demo ownership is unavailable")?;
        lock.try_lock_exclusive()
            .map_err(|_| "Another app instance owns this demo")?;
        let mut journal: Journal = if root.join("journal.json").exists() {
            serde_json::from_slice(&read_file(&root.join("journal.json"), MAX_JOURNAL)?)
                .map_err(|_| "Demo history is invalid; no new run will be started")?
        } else {
            Journal::default()
        };
        if journal.runs.len() > 16 {
            return Err("Demo history exceeds its limit".into());
        }
        let mut commands = std::collections::BTreeSet::new();
        let mut ids = std::collections::BTreeSet::new();
        for saved in &mut journal.runs {
            checked_uuid(&saved.command_id)?;
            checked_uuid(&saved.run.id)?;
            if !commands.insert(saved.command_id.clone())
                || !ids.insert(saved.run.id.clone())
                || saved.run.directory
                    != root.join(&saved.run.id).join("workspace").to_string_lossy()
                || saved.run.events.len() > MAX_EVENTS
                || saved
                    .run
                    .events
                    .windows(2)
                    .any(|w| w[0].sequence >= w[1].sequence)
                || saved.run.events.iter().any(|e| e.text.len() > MAX_TEXT * 4)
                || saved
                    .run
                    .diff
                    .as_ref()
                    .is_some_and(|s| s.len() > MAX_DIFF * 4)
            {
                return Err("Demo history is invalid; no run will be replayed".into());
            }
            if matches!(
                saved.run.phase,
                DemoPhase::Preparing | DemoPhase::Running | DemoPhase::Stopping
            ) {
                saved.run.phase = DemoPhase::Interrupted;
                saved.run.error = Some("The app restarted before completion was confirmed. This run will not be replayed. Keep its folder for inspection.".into());
            }
        }
        let service = Self {
            root_identity: identity(&root)?,
            root,
            _lock: lock,
            tools,
            inner: Mutex::new(Inner {
                journal,
                status: DemoStatus::default(),
                inspected: None,
                stop: None,
                storage_failed: false,
            }),
            inspection: Mutex::new(()),
        };
        {
            let mut inner = service
                .inner
                .lock()
                .map_err(|_| "Demo state is unavailable")?;
            service.save(&mut inner)?;
        }
        Ok(service)
    }
    fn save(&self, inner: &mut Inner) -> Result<()> {
        let result = (|| {
            if identity(&self.root)? != self.root_identity {
                return Err("Demo directory was replaced".into());
            }
            inner.journal.revision = inner
                .journal
                .revision
                .checked_add(1)
                .ok_or("Demo history limit reached")?;
            let bytes =
                serde_json::to_vec(&inner.journal).map_err(|_| "Could not encode demo history")?;
            if bytes.len() > MAX_JOURNAL {
                return Err("Demo history reached its size limit".into());
            }
            let path = self.root.join(format!("journal-{}.tmp", Uuid::new_v4()));
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(&path)
                .map_err(|_| "Could not retain demo history")?;
            file.write_all(&bytes)
                .and_then(|_| file.sync_all())
                .map_err(|_| "Could not synchronize demo history")?;
            fs::rename(&path, self.root.join("journal.json"))
                .map_err(|_| "Could not publish demo history")?;
            File::open(&self.root)
                .and_then(|f| f.sync_all())
                .map_err(|_| "Could not synchronize demo history")?;
            Ok(())
        })();
        if result.is_err() {
            inner.storage_failed = true;
            if let Some(stop) = &inner.stop {
                stop.store(true, Ordering::Release);
            }
        }
        result
    }
    fn status(&self, refresh: bool) -> Result<DemoStatus> {
        if refresh {
            self.inspect(false)?;
        }
        let inner = self.inner.lock().map_err(|_| "Demo state is unavailable")?;
        let mut status = inner.status.clone();
        status.run = inner.journal.runs.last().map(|v| v.run.clone());
        if inner.storage_failed {
            status.error = Some("Demo history could not be retained. Execution is stopped; inspect the original run before continuing.".into());
        }
        Ok(status)
    }
    fn inspect(&self, force: bool) -> Result<()> {
        let _lane = self
            .inspection
            .lock()
            .map_err(|_| "Runtime inspection is unavailable")?;
        {
            let inner = self.inner.lock().map_err(|_| "Demo state is unavailable")?;
            if !force
                && (inner.stop.is_some()
                    || inner
                        .inspected
                        .is_some_and(|at| at.elapsed() < Duration::from_secs(30)))
            {
                return Ok(());
            }
        }
        let mut status = DemoStatus::default();
        if let Some(program) = &self.tools.codex {
            status.runtime_available = true;
            let cancelled = AtomicBool::new(false);
            let version = run_child(
                &self.tools,
                program,
                &self.root,
                &["--version".into()],
                Duration::from_secs(8),
                16384,
                &cancelled,
                |_| Ok(()),
            );
            match version {
                Ok(output) if output.code == Some(0) && !output.uncertain => {
                    let text = String::from_utf8_lossy(&output.stdout);
                    let version = text.trim().strip_prefix("codex-cli ");
                    if version.is_some_and(|v| {
                        v.len() <= 48
                            && v.bytes()
                                .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c))
                    }) {
                        status.runtime_version = version.map(str::to_owned);
                    } else {
                        status.error = Some(
                            "Installed Codex returned an unsupported version response.".into(),
                        );
                    }
                }
                _ => status.error = Some("Could not inspect the installed Codex runtime.".into()),
            }
            if status.runtime_version.as_deref() == Some(VERSION) {
                let login = run_child(
                    &self.tools,
                    program,
                    &self.root,
                    &["login".into(), "status".into()],
                    Duration::from_secs(8),
                    16384,
                    &cancelled,
                    |_| Ok(()),
                );
                status.signed_in = login.is_ok_and(|output| {
                    output.code == Some(0)
                        && !output.uncertain
                        && [output.stdout, output.stderr].iter().any(|bytes| {
                            String::from_utf8_lossy(bytes).trim() == "Logged in using ChatGPT"
                        })
                });
                if !status.signed_in {
                    status.error = Some("Sign in to the official Codex CLI with ChatGPT, then refresh. This demo does not accept API-key authentication.".into());
                }
            } else if status.error.is_none() {
                status.error = Some(format!(
                    "This demo requires the tested Codex {VERSION} runtime."
                ));
            }
        } else {
            status.error = Some(
                "Install the official Codex CLI in /opt/homebrew/bin or /usr/local/bin.".into(),
            );
        }
        let mut inner = self.inner.lock().map_err(|_| "Demo state is unavailable")?;
        inner.status = status;
        inner.inspected = Some(Instant::now());
        Ok(())
    }
    fn start(self: &Arc<Self>, request: StartRequest) -> Result<DemoStatus> {
        self.start_with_policy_gate(request, || self.require_runtime_policy())
    }
    fn start_with_policy_gate(
        self: &Arc<Self>,
        request: StartRequest,
        policy: impl FnOnce() -> Result<()>,
    ) -> Result<DemoStatus> {
        checked_uuid(&request.command_id)?;
        {
            let inner = self.inner.lock().map_err(|_| "Demo state is unavailable")?;
            if let Some(saved) = inner
                .journal
                .runs
                .iter()
                .find(|s| s.command_id == request.command_id)
            {
                let mut status = inner.status.clone();
                status.run = Some(saved.run.clone());
                return Ok(status);
            }
            if inner.storage_failed
                || inner.journal.runs.iter().any(|s| {
                    matches!(
                        s.run.phase,
                        DemoPhase::Preparing
                            | DemoPhase::Running
                            | DemoPhase::Stopping
                            | DemoPhase::Interrupted
                    )
                })
            {
                return Err(
                    "An existing demo run still owns its outcome. Do not retry an interrupted run."
                        .into(),
                );
            }
        }
        // This retired diagnostic owner has no durable publisher-policy
        // binding. Original receipt reads above and Stop remain available.
        // Never let its registered IPC bypass the production inference gate.
        policy()?;
        self.inspect(true)?;
        let mut inner = self.inner.lock().map_err(|_| "Demo state is unavailable")?;
        if let Some(saved) = inner
            .journal
            .runs
            .iter()
            .find(|s| s.command_id == request.command_id)
        {
            let mut status = inner.status.clone();
            status.run = Some(saved.run.clone());
            return Ok(status);
        }
        if inner.storage_failed
            || inner.stop.is_some()
            || inner
                .journal
                .runs
                .iter()
                .any(|s| s.run.phase == DemoPhase::Interrupted)
        {
            return Err("A demo run is already active or needs inspection.".into());
        }
        if !inner.status.signed_in || inner.status.runtime_version.as_deref() != Some(VERSION) {
            return Ok(inner.status.clone());
        }
        let preflight_error = if self.tools.git.is_none() {
            Some("Git is required to prepare and inspect the demo fixture.")
        } else if inner.journal.runs.len() >= 16 {
            Some("This development demo has reached its sixteen-run history limit.")
        } else {
            None
        };
        if let Some(error) = preflight_error {
            // No receipt or owner has been created for this command. An explicit
            // no-run reply lets the caller distinguish this from a lost response.
            let mut status = inner.status.clone();
            status.error = Some(error.into());
            status.run = None;
            return Ok(status);
        }
        let id = Uuid::new_v4().to_string();
        let directory = self.root.join(&id).join("workspace");
        let stop = Arc::new(AtomicBool::new(false));
        inner.stop = Some(Arc::clone(&stop));
        inner.journal.runs.push(SavedRun {
            command_id: request.command_id,
            run: DemoRun {
                id: id.clone(),
                phase: DemoPhase::Preparing,
                directory: directory.to_string_lossy().into_owned(),
                events: vec![],
                usage: None,
                diff: None,
                error: None,
                check: None,
            },
        });
        self.save(&mut inner)?;
        drop(inner);
        let service = Arc::clone(self);
        let thread_id = id.clone();
        if thread::Builder::new().name("codeswitch-codex-demo".into()).spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| service.perform(&thread_id, &stop)));
            if !matches!(outcome, Ok(Ok(()))) { let _ = service.update(&thread_id, |run| { run.phase = DemoPhase::Interrupted; run.error = Some("Demo completion could not be confirmed. No retry or cleanup will be automatic.".into()); }); }
            if let Ok(mut inner) = service.inner.lock() { inner.stop = None; }
        }).is_err() { self.update(&id, |run| { run.phase = DemoPhase::Failed; run.error = Some("The demo owner could not start. Codex was not launched.".into()); })?; self.inner.lock().map_err(|_| "Demo state is unavailable")?.stop = None; }
        self.status(false)
    }
    fn require_runtime_policy(&self) -> Result<()> {
        Err("New demo inference is unavailable: this legacy owner has no signed runtime policy binding. Use the current conversation path after publisher policy provisioning. Existing history and Stop remain available.".into())
    }
    fn update(&self, id: &str, change: impl FnOnce(&mut DemoRun)) -> Result<()> {
        let mut inner = self.inner.lock().map_err(|_| "Demo state is unavailable")?;
        if inner.storage_failed {
            return Err("Demo history is unavailable".into());
        }
        let run = &mut inner
            .journal
            .runs
            .iter_mut()
            .find(|s| s.run.id == id)
            .ok_or("Unknown demo run")?
            .run;
        change(run);
        self.save(&mut inner)
    }
    fn stop(&self, request: StopRequest) -> Result<DemoStatus> {
        checked_uuid(&request.run_id)?;
        let mut inner = self.inner.lock().map_err(|_| "Demo state is unavailable")?;
        let stop = inner.stop.clone();
        let saved = inner
            .journal
            .runs
            .last_mut()
            .filter(|s| s.run.id == request.run_id)
            .ok_or("This is not the current demo run")?;
        if matches!(
            saved.run.phase,
            DemoPhase::Preparing | DemoPhase::Running | DemoPhase::Stopping
        ) {
            if let Some(stop) = stop {
                stop.store(true, Ordering::Release);
                saved.run.phase = DemoPhase::Stopping;
                self.save(&mut inner)?;
            }
        }
        drop(inner);
        self.status(false)
    }
    fn perform(&self, id: &str, stop: &AtomicBool) -> Result<()> {
        let directory = self.root.join(id).join("workspace");
        let baseline = match self.prepare(&directory, stop) {
            Ok(baseline) => baseline,
            Err(error) => {
                return self.update(id, |run| {
                    run.phase = if stop.load(Ordering::Acquire) {
                        DemoPhase::Stopped
                    } else {
                        DemoPhase::Failed
                    };
                    run.error = Some(error);
                })
            }
        };
        if stop.load(Ordering::Acquire) {
            return self.update(id, |run| run.phase = DemoPhase::Stopped);
        }
        let workspace_identity = identity(&directory)?;
        self.update(id, |run| { run.phase = DemoPhase::Running; event(run, DemoEventKind::Status, "Running the official Codex CLI in a disposable demo folder. Tests remain inside its sandbox."); })?;
        let args = exec_arguments();
        let mut protocol = Protocol::new(&directory);
        let output = run_child(
            &self.tools,
            self.tools.codex.as_ref().ok_or("Codex is unavailable")?,
            &directory,
            &args,
            self.tools.timeout,
            MAX_OUTPUT,
            stop,
            |line| {
                let facts = protocol.accept(line)?;
                self.update(id, |run| apply_facts(run, facts))
            },
        )?;
        if output.uncertain {
            return self.update(id, |run| { run.phase = DemoPhase::Interrupted; run.error = Some("The demo timed out or its process/output could not be completely observed. Keep the folder for inspection; this run will not be retried.".into()); });
        }
        if stop.load(Ordering::Acquire) {
            return self.update(id, |run| { run.phase = DemoPhase::Stopped; event(run, DemoEventKind::Status, "Stop requested; the owned CLI process group was stopped. The demo folder is retained."); });
        }
        if output.code != Some(0) || !protocol.completed || protocol.failed {
            return self.update(id, |run| {
                run.phase = DemoPhase::Failed;
                run.check = None;
                run.error = Some(
                    protocol
                        .error
                        .clone()
                        .unwrap_or_else(|| failure_class(&output.stderr)),
                );
            });
        }
        if identity(&directory)? != workspace_identity {
            return Err("Demo working directory was replaced".into());
        }
        let verified = self.verify_fixture(&directory, &baseline, stop);
        match verified {
            Ok(diff) => self.update(id, |run| { run.diff = Some(diff); run.phase = if run.check.as_ref().is_some_and(|check| !check.success) { DemoPhase::Failed } else { DemoPhase::Completed };
                event(run, DemoEventKind::Status, "Codex completed. Native inspection verified the protected fixture files and captured the diff. Any test result shown is reported by Codex, not an independent host execution."); }),
            Err(error) => self.update(id, |run| { run.phase = DemoPhase::Failed; run.check = None; run.error = Some(error); }),
        }
    }
    fn git(&self, directory: &Path, args: &[&str], stop: &AtomicBool) -> Result<Vec<u8>> {
        let mut values: Vec<OsString> = [
            "--no-pager",
            "--literal-pathspecs",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "user.name=CodeSwitchOS Demo",
            "-c",
            "user.email=demo@codeswitchos.invalid",
        ]
        .iter()
        .map(OsString::from)
        .collect();
        values.extend(args.iter().map(OsString::from));
        let output = run_child(
            &self.tools,
            self.tools.git.as_ref().ok_or("Git is unavailable")?,
            directory,
            &values,
            Duration::from_secs(20),
            MAX_DIFF,
            stop,
            |_| Ok(()),
        )?;
        if output.uncertain || output.code != Some(0) {
            return Err("The fixture Git operation could not be verified.".into());
        }
        Ok(output.stdout)
    }
    fn prepare(&self, directory: &Path, stop: &AtomicBool) -> Result<Baseline> {
        if directory.exists() {
            return Err("The demo fixture already exists; it will not be reused.".into());
        }
        private_directory(directory)?;
        for (name, bytes) in FILES {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(directory.join(name))
                .map_err(|_| "Could not create a fixture file")?;
            file.write_all(bytes.as_bytes())
                .and_then(|_| file.sync_all())
                .map_err(|_| "Could not retain the fixture baseline")?;
        }
        self.git(directory, &["init", "-b", "demo"], stop)?;
        self.git(directory, &["config", "core.autocrlf", "false"], stop)?;
        self.git(directory, &["add", "--", "."], stop)?;
        self.git(
            directory,
            &["commit", "-m", "CodeSwitchOS fixed public demo baseline"],
            stop,
        )?;
        Ok(Baseline {
            git_identity: identity(&directory.join(".git"))?,
            config: read_file(&directory.join(".git/config"), 16384)?,
            head: self.git(directory, &["rev-parse", "HEAD"], stop)?,
        })
    }
    fn verify_fixture(
        &self,
        directory: &Path,
        baseline: &Baseline,
        stop: &AtomicBool,
    ) -> Result<String> {
        if identity(&directory.join(".git"))? != baseline.git_identity
            || read_file(&directory.join(".git/config"), 16384)? != baseline.config
        {
            return Err("The demo changed its Git baseline configuration.".into());
        }
        if self.git(directory, &["rev-parse", "HEAD"], stop)? != baseline.head {
            return Err("The demo changed its baseline commit. Its changes cannot be presented as the original turn diff.".into());
        }
        for (name, bytes) in FILES {
            let actual = read_file(&directory.join(name), MAX_DIFF)?;
            if *name != "task-filter.mjs" && actual != bytes.as_bytes() {
                return Err(format!(
                    "The demo changed protected file {name}. Test reports are not accepted."
                ));
            }
        }
        let names = fs::read_dir(directory)
            .map_err(|_| "Could not inspect fixture files")?
            .map(|entry| entry.map(|e| e.file_name()))
            .collect::<std::io::Result<Vec<_>>>()
            .map_err(|_| "Could not inspect fixture files")?;
        if names
            .iter()
            .any(|name| name != ".git" && !FILES.iter().any(|(expected, _)| name == expected))
        {
            return Err(
                "The demo produced an unexpected file. Inspect the retained folder.".into(),
            );
        }
        let status = self.git(
            directory,
            &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
            stop,
        )?;
        if status
            .split(|c| *c == 0)
            .filter(|s| !s.is_empty())
            .any(|record| record.len() < 4 || &record[3..] != b"task-filter.mjs")
        {
            return Err("The demo changed files outside its allowed filter module.".into());
        }
        if status.is_empty() {
            return Err("Codex completed without a change to the demo filter.".into());
        }
        let diff = self.git(
            directory,
            &[
                "diff",
                "HEAD",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                "--",
                "task-filter.mjs",
            ],
            stop,
        )?;
        Ok(safe(&diff, MAX_DIFF))
    }
}

struct Baseline {
    git_identity: (u64, u64),
    config: Vec<u8>,
    head: Vec<u8>,
}
fn exec_arguments() -> Vec<OsString> {
    [
        "exec",
        "--ignore-user-config",
        "--json",
        "--ephemeral",
        "--sandbox",
        "workspace-write",
        "-c",
        "approval_policy=\"never\"",
        "-c",
        "model_provider=\"openai\"",
        "-c",
        "sandbox_workspace_write.network_access=false",
        PROMPT,
    ]
    .iter()
    .map(OsString::from)
    .collect()
}
fn failure_class(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr).to_lowercase();
    let cause = if text.contains("rate limit") || text.contains("usage limit") {
        "Codex reported a usage or rate limit."
    } else if text.contains("unauthorized")
        || text.contains("authentication")
        || text.contains("token expired")
    {
        "Codex authentication failed. Check the official CLI sign-in."
    } else if text.contains("sandbox") || text.contains("operation not permitted") {
        "The official Codex sandbox could not complete the command."
    } else if text.contains("model")
        && (text.contains("not found") || text.contains("not supported"))
    {
        "The configured Codex model is unavailable."
    } else {
        "Codex did not report a successful complete turn. Inspect its recorded events; this run will not be replayed."
    };
    cause.into()
}

fn event(run: &mut DemoRun, kind: DemoEventKind, text: &str) {
    let sequence = run
        .events
        .last()
        .map_or(1, |e| e.sequence.saturating_add(1));
    if run.events.len() >= MAX_EVENTS {
        run.events.remove(0);
    }
    run.events.push(DemoEvent {
        sequence,
        kind,
        text: safe(text.as_bytes(), MAX_TEXT),
    });
}
struct Protocol {
    completed: bool,
    failed: bool,
    error: Option<String>,
    directory: String,
}
#[derive(Default)]
struct Facts {
    event: Option<(DemoEventKind, String)>,
    usage: Option<DemoUsage>,
    check: Option<DemoCheck>,
    clear_check: bool,
}
fn apply_facts(run: &mut DemoRun, facts: Facts) {
    if let Some((kind, text)) = facts.event {
        event(run, kind, &text);
    }
    if facts.usage.is_some() {
        run.usage = facts.usage;
    }
    if facts.clear_check {
        run.check = None;
    }
    if facts.check.is_some() {
        run.check = facts.check;
    }
}
impl Protocol {
    fn new(directory: &Path) -> Self {
        Self {
            completed: false,
            failed: false,
            error: None,
            directory: directory.to_string_lossy().into_owned(),
        }
    }
    fn accept(&mut self, bytes: &[u8]) -> Result<Facts> {
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|_| "Codex returned malformed JSONL")?;
        let kind = value
            .get("type")
            .and_then(|v| v.as_str())
            .ok_or("Codex returned an untyped event")?;
        let mut facts = Facts::default();
        match kind {
            "thread.started" | "turn.started" => {
                facts.event = Some((
                    DemoEventKind::Status,
                    "Codex accepted the demo turn.".into(),
                ))
            }
            "turn.completed" => {
                if self.completed {
                    return Err("Duplicate completion event".into());
                }
                self.completed = true;
                if let Some(usage) = value.get("usage") {
                    let read = |key| {
                        usage
                            .get(key)
                            .and_then(|v| v.as_u64())
                            .filter(|v| *v <= 9_007_199_254_740_991)
                            .ok_or("Codex returned invalid usage")
                    };
                    facts.usage = Some(DemoUsage {
                        input_tokens: read("input_tokens")?,
                        output_tokens: read("output_tokens")?,
                        cached_input_tokens: read("cached_input_tokens")?,
                    });
                }
            }
            "turn.failed" | "error" => {
                self.failed = true;
                let message = value
                    .pointer("/error/message")
                    .or_else(|| value.get("message"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("Codex reported that the demo turn could not complete.");
                let message = safe(message.as_bytes(), MAX_TEXT);
                self.error = Some(message.clone());
                facts.clear_check = true;
                facts.event = Some((DemoEventKind::Error, message));
            }
            "item.started" | "item.updated" | "item.completed" => {
                let item = value.get("item").ok_or("Codex event has no item")?;
                match item.get("type").and_then(|v| v.as_str()) {
                    Some("agent_message") if kind == "item.completed" => {
                        if let Some(text) = item.get("text").and_then(|v| v.as_str()) {
                            facts.event =
                                Some((DemoEventKind::Message, safe(text.as_bytes(), MAX_TEXT)));
                        }
                    }
                    Some("command_execution") if kind == "item.completed" => {
                        let command = item.get("command").and_then(|v| v.as_str()).unwrap_or("");
                        let output = item
                            .get("aggregated_output")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        facts.event = Some((
                            DemoEventKind::Command,
                            safe(format!("{command}\n{output}").as_bytes(), MAX_TEXT),
                        ));
                        facts.clear_check = true;
                        // Exec's ordinary command event has no cwd. Such output is
                        // shown as reported evidence, but has no check verdict.
                        let expected = [
                            "node --test filter.demo-check.mjs",
                            "/bin/zsh -lc 'node --test filter.demo-check.mjs'",
                            "/bin/bash -lc 'node --test filter.demo-check.mjs'",
                        ];
                        if expected.contains(&command)
                            && item.get("cwd").and_then(|v| v.as_str())
                                == Some(self.directory.as_str())
                            && item.get("status").and_then(|v| v.as_str()) == Some("completed")
                        {
                            if let (Some(code), Some(output)) = (
                                item.get("exit_code").and_then(|v| v.as_i64()),
                                item.get("aggregated_output").and_then(|v| v.as_str()),
                            ) {
                                facts.check = Some(DemoCheck {
                                    success: code == 0,
                                    output: safe(output.as_bytes(), 16384),
                                });
                            }
                        }
                    }
                    Some("file_change") if kind == "item.completed" => {
                        facts.clear_check = true;
                        facts.event = Some((DemoEventKind::File, "Codex reported file changes. Native inspection will check the retained fixture after completion.".into()));
                    }
                    Some("command_execution" | "file_change") => {
                        facts.clear_check = true;
                    }
                    Some("reasoning" | "todo_list" | "agent_message") => {}
                    _ => return Err("Codex requested an unsupported demo surface".into()),
                }
            }
            _ => return Err("Codex returned an unsupported demo event".into()),
        }
        Ok(facts)
    }
}

impl Tools {
    pub(crate) fn discover() -> Self {
        let find = |names: &[&str]| {
            names.iter().find_map(|name| {
                let path = Path::new(name).canonicalize().ok()?;
                let meta = fs::metadata(&path).ok()?;
                (meta.is_file() && meta.mode() & 0o111 != 0).then_some(path)
            })
        };
        Self {
            codex: find(&["/opt/homebrew/bin/codex", "/usr/local/bin/codex"]),
            git: find(&[
                "/opt/homebrew/bin/git",
                "/usr/local/bin/git",
                "/usr/bin/git",
            ]),
            home: std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_default(),
            path: "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin".into(),
            timeout: Duration::from_secs(600),
        }
    }
    fn command(&self, program: &Path, cwd: &Path, args: &[OsString]) -> Command {
        let mut command = Command::new(program);
        command
            .current_dir(cwd)
            .args(args)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", &self.path)
            .env("LANG", "en_US.UTF-8")
            .env("LC_ALL", "en_US.UTF-8")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        command
    }
}
pub(crate) struct ChildOutput {
    pub(crate) code: Option<i32>,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
    pub(crate) uncertain: bool,
}
struct OwnedChild {
    child: Child,
    reaped: bool,
}
impl OwnedChild {
    fn observe(&mut self) -> Result<bool> {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let observed = unsafe {
            libc::waitid(
                libc::P_PID,
                self.child.id(),
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if observed < 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD) {
                self.reaped = true;
            }
            return Err("Owned Codex process is no longer observable".into());
        }
        Ok(info.si_signo != 0)
    }
    fn terminate(&mut self) {
        if !self.reaped && self.observe().is_ok() {
            unsafe {
                libc::kill(-(self.child.id() as i32), libc::SIGKILL);
            }
            let _ = self.child.kill();
        }
    }
}
impl Drop for OwnedChild {
    fn drop(&mut self) {
        if self.reaped {
            return;
        }
        self.terminate();
        let deadline = Instant::now() + Duration::from_secs(1);
        while !self.reaped && Instant::now() < deadline {
            match self.child.try_wait() {
                Ok(Some(_)) => self.reaped = true,
                Err(_) => break,
                Ok(None) => thread::sleep(Duration::from_millis(5)),
            }
        }
    }
}
fn nonblocking(fd: i32) -> Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err("Could not prepare bounded Codex pipes".into());
    }
    Ok(())
}
fn drain(pipe: &mut impl Read, output: &mut Vec<u8>, budget: &mut usize) -> Result<bool> {
    let mut buffer = [0u8; 8192];
    for _ in 0..16 {
        match pipe.read(&mut buffer) {
            Ok(0) => return Ok(true),
            Ok(size) => {
                if size > *budget {
                    return Err("Codex output exceeded its bound".into());
                }
                output.extend_from_slice(&buffer[..size]);
                *budget -= size;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err("Codex output could not be observed".into()),
        }
    }
    Ok(false)
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_child(
    tools: &Tools,
    program: &Path,
    cwd: &Path,
    args: &[OsString],
    timeout: Duration,
    limit: usize,
    stop: &AtomicBool,
    line: impl FnMut(&[u8]) -> Result<()>,
) -> Result<ChildOutput> {
    run_cli_child(
        tools,
        program,
        cwd,
        args,
        timeout,
        limit,
        stop,
        &[],
        false,
        line,
    )
}

/// Shared bounded subprocess owner. Chat supplies prompts through stdin and may
/// retain normal Git identity/configuration; the fixture keeps its fixed Git environment.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_cli_child(
    tools: &Tools,
    program: &Path,
    cwd: &Path,
    args: &[OsString],
    timeout: Duration,
    limit: usize,
    stop: &AtomicBool,
    input: &[u8],
    user_git: bool,
    mut line: impl FnMut(&[u8]) -> Result<()>,
) -> Result<ChildOutput> {
    if stop.load(Ordering::Acquire) {
        return Err("Stopped before starting Codex".into());
    }
    let mut command = tools.command(program, cwd, args);
    if user_git {
        command
            .env_remove("GIT_CONFIG_NOSYSTEM")
            .env_remove("GIT_CONFIG_GLOBAL");
    }
    if !input.is_empty() {
        command.stdin(Stdio::piped());
    }
    let spawned = command
        .spawn()
        .map_err(|_| "The Codex process could not start")?;
    let mut child = OwnedChild {
        child: spawned,
        reaped: false,
    };
    let mut output = ChildOutput {
        code: None,
        stdout: vec![],
        stderr: vec![],
        uncertain: false,
    };
    let (Some(mut stdout), Some(mut stderr)) =
        (child.child.stdout.take(), child.child.stderr.take())
    else {
        output.uncertain = true;
        return Ok(output);
    };
    if nonblocking(stdout.as_raw_fd()).is_err() || nonblocking(stderr.as_raw_fd()).is_err() {
        output.uncertain = true;
        return Ok(output);
    }
    let mut stdin = child.child.stdin.take();
    if let Some(pipe) = &stdin {
        if nonblocking(pipe.as_raw_fd()).is_err() {
            output.uncertain = true;
            return Ok(output);
        }
    }
    let mut sent = 0;
    let deadline = Instant::now() + timeout;
    let mut remaining = limit;
    let mut consumed = 0;
    let mut ended = None;
    let mut out_closed = false;
    let mut err_closed = false;
    let mut killed = false;
    loop {
        if let Some(pipe) = stdin.as_mut() {
            match pipe.write(&input[sent..]) {
                Ok(size) => sent += size,
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) => {}
                Err(_) => {
                    output.uncertain = true;
                    stdin = None;
                }
            }
            if sent == input.len() {
                stdin = None;
            }
        }
        if stop.load(Ordering::Acquire) || Instant::now() >= deadline || output.uncertain {
            if !killed {
                child.terminate();
                killed = true;
                ended = Some(Instant::now());
            }
            if Instant::now() >= deadline {
                output.uncertain = true;
            }
        }
        match drain(&mut stdout, &mut output.stdout, &mut remaining) {
            Ok(closed) => out_closed |= closed,
            Err(_) => output.uncertain = true,
        }
        match drain(&mut stderr, &mut output.stderr, &mut remaining) {
            Ok(closed) => err_closed |= closed,
            Err(_) => output.uncertain = true,
        }
        while !output.uncertain {
            let Some(end) = output.stdout[consumed..].iter().position(|c| *c == b'\n') else {
                break;
            };
            let end = consumed + end;
            if end - consumed > 65536 || line(&output.stdout[consumed..end]).is_err() {
                output.uncertain = true;
                break;
            }
            consumed = end + 1;
        }
        if output.stdout.len() - consumed > 65536 {
            output.uncertain = true;
        }
        let observed = match child.observe() {
            Ok(observed) => observed,
            Err(_) => {
                output.uncertain = true;
                break;
            }
        };
        if observed {
            if !killed {
                child.terminate();
                killed = true;
                ended = Some(Instant::now());
            }
            if out_closed && err_closed {
                if !output.uncertain
                    && consumed != output.stdout.len()
                    && line(&output.stdout[consumed..]).is_err()
                {
                    output.uncertain = true;
                }
                match child.child.wait() {
                    Ok(status) => {
                        child.reaped = true;
                        output.code = status.code();
                    }
                    Err(_) => {
                        child.reaped = true;
                        output.uncertain = true;
                    }
                }
                break;
            }
        }
        if ended.is_some_and(|time| time.elapsed() > Duration::from_secs(1)) {
            output.uncertain = true;
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    Ok(output)
}

#[tauri::command]
pub async fn get_codex_demo_status(
    app: tauri::AppHandle,
    state: State<'_, Arc<DemoBroker>>,
) -> Result<DemoStatus> {
    let root = super::application_profile::directory(&app)?;
    let broker = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || broker.open(root)?.status(true))
        .await
        .map_err(|_| "Demo status was interrupted")?
}
#[tauri::command]
pub async fn start_codex_demo(
    app: tauri::AppHandle,
    state: State<'_, Arc<DemoBroker>>,
    request: StartRequest,
) -> Result<DemoStatus> {
    let root = super::application_profile::directory(&app)?;
    let broker = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || broker.open(root)?.start(request))
        .await
        .map_err(|_| "Demo start reply was interrupted; check the original status")?
}
#[tauri::command]
pub async fn stop_codex_demo(
    app: tauri::AppHandle,
    state: State<'_, Arc<DemoBroker>>,
    request: StopRequest,
) -> Result<DemoStatus> {
    let root = super::application_profile::directory(&app)?;
    let broker = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || broker.open(root)?.stop(request))
        .await
        .map_err(|_| "Demo Stop reply was interrupted; refresh its status")?
}

#[cfg(test)]
#[path = "codex_demo_tests.rs"]
mod tests;
