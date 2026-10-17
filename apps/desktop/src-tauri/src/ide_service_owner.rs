//! Same-process IDE custody. Original Child and writer survive failed setup,
//! lost IPC and uncertain cleanup; numeric process IDs cannot create an owner.
use super::*;
use crate::native_activity::{self, resources::Resources, NativeActivity};
use std::{
    process::Child,
    sync::{OnceLock, Weak},
};

pub(crate) struct Owner {
    pub(crate) id: Uuid,
    pub(crate) generation: u64,
    pub(crate) activity: Weak<NativeActivity>,
    pub(crate) resources: Option<Arc<Resources>>,
    pub(super) request: ServiceStart,
    pub(super) backend: Backend,
    pub(super) binding: OnceLock<WorkingCopyBinding>,
    pub(super) input_fence:
        OnceLock<codeswitch_orchestrator::execution::direct_chat::IdeServiceInput>,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) done: Arc<AtomicBool>,
    pub(super) tasks: tasks::Tasks,
    pub(super) review_enqueues: Arc<super::super::review_enqueue::Registry>,
    pub(super) state: OnceLock<Arc<ServiceState>>,
    pub(super) process: Mutex<Process>,
    pub(super) writer: Mutex<Option<DirectChatWriter>>,
    #[cfg(test)]
    pub(super) writes: std::sync::atomic::AtomicUsize,
}
#[derive(Default)]
pub(super) struct Process {
    pub(super) child: Option<Child>,
    pub(super) attempted: bool,
    pub(super) reaped: bool,
    pub(super) uncertain: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct View {
    pub(crate) original: Uuid,
    pub(crate) child_retained: bool,
    pub(crate) spawn_attempted: bool,
    pub(crate) reaped: bool,
    pub(crate) uncertain: bool,
    pub(crate) writer_retained: bool,
    pub(crate) input_retained: bool,
    pub(crate) pending_requests: usize,
    pub(crate) stop: bool,
    pub(crate) done: bool,
    pub(crate) tasks: Vec<tasks::View>,
}
impl Owner {
    fn new(
        id: Uuid,
        generation: u64,
        activity: Weak<NativeActivity>,
        resources: Option<Arc<Resources>>,
        backend: Backend,
        request: ServiceStart,
    ) -> Arc<Self> {
        Arc::new(Self {
            id,
            generation,
            activity,
            resources,
            backend,
            request,
            binding: OnceLock::new(),
            input_fence: OnceLock::new(),
            stop: Arc::new(AtomicBool::new(false)),
            done: Arc::new(AtomicBool::new(false)),
            tasks: tasks::Tasks::default(),
            review_enqueues: Arc::new(super::super::review_enqueue::Registry::default()),
            state: OnceLock::new(),
            process: Mutex::default(),
            writer: Mutex::new(None),
            #[cfg(test)]
            writes: std::sync::atomic::AtomicUsize::new(0),
        })
    }
    pub(crate) fn admitted(
        id: Uuid,
        generation: u64,
        activity: Weak<NativeActivity>,
        resources: Arc<Resources>,
        request: ServiceStart,
    ) -> Result<Arc<Self>, String> {
        let backend = Backend::from_activity(&resources)?;
        Ok(Self::new(
            id,
            generation,
            activity,
            Some(resources),
            backend,
            request,
        ))
    }
    #[cfg(test)]
    pub(super) fn fixture(backend: Backend, request: ServiceStart) -> Arc<Self> {
        Self::new(Uuid::new_v4(), 0, Weak::new(), None, backend, request)
    }
    pub(crate) fn same_scope(&self, other: &Self) -> bool {
        self.request.mode == other.request.mode
            && self.request.scope.expected_project_id == other.request.scope.expected_project_id
            && self
                .request
                .scope
                .working_copy
                .as_ref()
                .map_or("original", |b| b.working_copy_id.as_str())
                == other
                    .request
                    .scope
                    .working_copy
                    .as_ref()
                    .map_or("original", |b| b.working_copy_id.as_str())
    }
    pub(crate) fn before_effect(&self, positive: bool) -> Result<(), String> {
        self.fence(positive, || Ok(()))
    }
    pub(super) fn fence<T>(
        &self,
        positive: bool,
        effect: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        if positive && (self.stop.load(Ordering::SeqCst) || self.done.load(Ordering::SeqCst)) {
            return Err("Original IDE service has been stopped".into());
        }
        if self.resources.is_some() {
            return native_activity::ide_service::effect(self, positive, || {
                if positive
                    && (self.stop.load(Ordering::SeqCst) || self.done.load(Ordering::SeqCst))
                {
                    return Err("Original IDE service has been stopped".into());
                }
                effect()
            });
        }
        #[cfg(test)]
        {
            effect()
        }
        #[cfg(not(test))]
        {
            Err("Original IDE resources are unavailable".into())
        }
    }
    pub(super) fn call<T: Send + 'static>(
        self: &Arc<Self>,
        work: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Result<tasks::Reply<T>, String> {
        self.tasks.spawn(self, tasks::Kind::Call, true, work)
    }
    pub(super) fn reserve_writer(&self, scope: &Scope) -> Result<(), String> {
        self.fence(true, || {
            // Acquire the retained slot before any native reservation effect.
            let mut slot = self.writer.lock().map_err(err)?;
            if slot.is_some() {
                return Err("Original IDE writer already exists".into());
            }
            *slot = Some(self.backend.reserve(scope)?);
            Ok(())
        })
    }
    pub(super) fn prepare_input(&self, binding: &WorkingCopyBinding) -> Result<(), String> {
        self.fence(true, || {
            let writer = self.writer.lock().map_err(err)?;
            let input = self
                .backend
                .service
                .prepare_ide_service_input(&self.backend.session, binding, writer.as_ref())
                .map_err(err)?;
            self.input_fence
                .set(input)
                .map_err(|_| "Original IDE input binding already exists".into())
        })
    }
    pub(super) fn spawn_process(&self, command: &mut Command) -> Result<(), String> {
        self.fence(true, || {
            let writer = self.writer.lock().map_err(err)?;
            self.input_fence
                .get()
                .ok_or("Original IDE startup binding unavailable")?
                .with_original_start(writer.as_ref(), || {
                    let mut process = self
                        .process
                        .lock()
                        .map_err(|e| codeswitch_orchestrator::Error::InvalidState(e.to_string()))?;
                    if self.stop.load(Ordering::SeqCst)
                        || self.done.load(Ordering::SeqCst)
                        || process.attempted
                        || process.child.is_some()
                    {
                        return Err(codeswitch_orchestrator::Error::InvalidState(
                            "Original IDE launch is stopped or was already attempted".into(),
                        ));
                    }
                    process.attempted = true;
                    // Both native gates span actual fork/exec and immediate
                    // Child custody. Err may follow real pre_exec/startup effects.
                    match command.spawn() {
                        Ok(child) => {
                            process.child = Some(child);
                            Ok(())
                        }
                        Err(error) => {
                            process.uncertain = true;
                            Err(codeswitch_orchestrator::Error::InvalidState(
                                error.to_string(),
                            ))
                        }
                    }
                })
                .map_err(err)
        })
    }
    pub(super) fn finish_before_attempt(&self) -> Result<(), String> {
        // Exclude launch while inspecting no-attempt state. Follow the same
        // activity -> writer order as reservation and input; drop process before Store.
        self.fence(false, || {
            let writer = self.writer.lock().map_err(err)?;
            let process = self.process.lock().map_err(err)?;
            if process.attempted || process.child.is_some() {
                return Ok(());
            }
            drop(process);
            if let Some(writer) = writer.as_ref() {
                self.backend.finish(writer, true)?;
            }
            Ok(())
        })
    }
    pub(super) fn write_input(
        &self,
        bytes: &[u8],
        write: impl FnOnce(&[u8]) -> std::io::Result<usize>,
    ) -> Result<std::io::Result<usize>, String> {
        // Lock order: input (caller) -> activity -> writer -> Store -> process.
        // Cleanup drops process before inspecting writer; Stop uses none of these.
        self.fence(true, || {
            let writer = self.writer.lock().map_err(err)?;
            self.input_fence
                .get()
                .ok_or("Original IDE input binding unavailable")?
                .with_slice(writer.as_ref(), bytes, |bytes| {
                    let mut process = self
                        .process
                        .lock()
                        .map_err(|e| codeswitch_orchestrator::Error::InvalidState(e.to_string()))?;
                    if self.stop.load(Ordering::SeqCst)
                        || self.done.load(Ordering::SeqCst)
                        || process
                            .original_exit()
                            .map_err(codeswitch_orchestrator::Error::InvalidState)?
                            .is_some()
                    {
                        return Err(codeswitch_orchestrator::Error::InvalidState(
                            "Original IDE input is stopped or exited".into(),
                        ));
                    }
                    #[cfg(test)]
                    self.writes.fetch_add(1, Ordering::SeqCst);
                    Ok(write(bytes))
                })
                .map_err(err)
        })
    }
    pub(crate) fn observe(&self, join: bool) -> Result<View, String> {
        if join {
            self.tasks.join_finished(self)?;
        }
        let process = self.process.try_lock().map_err(err)?;
        let writer = self.writer.try_lock().map_err(err)?;
        Ok(View {
            original: self.id,
            child_retained: process.child.is_some(),
            spawn_attempted: process.attempted,
            reaped: process.reaped,
            uncertain: process.uncertain,
            writer_retained: writer.is_some(),
            input_retained: self
                .state
                .get()
                .map(|s| s.input.try_lock().map(|i| i.is_some()).map_err(err))
                .transpose()?
                .unwrap_or(false),
            pending_requests: self
                .state
                .get()
                .map(|s| s.pending.try_lock().map(|p| p.len()).map_err(err))
                .transpose()?
                .unwrap_or(0),
            stop: self.stop.load(Ordering::SeqCst),
            done: self.done.load(Ordering::SeqCst),
            tasks: self.tasks.view()?,
        })
    }
    pub(super) fn cleanup(&self) -> Result<(), String> {
        let _ = self.before_effect(false);
        let mut stopping = None;
        loop {
            let mut process = self.process.lock().map_err(err)?;
            let exited = match process.original_exit() {
                Ok(value) => value.is_some(),
                Err(_) => {
                    process.uncertain = true;
                    break;
                }
            };
            if self.stop.load(Ordering::SeqCst) && stopping.is_none() {
                stopping = Some(Instant::now());
                if process.signal(libc::SIGTERM).is_err() {
                    process.uncertain = true;
                    break;
                }
            }
            if stopping.is_some_and(|t| t.elapsed() > Duration::from_millis(500))
                && process.signal(libc::SIGKILL).is_err()
            {
                process.uncertain = true;
                break;
            }
            if exited {
                break;
            }
            if stopping.is_some_and(|t| t.elapsed() > Duration::from_secs(4)) {
                process.uncertain = true;
                break;
            }
            drop(process);
            std::thread::sleep(Duration::from_millis(25));
        }
        let started = Instant::now();
        loop {
            let mut process = self.process.lock().map_err(err)?;
            if process.reaped {
                break;
            }
            if process.original_exit().is_err() {
                process.uncertain = true;
                break;
            }
            let pid = process
                .child
                .as_ref()
                .ok_or("Original IDE child missing")?
                .id() as i32;
            match native_session_pids(pid) {
                Ok(pids) => {
                    let children: Vec<_> = pids.into_iter().filter(|p| *p != pid).collect();
                    if children.is_empty() {
                        break;
                    }
                    // Session/PID discovery is observation only. A recycled
                    // member PID or a moved process group cannot acquire the
                    // original leader's negative signal authority.
                    if children
                        .iter()
                        .any(|pid| unsafe { libc::getpgid(*pid) } != pid_of(&process))
                    {
                        process.uncertain = true;
                        break;
                    }
                    if process.signal(libc::SIGKILL).is_err() {
                        process.uncertain = true;
                        break;
                    }
                }
                Err(_) => {
                    process.uncertain = true;
                    break;
                }
            }
            if started.elapsed() > Duration::from_secs(2) {
                process.uncertain = true;
                break;
            }
            drop(process);
            std::thread::sleep(Duration::from_millis(25));
        }
        let mut process = self.process.lock().map_err(err)?;
        if !process.uncertain && !process.reaped {
            let child = process.child.as_mut().ok_or("Original IDE child missing")?;
            match child.wait() {
                Ok(_) => process.reaped = true,
                Err(error) => {
                    if error.raw_os_error() == Some(libc::ECHILD) {
                        process.reaped = true;
                    }
                    process.uncertain = true;
                }
            }
        }
        let uncertain = process.uncertain;
        drop(process);
        // A reaped leader and empty session scan cannot settle descendants
        // that escaped the session. The original Tools writer stays fenced.
        let writer_retained = self.writer.lock().map_err(err)?.is_some();
        if writer_retained {
            self.process.lock().map_err(err)?.uncertain = true;
            return Err("Original IDE descendant cleanup is unproven. The Tools writer remains held for recovery.".into());
        }
        if uncertain {
            Err("Development process cleanup is uncertain. Project writes remain fenced for recovery.".into())
        } else {
            Ok(())
        }
    }
}
impl Process {
    fn original_exit(&mut self) -> Result<Option<()>, String> {
        if self.reaped {
            return Err("Original IDE child was already reaped".into());
        }
        let id = self
            .child
            .as_ref()
            .ok_or("Original IDE child is unavailable")?
            .id();
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        if unsafe {
            libc::waitid(
                libc::P_PID,
                id,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        } < 0
        {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ECHILD) {
                self.reaped = true;
            }
            self.uncertain = true;
            return Err(err(error));
        }
        Ok((info.si_signo != 0).then_some(()))
    }
    fn signal(&mut self, signal: i32) -> Result<(), String> {
        self.original_exit()?;
        let id = self
            .child
            .as_ref()
            .ok_or("Original IDE child missing")?
            .id() as i32;
        // Only the retained original process-group number is signalled. The
        // unreaped leader anchors that PGID; enumerated members never do.
        self.original_exit()?;
        #[cfg(test)]
        signal_observer::record();
        unsafe {
            libc::kill(-id, signal);
        }
        Ok(())
    }
}
fn pid_of(process: &Process) -> i32 {
    process.child.as_ref().map_or(-1, |child| child.id() as i32)
}
#[cfg(test)]
mod signal_observer {
    thread_local! { static COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
    pub(super) fn record() {
        COUNT.with(|c| c.set(c.get() + 1));
    }
    pub(super) fn count() -> usize {
        COUNT.with(std::cell::Cell::get)
    }
}
#[cfg(target_os = "macos")]
fn native_session_pids(session: i32) -> Result<Vec<i32>, String> {
    // SDK enumeration avoids creating a new, unretained ps helper during cleanup.
    const PROC_ALL_PIDS: u32 = 1;
    let mut pids = vec![0i32; 65536];
    let bytes = (pids.len() * std::mem::size_of::<i32>()) as i32;
    let count = unsafe { libc::proc_listpids(PROC_ALL_PIDS, 0, pids.as_mut_ptr().cast(), bytes) };
    if count <= 0 || count >= bytes || !(count as usize).is_multiple_of(std::mem::size_of::<i32>())
    {
        return Err("Original IDE session observation unavailable".into());
    }
    pids.truncate(count as usize / std::mem::size_of::<i32>());
    pids.retain(|p| *p > 1 && unsafe { libc::getsid(*p) } == session);
    Ok(pids)
}
#[cfg(not(target_os = "macos"))]
fn native_session_pids(_session: i32) -> Result<Vec<i32>, String> {
    Err("Original IDE session inspection is unavailable".into())
}

#[cfg(test)]
#[path = "ide_service_owner_tests.rs"]
mod tests;
