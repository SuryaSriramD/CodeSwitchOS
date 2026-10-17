//! Packaged language/task/debug services hosted inside the existing native app.
use super::*;
#[cfg(test)]
use crate::projects::ProjectSelectionFixture as _;
use codeswitch_orchestrator::working_copy::WorkingCopyBinding;
use std::{
    io::{BufRead, BufReader},
    os::unix::process::CommandExt,
    process::{ChildStdin, Command, Stdio},
    sync::{atomic::AtomicU64, mpsc, Weak},
};
use tauri::Manager;
#[path = "ide_service_owner.rs"]
pub(crate) mod owner;
#[path = "ide_task_evidence.rs"]
mod task_evidence;
#[path = "ide_service_tasks.rs"]
mod tasks;
pub use task_evidence::{TaskStartRequest, TaskStartView};
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceStart {
    #[serde(flatten)]
    pub scope: Scope,
    pub mode: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServiceRequest {
    pub session_id: Uuid,
    pub binding: WorkingCopyBinding,
    pub payload: serde_json::Value,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServiceStop {
    pub session_id: Uuid,
    pub binding: WorkingCopyBinding,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceView {
    pub session_id: Uuid,
    pub binding: WorkingCopyBinding,
    pub mode: String,
    pub phase: String,
    pub error: Option<String>,
}
struct Service {
    original: Arc<owner::Owner>,
    state: Arc<ServiceState>,
}
impl std::ops::Deref for Service {
    type Target = ServiceState;
    fn deref(&self) -> &ServiceState {
        &self.state
    }
}
struct ServiceState {
    id: Uuid,
    core_instance: Uuid,
    core_generation: u64,
    task_start_gate: Mutex<()>,
    task_delivery: Mutex<Option<task_evidence::TaskDelivery>>,
    binding: WorkingCopyBinding,
    mode: String,
    input: Mutex<Option<ChildStdin>>,
    pending: Mutex<BTreeMap<u64, mpsc::SyncSender<Result<serde_json::Value, String>>>>,
    sequence: AtomicU64,
    stop: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    error: Mutex<Option<String>>,
}
impl Service {
    fn view(&self) -> ServiceView {
        ServiceView {
            session_id: self.id,
            binding: self.binding.clone(),
            mode: self.mode.clone(),
            phase: if self.done.load(Ordering::SeqCst) {
                "exited"
            } else if self.stop.load(Ordering::SeqCst) {
                "stopping"
            } else {
                "running"
            }
            .into(),
            error: self.error.lock().ok().and_then(|v| v.clone()),
        }
    }
    fn request(&self, payload: serde_json::Value) -> Result<serde_json::Value, String> {
        if self.done.load(Ordering::SeqCst) || self.stop.load(Ordering::SeqCst) {
            return Err(self
                .error
                .lock()
                .ok()
                .and_then(|v| v.clone())
                .unwrap_or("Development service exited. Restart it before continuing.".into()));
        }
        self.original.before_effect(true)?;
        let id = self
            .sequence
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_add(1))
            .map_err(|_| "Development request counter exhausted")?
            + 1;
        let bytes =
            serde_json::to_vec(&serde_json::json!({"id":id,"payload":payload})).map_err(err)?;
        if bytes.len() > 4 * 1024 * 1024 {
            return Err("Development request exceeds 4 MiB".into());
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        {
            let mut pending = self
                .pending
                .lock()
                .map_err(|_| "Service requests unavailable")?;
            if pending.len() >= 32 {
                return Err("Development service has too many pending requests".into());
            }
            pending.insert(id, sender);
        }
        let write: Result<(), String> = (|| {
            let mut input = self.input.lock().map_err(|_| "Service input unavailable")?;
            let input = input.as_mut().ok_or("Original IDE input is closed")?;
            let mut bytes = bytes;
            bytes.push(b'\n');
            let mut offset = 0;
            let started = Instant::now();
            while offset < bytes.len() {
                match self.original.write_input(
                    &bytes[offset..bytes.len().min(offset + 16 * 1024)],
                    |slice| input.write(slice),
                )? {
                    Ok(0) => return Err("Development input closed".into()),
                    Ok(count) => offset += count,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        if started.elapsed() > Duration::from_secs(3) {
                            self.stop.store(true, Ordering::SeqCst);
                            return Err("Development service stopped consuming input and was stopped. Inspect the task outcome before retrying.".into());
                        }
                        let mut poll = libc::pollfd {
                            fd: input.as_raw_fd(),
                            events: libc::POLLOUT,
                            revents: 0,
                        };
                        unsafe {
                            libc::poll(&mut poll, 1, 25);
                        }
                    }
                    Err(error) => return Err(err(error)),
                }
            }
            Ok(())
        })();
        if let Err(error) = write {
            self.stop.store(true, Ordering::SeqCst);
            if let Ok(mut saved) = self.error.lock() {
                *saved = Some(error.clone());
            }
            self.pending.lock().ok().map(|mut p| p.remove(&id));
            return Err(error);
        }
        match receiver.recv_timeout(Duration::from_secs(35)) {
            Ok(value) => value,
            Err(_) => {
                // Retain the exact serial until its original reply arrives.
                // A lost waiter is not evidence that the effect did not occur.
                Err("Development service did not acknowledge the request. Inspect its output before trying again.".into())
            }
        }
    }
}
#[cfg_attr(test, derive(Default))]
pub struct IdeServiceBroker {
    activity: Weak<crate::native_activity::NativeActivity>,
    controls: Mutex<BTreeMap<Uuid, Arc<owner::Owner>>>,
    services: Mutex<BTreeMap<Uuid, Arc<Service>>>,
    closing: AtomicBool,
}
fn installed_node() -> Result<PathBuf, String> {
    let mut paths = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .unwrap_or_default();
    paths.extend([
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ]);
    paths.into_iter().filter(|p|p.is_absolute()).map(|p|p.join("node")).find(|p|p.is_file()).ok_or("Install Node.js and reopen CodeSwitchOS to enable project language services, tasks, and Node debugging.".into())
}
fn require_service_resources(resources: &Path) -> Result<(), String> {
    if !resources.join("service.cjs").is_file()
        || !resources.join("typescript/lib/typescript.js").is_file()
    {
        return Err(
            "Packaged development services are missing. Rebuild or reinstall CodeSwitchOS.".into(),
        );
    }
    Ok(())
}
fn resolve_service_resources(
    executable: &Path,
    development_resources: Option<&Path>,
    resource_dir: impl FnOnce() -> Result<PathBuf, String>,
) -> Result<PathBuf, String> {
    let executable = executable.canonicalize().map_err(err)?;
    let contents = executable
        .parent()
        .filter(|path| path.file_name() == Some(std::ffi::OsStr::new("MacOS")))
        .and_then(Path::parent)
        .filter(|path| path.file_name() == Some(std::ffi::OsStr::new("Contents")))
        .filter(|path| {
            path.parent().and_then(Path::extension) == Some(std::ffi::OsStr::new("app"))
        });
    // Debug bundles are installed applications too. Resolve their signed assets
    // from this executable's bundle, never from the build machine's source tree.
    let resources = if let Some(contents) = contents {
        contents.join("Resources/resources/ide")
    } else if let Some(development_resources) = development_resources {
        development_resources.to_owned()
    } else {
        resource_dir()?.join("resources/ide")
    };
    require_service_resources(&resources)?;
    Ok(resources)
}
impl Drop for Service {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}
impl Drop for IdeServiceBroker {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::SeqCst);
        let controls = self.controls.get_mut().unwrap_or_else(|p| p.into_inner());
        for original in controls.values() {
            original.stop.store(true, Ordering::SeqCst);
            original.review_enqueues.stop_all();
        }
    }
}
impl IdeServiceBroker {
    pub(crate) fn with_activity(activity: &Arc<crate::native_activity::NativeActivity>) -> Self {
        Self {
            activity: Arc::downgrade(activity),
            controls: Mutex::default(),
            services: Mutex::default(),
            closing: AtomicBool::new(false),
        }
    }
    #[cfg(test)]
    fn start(
        &self,
        backend: Backend,
        request: ServiceStart,
        resources: PathBuf,
    ) -> Result<ServiceView, String> {
        self.start_original(owner::Owner::fixture(backend, request), resources)
    }
    fn retain_control(&self, original: &Arc<owner::Owner>) -> Result<(), String> {
        let mut controls = self.controls.lock().map_err(err)?;
        if self.closing.load(Ordering::SeqCst) {
            return Err("CodeSwitchOS is closing".into());
        }
        if let Some(prior) = controls.get(&original.id) {
            return if Arc::ptr_eq(prior, original) {
                Ok(())
            } else {
                Err("Original IDE control changed".into())
            };
        }
        if controls.len() >= 12 || controls.values().any(|prior| prior.same_scope(original)) {
            return Err("Original IDE control remains retained for recovery".into());
        }
        controls.insert(original.id, Arc::clone(original));
        Ok(())
    }
    pub(super) fn review_registry_entries(
        &self,
    ) -> Result<Vec<(Uuid, Arc<super::review_enqueue::Registry>)>, String> {
        Ok(self
            .controls
            .lock()
            .map_err(err)?
            .iter()
            .map(|(id, owner)| (*id, Arc::clone(&owner.review_enqueues)))
            .collect())
    }
    pub(super) fn review_registry(
        &self,
        session: Uuid,
    ) -> Result<Arc<super::review_enqueue::Registry>, String> {
        self.controls
            .lock()
            .map_err(err)?
            .get(&session)
            .map(|owner| Arc::clone(&owner.review_enqueues))
            .ok_or("Original IDE review metadata registry is unavailable".into())
    }
    fn stop_original(&self, request: ServiceStop) -> Result<ServiceView, String> {
        let original = {
            // Negative-only access survives poison and does not acquire the
            // start map, activity ledger, current runtime or child mutex.
            let controls = self.controls.lock().unwrap_or_else(|p| p.into_inner());
            let original = controls
                .get(&request.session_id)
                .ok_or("Original IDE control is unavailable")?;
            if original.binding.get() != Some(&request.binding) {
                return Err("Original IDE control scope changed".into());
            }
            original.stop.store(true, Ordering::SeqCst);
            original.review_enqueues.stop_all();
            Arc::clone(original)
        };
        let error = original
            .state
            .get()
            .and_then(|s| s.error.try_lock().ok().and_then(|e| e.clone()));
        Ok(ServiceView {
            session_id: original.id,
            binding: request.binding,
            mode: original.request.mode.clone(),
            phase: "stopping".into(),
            error,
        })
    }
    fn start_original(
        &self,
        original: Arc<owner::Owner>,
        resources: PathBuf,
    ) -> Result<ServiceView, String> {
        self.retain_control(&original)?;
        original.before_effect(true)?;
        let backend = &original.backend;
        let request = original.request.clone();
        if !["language", "tools"].contains(&request.mode.as_str()) {
            return Err("Unknown development service".into());
        }
        let resolved = backend.resolve(&request.scope)?;
        let root = resolved.root.clone();
        let mut registry = self
            .services
            .lock()
            .map_err(|_| "Development services unavailable")?;
        if self.closing.load(Ordering::SeqCst) {
            return Err("CodeSwitchOS is closing".into());
        }
        if let Some(service) = registry.values().find(|s| {
            s.binding == resolved.binding
                && s.mode == request.mode
                && !s.done.load(Ordering::SeqCst)
                && !s.stop.load(Ordering::SeqCst)
        }) {
            return Ok(service.view());
        }
        if registry
            .values()
            .any(|s| s.binding == resolved.binding && s.mode == request.mode)
        {
            return Err("The original development service remains retained for recovery".into());
        }
        original
            .binding
            .set(resolved.binding.clone())
            .map_err(|_| "Original IDE binding already exists")?;
        if registry.len() >= 12 {
            return Err("Development-service recovery capacity is full".into());
        }
        let script = resources.join("service.cjs");
        require_service_resources(&resources)?;
        let node = installed_node()?;
        original.before_effect(true)?;
        if request.mode == "tools" {
            original.reserve_writer(&request.scope)?;
        }
        let spawn = (|| {
            if let Some(writer) = original.writer.lock().map_err(err)?.as_ref() {
                writer.verify().map_err(err)?;
            }
            // Slow Git discovery belongs to the retained startup owner. Actual
            // spawn and later slices recheck the same snapshot under Store.
            original.prepare_input(&resolved.binding)?;
            let mut command = Command::new(node);
            command
                .args([
                    script.as_os_str(),
                    root.as_os_str(),
                    std::ffi::OsStr::new(&request.mode),
                ])
                .current_dir(&root)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .env_remove("NODE_OPTIONS")
                .env_remove("NODE_PATH")
                .env_remove("ELECTRON_RUN_AS_NODE");
            unsafe {
                command.pre_exec(|| {
                    if libc::setsid() < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            original.spawn_process(&mut command)
        })();
        if let Err(error) = spawn {
            // A spawn Err may follow real fork/pre_exec effects. Only proven
            // refusal before the attempt may settle this original writer.
            original.finish_before_attempt()?;
            return Err(error);
        }
        let pipes = (|| {
            let mut process = original.process.lock().map_err(err)?;
            let child = process
                .child
                .as_mut()
                .ok_or("Original IDE child unavailable")?;
            let input = child.stdin.take().ok_or("Service input unavailable")?;
            let output = child.stdout.take().ok_or("Service output unavailable")?;
            let stderr = child.stderr.take().ok_or("Service errors unavailable")?;
            let flags = unsafe { libc::fcntl(input.as_raw_fd(), libc::F_GETFL) };
            if flags < 0
                || unsafe {
                    libc::fcntl(input.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK)
                } < 0
            {
                return Err("Development service input could not be bounded".to_string());
            }
            Ok((input, output, stderr))
        })();
        let (input, output, stderr) = match pipes {
            Ok(pipes) => pipes,
            Err(error) => {
                original.stop.store(true, Ordering::SeqCst);
                original.review_enqueues.stop_all();
                let _ = original.cleanup();
                return Err(error);
            }
        };
        let state = Arc::new(ServiceState {
            id: original.id,
            core_instance: backend.session.instance(),
            core_generation: backend.session.generation(),
            task_start_gate: Mutex::new(()),
            task_delivery: Mutex::new(None),
            binding: resolved.binding,
            mode: request.mode,
            input: Mutex::new(Some(input)),
            pending: Mutex::new(BTreeMap::new()),
            sequence: AtomicU64::new(0),
            stop: Arc::clone(&original.stop),
            done: Arc::clone(&original.done),
            error: Mutex::new(None),
        });
        original
            .state
            .set(Arc::clone(&state))
            .map_err(|_| "Original IDE state already exists")?;
        let service = Arc::new(Service {
            original: Arc::clone(&original),
            state,
        });
        let weak_owner = Arc::downgrade(&original);
        let cleanup = original
            .tasks
            .spawn(&original, tasks::Kind::Cleanup, false, move || {
                let original = weak_owner.upgrade().ok_or("Original IDE owner was lost")?;
                let result = original.cleanup();
                original.done.store(true, Ordering::SeqCst);
                if let Some(service) = original.state.get() {
                    if let Err(error) = &result {
                        if let Ok(mut saved) = service.error.lock() {
                            *saved = Some(error.clone());
                        }
                    }
                    if let Ok(mut input) = service.input.lock() {
                        input.take();
                    }
                    if let Ok(mut pending) = service.pending.lock() {
                        for (_, sender) in std::mem::take(&mut *pending) {
                            let _ = sender.send(Err("Development service exited".into()));
                        }
                    }
                }
                result
            });
        if let Err(error) = cleanup {
            original.stop.store(true, Ordering::SeqCst);
            original.review_enqueues.stop_all();
            let _ = original.cleanup();
            return Err(error);
        }
        let workers = (|| {
            let (task_sender, task_receiver) = mpsc::sync_channel::<task_evidence::TaskFrame>(8);
            let task_owner = Arc::downgrade(&service);
            let task_coordinator = Arc::clone(&backend.service);
            let task_session = Arc::clone(&backend.session);
            original
                .tasks
                .spawn(&original, tasks::Kind::Evidence, false, move || {
                    task_evidence::consume(
                        task_owner,
                        task_coordinator,
                        task_session,
                        task_receiver,
                    );
                    Ok(())
                })?;
            let reader = Arc::downgrade(&service);
            original
                .tasks
                .spawn(&original, tasks::Kind::Stdout, false, move || {
                    let mut stream = BufReader::new(output);
                    loop {
                        let mut bytes = Vec::new();
                        match stream
                            .by_ref()
                            .take((8 * 1024 * 1024 + 1) as u64)
                            .read_until(b'\n', &mut bytes)
                        {
                            Ok(0) | Err(_) => break,
                            _ => {}
                        }
                        let Some(reader) = reader.upgrade() else {
                            break;
                        };
                        if bytes.len() > 8 * 1024 * 1024 {
                            reader.stop.store(true, Ordering::SeqCst);
                            break;
                        }
                        if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                            if value.get("control").is_some() {
                                if bytes.len() > 16384 {
                                    task_evidence::pending(
                                        &reader,
                                        "Task metadata exceeds its bound",
                                    );
                                    continue;
                                }
                                match serde_json::from_value::<task_evidence::TaskFrame>(value) {
                                    Ok(frame) => {
                                        if task_sender.try_send(frame).is_err() {
                                            task_evidence::pending(
                                                &reader,
                                                "Task metadata queue is full",
                                            );
                                        }
                                    }
                                    Err(error) => task_evidence::pending(&reader, error),
                                }
                                continue;
                            }
                            if let Some(id) = value["id"].as_u64() {
                                if let Some(sender) =
                                    reader.pending.lock().ok().and_then(|mut p| p.remove(&id))
                                {
                                    let _ =
                                        sender.send(if let Some(error) = value["error"].as_str() {
                                            Err(error.into())
                                        } else {
                                            Ok(value["result"].clone())
                                        });
                                }
                            }
                        }
                    }
                    if let Some(reader) = reader.upgrade() {
                        reader.stop.store(true, Ordering::SeqCst);
                    }
                    drop(task_sender);
                    Ok(())
                })?;
            let error_owner = Arc::downgrade(&service);
            original
                .tasks
                .spawn(&original, tasks::Kind::Stderr, false, move || {
                    let mut bytes = Vec::new();
                    let _ = stderr.take(65536).read_to_end(&mut bytes);
                    if !bytes.is_empty() {
                        if let Some(owner) = error_owner.upgrade() {
                            if let Ok(mut error) = owner.error.lock() {
                                *error = Some(String::from_utf8_lossy(&bytes).into_owned());
                            }
                        }
                    }
                    Ok(())
                })?;
            Ok::<(), String>(())
        })();
        if let Err(error) = workers {
            original.stop.store(true, Ordering::SeqCst);
            original.review_enqueues.stop_all();
            return Err(error);
        }
        let view = service.view();
        registry.insert(service.id, service);
        Ok(view)
    }
    fn service(&self, id: Uuid, binding: &WorkingCopyBinding) -> Result<Arc<Service>, String> {
        self.services
            .lock()
            .map_err(|_| "Development services unavailable")?
            .get(&id)
            .filter(|s| &s.binding == binding)
            .cloned()
            .ok_or("Development service belongs to another working copy".into())
    }
    pub fn shutdown(&self) {
        self.closing.store(true, Ordering::SeqCst);
        let all = self
            .controls
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .cloned()
            .collect::<Vec<_>>();
        for original in &all {
            original.stop.store(true, Ordering::SeqCst);
            original.review_enqueues.stop_all();
        }
        let start = Instant::now();
        while all.iter().any(|o| {
            !o.done.load(Ordering::SeqCst)
                && (o.state.get().is_some()
                    || o.process
                        .try_lock()
                        .map_or(true, |p| p.child.is_some() && !p.reaped))
        }) && start.elapsed() < Duration::from_secs(7)
        {
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}
#[tauri::command]
pub async fn ide_service_start(
    app: tauri::AppHandle,
    state: State<'_, DesktopState>,
    broker: State<'_, Arc<IdeServiceBroker>>,
    request: ServiceStart,
) -> Result<ServiceView, String> {
    let runtime = state.startup.runtime()?;
    let broker = Arc::clone(broker.inner());
    let development_resources = cfg!(debug_assertions)
        .then(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/ide"));
    let resources = resolve_service_resources(
        &std::env::current_exe().map_err(err)?,
        development_resources.as_deref(),
        || app.path().resource_dir().map_err(err),
    )?;
    if broker.closing.load(Ordering::SeqCst) {
        return Err("CodeSwitchOS is closing".into());
    }
    // Re-observe the actual still-running owner; never mint a new ID merely
    // because a first start reply was lost. Pending/uncertain start is refused
    // by the activity's exact native scope exclusion below.
    let backend = Backend::open(&runtime)?;
    let existing = broker
        .services
        .lock()
        .map_err(err)?
        .values()
        .find(|service| {
            service.mode == request.mode
                && service.binding.project_id == request.scope.expected_project_id
                && service.binding.working_copy_id
                    == request
                        .scope
                        .working_copy
                        .as_ref()
                        .map_or("original", |b| b.working_copy_id.as_str())
        })
        .cloned();
    if let Some(service) = existing {
        if !Arc::ptr_eq(&backend.service, &service.original.backend.service)
            || !Arc::ptr_eq(&backend.session, &service.original.backend.session)
        {
            return Err("Development service belongs to a different native runtime".into());
        }
        let original = Arc::clone(&service.original);
        return original
            .call(move || {
                let resolved = backend.resolve(&request.scope)?;
                if resolved.binding != service.binding {
                    return Err("Original IDE working copy changed".into());
                }
                Ok(service.view())
            })?
            .await;
    }
    let activity = broker
        .activity
        .upgrade()
        .ok_or("Original IDE activity is unavailable")?;
    let original = crate::native_activity::ide_service::admit(&activity, &runtime, request)?;
    let worker = Arc::clone(&original);
    original
        .tasks
        .spawn(&original, tasks::Kind::Start, true, move || {
            broker.start_original(worker, resources)
        })?
        .await
}
#[tauri::command]
pub async fn ide_service_request(
    state: State<'_, DesktopState>,
    broker: State<'_, Arc<IdeServiceBroker>>,
    request: ServiceRequest,
) -> Result<serde_json::Value, String> {
    if !task_evidence::renderer_payload_allowed(&request.payload) {
        return Err("Task launch and private control require the native durable task API".into());
    }
    let runtime = state.startup.runtime()?;
    let service = broker.service(request.session_id, &request.binding)?;
    let backend = Backend::open(&runtime)?;
    if !Arc::ptr_eq(&backend.service, &service.original.backend.service)
        || !Arc::ptr_eq(&backend.session, &service.original.backend.session)
    {
        return Err("Development service belongs to a different native runtime".into());
    }
    let original = Arc::clone(&service.original);
    original
        .call(move || {
            backend
                .service
                .verify_working_copy(&backend.session, &request.binding)
                .map_err(err)?;
            service.request(request.payload)
        })?
        .await
}
#[tauri::command]
pub async fn ide_task_start(
    state: State<'_, DesktopState>,
    broker: State<'_, Arc<IdeServiceBroker>>,
    request: TaskStartRequest,
) -> Result<TaskStartView, String> {
    let runtime = state.startup.runtime()?;
    let service = broker.service(request.session_id, &request.binding)?;
    let backend = Backend::open(&runtime)?;
    if !Arc::ptr_eq(&backend.service, &service.original.backend.service)
        || !Arc::ptr_eq(&backend.session, &service.original.backend.session)
    {
        return Err("Task belongs to a different native runtime".into());
    }
    let original = Arc::clone(&service.original);
    original
        .tasks
        .spawn(&original, tasks::Kind::Call, false, move || {
            task_evidence::start_task(&service, &backend, request)
        })?
        .await
}
#[tauri::command]
pub async fn ide_service_stop(
    broker: State<'_, Arc<IdeServiceBroker>>,
    request: ServiceStop,
) -> Result<ServiceView, String> {
    broker.stop_original(request)
}

#[cfg(test)]
mod tests {
    use super::super::tests::Fixture;
    use super::*;
    pub(super) fn resources() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/ide")
    }
    fn resource_fixture(root: &Path) -> PathBuf {
        std::fs::create_dir_all(root.join("typescript/lib")).unwrap();
        std::fs::write(root.join("service.cjs"), "// fixture").unwrap();
        std::fs::write(root.join("typescript/lib/typescript.js"), "// fixture").unwrap();
        root.canonicalize().unwrap()
    }
    fn executable_fixture(root: &Path, relative: &str) -> PathBuf {
        let executable = root.join(relative);
        std::fs::create_dir_all(executable.parent().unwrap()).unwrap();
        std::fs::write(&executable, "fixture").unwrap();
        executable.canonicalize().unwrap()
    }
    #[test]
    fn packaged_debug_service_resources_use_the_executables_bundle() {
        let root = tempfile::tempdir().unwrap();
        let executable =
            executable_fixture(root.path(), "Installed.app/Contents/MacOS/CodeSwitchOS");
        let packaged = resource_fixture(
            &root
                .path()
                .join("Installed.app/Contents/Resources/resources/ide"),
        );
        let source = resource_fixture(&root.path().join("source/resources/ide"));
        let selected = resolve_service_resources(&executable, Some(&source), || {
            panic!("A packaged executable must not use an unbundled resource resolver")
        })
        .unwrap();
        assert_eq!(selected, packaged);
    }
    #[test]
    fn packaged_missing_service_resources_do_not_fall_back_to_source() {
        let root = tempfile::tempdir().unwrap();
        let executable =
            executable_fixture(root.path(), "Installed.app/Contents/MacOS/CodeSwitchOS");
        let source = resource_fixture(&root.path().join("source/resources/ide"));
        let error = resolve_service_resources(&executable, Some(&source), || {
            panic!("Missing bundle resources must not trigger a fallback")
        })
        .unwrap_err();
        assert!(error.contains("development services are missing"));
    }
    #[test]
    fn unbundled_debug_service_resources_use_the_development_tree() {
        let root = tempfile::tempdir().unwrap();
        let executable = executable_fixture(root.path(), "target/debug/codeswitch-desktop");
        let source = resource_fixture(&root.path().join("source/resources/ide"));
        assert_eq!(
            resolve_service_resources(&executable, Some(&source), || {
                panic!("An unbundled debug executable uses its development resources")
            })
            .unwrap(),
            source
        );
    }
    #[test]
    fn unbundled_release_service_resources_use_the_native_resolver() {
        let root = tempfile::tempdir().unwrap();
        let executable = executable_fixture(root.path(), "target/release/codeswitch-desktop");
        let resource_dir = root.path().join("installed-resources");
        let packaged = resource_fixture(&resource_dir.join("resources/ide"));
        let resource_dir = resource_dir.canonicalize().unwrap();
        assert_eq!(
            resolve_service_resources(&executable, None, || Ok(resource_dir)).unwrap(),
            packaged
        );
    }
    #[test]
    fn real_native_language_service_is_bound_and_cleans_up_its_process() {
        let fixture = Fixture::new();
        std::fs::write(
            fixture.root.join("value.ts"),
            "const value: number = 'wrong';\n",
        )
        .unwrap();
        let broker = IdeServiceBroker::default();
        let view = broker
            .start(
                fixture.backend(),
                ServiceStart {
                    scope: fixture.scope.clone(),
                    mode: "language".into(),
                },
                resources(),
            )
            .unwrap();
        let service = broker.service(view.session_id, &view.binding).unwrap();
        let result = service
            .request(serde_json::json!({"method":"diagnostics"}))
            .unwrap();
        assert!(result.as_array().unwrap().iter().any(|d| d["code"] == 2322));
        let mut other = view.binding.clone();
        other.project_id = Uuid::new_v4();
        assert!(broker.service(view.session_id, &other).is_err());
        // Read-only language inspection must not reserve write authority.
        let writer = fixture
            .backend
            .service
            .reserve_direct_chat_writer(
                &fixture.backend.session,
                fixture.scope.expected_project_id,
                fixture.scope.expected_project_revision,
                Uuid::new_v4(),
            )
            .unwrap();
        fixture.backend.finish(&writer, true).unwrap();
        broker.shutdown();
        assert!(service.done.load(Ordering::SeqCst));
        assert_eq!(service.view().phase, "exited");
    }
    #[test]
    fn tools_share_human_editor_access_but_unqualified_cleanup_retains_writer() {
        let fixture = Fixture::new();
        let broker = IdeServiceBroker::default();
        let view = broker
            .start(
                fixture.backend(),
                ServiceStart {
                    scope: fixture.scope.clone(),
                    mode: "tools".into(),
                },
                resources(),
            )
            .unwrap();
        assert!(fixture
            .backend
            .service
            .reserve_direct_chat_writer(
                &fixture.backend.session,
                fixture.scope.expected_project_id,
                fixture.scope.expected_project_revision,
                Uuid::new_v4()
            )
            .is_err());
        fixture
            .backend
            .service
            .with_project_file_write(
                &fixture.backend.session,
                fixture.scope.expected_project_id,
                fixture.scope.expected_project_revision,
                |root| {
                    std::fs::write(root.join("human.txt"), "edited").unwrap();
                    Ok(())
                },
            )
            .unwrap();
        let service = broker.service(view.session_id, &view.binding).unwrap();
        assert!(service
            .request(serde_json::json!({"method":"diagnostics"}))
            .is_err());
        broker.shutdown();
        assert!(service.done.load(Ordering::SeqCst));
        assert!(service
            .view()
            .error
            .as_deref()
            .is_some_and(|e| e.contains("descendant")));
        assert!(service.original.writer.lock().unwrap().is_some());
        assert!(fixture
            .backend
            .service
            .reserve_direct_chat_writer(
                &fixture.backend.session,
                fixture.scope.expected_project_id,
                fixture.scope.expected_project_revision,
                Uuid::new_v4(),
            )
            .is_err());
    }
    #[test]
    fn actual_language_services_read_the_selected_managed_copy() {
        let fixture = Fixture::new();
        let parent = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(&fixture.root).unwrap();
        std::fs::write(
            fixture.root.join("value.ts"),
            "const value: number = 'wrong';\n",
        )
        .unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("value.ts")).unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let signature = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
        repo.commit(Some("HEAD"), &signature, &signature, "baseline", &tree, &[])
            .unwrap();
        let copy = fixture
            .backend
            .service
            .create_agent_working_copies(
                &fixture.backend.session,
                fixture.scope.expected_project_id,
                parent.path(),
                1,
            )
            .unwrap()
            .remove(0);
        std::fs::write(copy.root.join("value.ts"), "const value: number = 42;\n").unwrap();
        let broker = IdeServiceBroker::default();
        let original = broker
            .start(
                fixture.backend(),
                ServiceStart {
                    scope: fixture.scope.clone(),
                    mode: "language".into(),
                },
                resources(),
            )
            .unwrap();
        let peer = broker
            .start(
                fixture.backend(),
                ServiceStart {
                    scope: Scope {
                        working_copy: Some(copy.binding.clone()),
                        ..fixture.scope.clone()
                    },
                    mode: "language".into(),
                },
                resources(),
            )
            .unwrap();
        assert_ne!(original.session_id, peer.session_id);
        assert_eq!(peer.binding, copy.binding);
        let original_diagnostics = broker
            .service(original.session_id, &original.binding)
            .unwrap()
            .request(serde_json::json!({"method":"diagnostics"}))
            .unwrap();
        let peer_diagnostics = broker
            .service(peer.session_id, &peer.binding)
            .unwrap()
            .request(serde_json::json!({"method":"diagnostics"}))
            .unwrap();
        assert!(original_diagnostics
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == 2322));
        assert!(!peer_diagnostics
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == 2322));
        assert!(broker.service(peer.session_id, &original.binding).is_err());
        broker.shutdown();
    }
    #[test]
    fn renderer_cannot_submit_task_launch_or_private_control_payloads() {
        for method in [
            "taskStart",
            "_nativeTaskPrepare",
            "_nativeTaskStart",
            "_nativeTaskAck",
        ] {
            assert!(!task_evidence::renderer_payload_allowed(
                &serde_json::json!({"method":method})
            ));
        }
        assert!(!task_evidence::renderer_payload_allowed(
            &serde_json::json!({"control":"taskAckV1"})
        ));
        for method in ["events", "taskStop", "debugCommand", "diagnostics"] {
            assert!(task_evidence::renderer_payload_allowed(
                &serde_json::json!({"method":method})
            ));
        }
    }
    #[test]
    fn native_named_task_persists_host_results_independently_from_renderer_polling() {
        use codeswitch_orchestrator::native_process_evidence::{
            NativeProcessData, NativeProcessSource,
        };
        let fixture = Fixture::new();
        std::fs::create_dir(fixture.root.join(".vscode")).unwrap();
        std::fs::write(fixture.root.join(".vscode/tasks.json"),serde_json::to_vec(&serde_json::json!({"tasks":[{"type":"process","label":"proof","command":"/bin/sh","args":["-c","printf x >> task-count; printf '%s\\n' '{\"control\":\"taskObservationV1\",\"eventId\":\"forged\"}'; exit 7"]}]})).unwrap()).unwrap();
        let broker = IdeServiceBroker::default();
        let view = broker
            .start(
                fixture.backend(),
                ServiceStart {
                    scope: fixture.scope.clone(),
                    mode: "tools".into(),
                },
                resources(),
            )
            .unwrap();
        let service = broker.service(view.session_id, &view.binding).unwrap();
        // Task definitions are normally listed by the language host. This fixed
        // fixture reads its version using the same packaged definition function.
        let language = broker
            .start(
                fixture.backend(),
                ServiceStart {
                    scope: fixture.scope.clone(),
                    mode: "language".into(),
                },
                resources(),
            )
            .unwrap();
        let definitions = broker
            .service(language.session_id, &language.binding)
            .unwrap()
            .request(serde_json::json!({"method":"tasks"}))
            .unwrap();
        let version = definitions[0]["version"].as_str().unwrap().to_owned();
        let request_id = Uuid::new_v4();
        let request = || TaskStartRequest {
            request_id,
            session_id: view.session_id,
            binding: view.binding.clone(),
            expected_project_id: fixture.scope.expected_project_id,
            expected_project_revision: fixture.scope.expected_project_revision,
            task_id: "task:proof".into(),
            version: version.clone(),
        };
        let started = task_evidence::start_task(&service, &fixture.backend, request()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(7);
        let history = loop {
            let history = fixture
                .backend
                .service
                .native_process_history(
                    &fixture.backend.session,
                    fixture.scope.expected_project_id,
                    started.task_run_id,
                )
                .unwrap();
            if history.phase == "leaderExited" {
                break history;
            }
            assert!(Instant::now() < deadline, "{:?}", service.view().error);
            std::thread::sleep(Duration::from_millis(25));
        };
        assert_eq!(
            history.intent.descriptor.native_service_session_id,
            Some(view.session_id)
        );
        assert_eq!(history.intent.descriptor.program, "/bin/sh");
        assert_eq!(
            history.intent.descriptor.canonical_cwd,
            fixture.root.to_str().unwrap()
        );
        let outcome = history.observations.last().unwrap();
        assert_eq!(outcome.source, NativeProcessSource::PackagedTaskHost);
        assert!(matches!(
            outcome.data,
            NativeProcessData::LeaderExited {
                exit_code: Some(7),
                ..
            }
        ));
        assert_eq!(outcome.descendant_settlement, "unverified");
        assert!(!history.execution_available);
        let other = fixture.root.parent().unwrap().join("selected-after-task");
        std::fs::create_dir(&other).unwrap();
        let catalog = fixture
            .backend
            .service
            .project_catalog(&fixture.backend.session)
            .unwrap();
        fixture
            .backend
            .service
            .open_project_fixture(
                &fixture.backend.session,
                &codeswitch_orchestrator::service::projects::OpenProjectRequest {
                    command_id: Uuid::new_v4().to_string(),
                    expected_project_id: catalog.selected_project_id,
                    expected_project_revision: catalog.project_revision,
                    expected_catalog_revision: catalog.revision,
                    operation:
                        codeswitch_orchestrator::service::projects::ProjectOpenOperation::Register {
                            name: "After task".into(),
                            root_path: other.to_str().unwrap().into(),
                        },
                },
            )
            .unwrap();
        assert!(fixture.backend.resolve(&fixture.scope).is_err());
        // Retained duplicate recovery bypasses both current selection and the fresh-start gate.
        let gate = service.task_start_gate.lock().unwrap();
        assert!(
            task_evidence::start_task(&service, &fixture.backend, request())
                .unwrap()
                .duplicate
        );
        drop(gate);
        let mut changed = request();
        changed.version.push_str("-changed");
        assert!(task_evidence::start_task(&service, &fixture.backend, changed).is_err());
        let mut changed = request();
        changed.expected_project_revision += 1;
        assert!(task_evidence::start_task(&service, &fixture.backend, changed).is_err());
        assert_eq!(
            std::fs::read_to_string(fixture.root.join("task-count")).unwrap(),
            "x"
        );
        let events = service
            .request(serde_json::json!({"method":"events"}))
            .unwrap();
        assert!(events["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["kind"] == "output"
                && event["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("forged"))));
        assert_eq!(history.observations.len(), 3);
        broker.shutdown();
    }
}

#[cfg(test)]
#[path = "ide_service_custody_tests.rs"]
mod custody_tests;
