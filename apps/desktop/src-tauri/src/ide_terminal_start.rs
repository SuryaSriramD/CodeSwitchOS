//! Process-local ownership exists before opening the backend. Missing ownership
//! after restart is unknown; only an explicit fresh start may create an owner.
use super::*;
use std::sync::atomic::AtomicU8;

const PENDING: u8 = 0;
const CANCELLED: u8 = 1;
const SPAWN_COMMITTED: u8 = 2;
const START_OWNER_LIMIT: usize = 8;
const SETTLED_FAILURE_LIMIT: usize = 128;

// Inert, process-local proof only: no Backend, writer, child, or Stop capability.
// Entries are never evicted to admit new starts; saturation preserves the owner.
#[derive(Clone)]
pub(super) struct SettledFailure {
    request: TerminalStart,
    core_instance: Uuid,
    core_generation: u64,
    receipt: codeswitch_orchestrator::native_process_evidence::NativeProcessReceipt,
}
fn same_start(a: &TerminalStart, b: &TerminalStart) -> bool {
    a.request_id == b.request_id
        && a.scope.expected_project_id == b.scope.expected_project_id
        && a.scope.expected_project_revision == b.scope.expected_project_revision
        && a.scope.working_copy == b.scope.working_copy
        && a.rows == b.rows
        && a.cols == b.cols
}
impl SettledFailure {
    fn matches_history(
        &self,
        backend: &Backend,
        history: &codeswitch_orchestrator::native_process_evidence::NativeProcessHistory,
    ) -> bool {
        let a = &self.receipt;
        let b = &history.receipt;
        self.core_instance == backend.session.instance()
            && self.core_generation == backend.session.generation()
            && history.intent.descriptor.request_id == self.request.request_id
            && history.intent.descriptor.original_project_revision
                == self.request.scope.expected_project_revision
            && self
                .request
                .scope
                .working_copy
                .as_ref()
                .is_none_or(|binding| binding == &history.intent.descriptor.binding)
            && a.project_id == b.project_id
            && a.process_run_id == b.process_run_id
            && a.command_id == b.command_id
            && a.event_id == b.event_id
            && a.revision == b.revision
            && a.project_sequence == b.project_sequence
            && a.request_digest == b.request_digest
            && !a.execution_available
            && !b.execution_available
    }
}
#[cfg(test)]
type SpawnBoundary = Mutex<
    Option<(
        std::sync::mpsc::SyncSender<()>,
        std::sync::mpsc::Receiver<()>,
    )>,
>;

pub(super) struct OriginalStart {
    pub(super) activity: Option<Arc<workbench::Retained>>,
    request: TerminalStart,
    registration: usize,
    command: Option<Vec<String>>,
    gate: AtomicU8,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) finished: AtomicBool,
    pub(super) retained: Mutex<Option<FailedStart>>,
    pub(super) terminal: Mutex<Option<Arc<Terminal>>>,
    pub(super) launch: Mutex<Option<TerminalLaunch>>,
    pub(super) handoff_failed: AtomicBool,
    cleanup_scheduled: AtomicBool,
    binding: Mutex<Option<codeswitch_orchestrator::working_copy::WorkingCopyBinding>>,
    #[cfg(test)]
    before_spawn: SpawnBoundary,
    #[cfg(test)]
    after_spawn_commit: SpawnBoundary,
    #[cfg(test)]
    fail_control_handoff: AtomicBool,
    #[cfg(test)]
    before_handoff_failure: SpawnBoundary,
    #[cfg(test)]
    before_cleanup_take: SpawnBoundary,
    #[cfg(test)]
    cleanup_workers_started: AtomicUsize,
}
/// This retains observations and real handles, never a PID-derived capability.
/// A child retained here has uncertain cleanup and cannot release its writer.
pub(super) struct FailedStart {
    pub(super) backend: Backend,
    pub(super) evidence: Option<TerminalEvidence>,
    pub(super) writer: Option<DirectChatWriter>,
    pub(super) child: Option<Box<dyn portable_pty::Child + Send + Sync>>,
    pub(super) no_child_proven: bool,
    pub(super) detail: String,
}
impl OriginalStart {
    fn matches(&self, request: &TerminalStart, command: Option<&[String]>) -> bool {
        self.request.request_id == request.request_id
            && self.request.scope.expected_project_id == request.scope.expected_project_id
            && self.request.scope.expected_project_revision
                == request.scope.expected_project_revision
            && self.request.scope.working_copy == request.scope.working_copy
            && self.request.rows == request.rows
            && self.request.cols == request.cols
            && command.is_none_or(|command| {
                self.command
                    .as_deref()
                    .is_none_or(|original| original == command)
            })
    }
    pub(super) fn request_stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self
            .gate
            .compare_exchange(PENDING, CANCELLED, Ordering::SeqCst, Ordering::SeqCst);
    }
    pub(super) fn commit_spawn(&self) -> Result<(), String> {
        #[cfg(test)]
        Self::await_boundary(&self.before_spawn)?;
        self.gate
            .compare_exchange(PENDING, SPAWN_COMMITTED, Ordering::SeqCst, Ordering::SeqCst)
            .map(|_| ())
            .map_err(|_| "Original terminal request was cancelled before spawn".to_string())?;
        #[cfg(test)]
        Self::await_boundary(&self.after_spawn_commit)?;
        Ok(())
    }
    #[cfg(test)]
    fn await_boundary(boundary: &SpawnBoundary) -> Result<(), String> {
        if let Some((entered, release)) = boundary.lock().unwrap().take() {
            entered.send(()).map_err(err)?;
            release.recv_timeout(Duration::from_secs(5)).map_err(err)?;
        }
        Ok(())
    }
    pub(super) fn deliver_control(&self, sender: std::sync::mpsc::SyncSender<()>) -> bool {
        #[cfg(test)]
        if self.fail_control_handoff.load(Ordering::SeqCst) {
            return false;
        }
        sender.send(()).is_ok()
    }
    pub(super) fn publish_handoff_failure(&self) {
        #[cfg(test)]
        let _ = Self::await_boundary(&self.before_handoff_failure);
        self.handoff_failed.store(true, Ordering::SeqCst);
    }
    #[cfg(test)]
    pub(super) fn await_cleanup_take(&self) {
        if self.cleanup_scheduled.load(Ordering::SeqCst) {
            let _ = Self::await_boundary(&self.before_cleanup_take);
        }
    }
    pub(super) fn cancelled(&self) -> bool {
        self.gate.load(Ordering::SeqCst) == CANCELLED
    }
    pub(super) fn retain_failure(&self, failure: FailedStart) {
        *self
            .retained
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(failure);
        self.finished.store(true, Ordering::SeqCst);
    }
    pub(super) fn retain_terminal(&self, terminal: Arc<Terminal>) {
        *self
            .terminal
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(terminal);
    }
    pub(super) fn bind(&self, binding: &codeswitch_orchestrator::working_copy::WorkingCopyBinding) {
        *self
            .binding
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(binding.clone());
    }
    fn blocks_copy(
        &self,
        project: Uuid,
        binding: &codeswitch_orchestrator::working_copy::WorkingCopyBinding,
    ) -> bool {
        if self.request.scope.expected_project_id != project || self.evictable() {
            return false;
        }
        self.binding.try_lock().ok().is_none_or(|known| {
            known
                .as_ref()
                .or(self.request.scope.working_copy.as_ref())
                .is_none_or(|original| original == binding)
        })
    }
    pub(super) fn in_progress(&self) -> bool {
        !self.finished.load(Ordering::SeqCst)
            || self
                .launch
                .try_lock()
                .ok()
                .is_none_or(|launch| launch.is_some())
            || self
                .terminal
                .try_lock()
                .ok()
                .is_none_or(|terminal| terminal.as_ref().is_some_and(|terminal| terminal.active()))
    }
    pub(super) fn resume_retained_cleanup(self: &Arc<Self>) -> Result<(), String> {
        if !self.handoff_failed.load(Ordering::SeqCst)
            || !self
                .launch
                .try_lock()
                .ok()
                .is_some_and(|launch| launch.is_some())
            || self
                .cleanup_scheduled
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
        {
            return Ok(());
        }
        self.request_stop();
        #[cfg(test)]
        self.cleanup_workers_started.fetch_add(1, Ordering::SeqCst);
        let result = prepare_control_worker(Arc::clone(self))
            .and_then(|sender| sender.send(()).map_err(err));
        if result.is_err() {
            self.cleanup_scheduled.store(false, Ordering::SeqCst);
        }
        result
    }
    pub(super) fn failed_start_settled(&self) -> bool {
        // A durable no-spawn observation can precede writer release. Do not let
        // the UI discard this recovery identity until the actual owner is done.
        self.evictable()
            && self.retained.try_lock().ok().is_some_and(|retained| {
                retained.as_ref().is_some_and(|failed| {
                    failed.no_child_proven && failed.child.is_none() && failed.writer.is_none()
                })
            })
    }
    fn settled_failure(&self) -> Option<SettledFailure> {
        if !self.failed_start_settled() {
            return None;
        }
        let retained = self.retained.try_lock().ok()?;
        let failed = retained.as_ref()?;
        let receipt = if let Some(evidence) = failed.evidence.as_ref() {
            evidence.view().receipt
        } else {
            let terminal = self.terminal.try_lock().ok()?;
            let output = terminal.as_ref()?.output.try_lock().ok()?;
            output.evidence.as_ref()?.receipt.clone()
        };
        Some(SettledFailure {
            request: self.request.clone(),
            core_instance: failed.backend.session.instance(),
            core_generation: failed.backend.session.generation(),
            receipt,
        })
    }
    fn evictable(&self) -> bool {
        if !self.finished.load(Ordering::SeqCst) {
            return false;
        }
        if self
            .launch
            .try_lock()
            .ok()
            .is_none_or(|launch| launch.is_some())
        {
            return false;
        }
        let Ok(retained) = self.retained.try_lock() else {
            return false;
        };
        if retained.as_ref().is_some_and(|failed| {
            !failed.no_child_proven || failed.child.is_some() || failed.writer.is_some()
        }) {
            return false;
        }
        let failed_evidence_retained = retained
            .as_ref()
            .and_then(|failed| failed.evidence.as_ref())
            .is_some_and(|evidence| !evidence.pending());
        let Ok(terminal) = self.terminal.try_lock() else {
            return false;
        };
        let terminal_retained = terminal.as_ref().is_some_and(|terminal| {
            !terminal.active()
                && (terminal.settlement_confirmed.load(Ordering::SeqCst)
                    || retained.as_ref().is_some_and(|failed| {
                        failed.no_child_proven && failed.child.is_none() && failed.writer.is_none()
                    }))
                && terminal
                    .pending_evidence
                    .try_lock()
                    .ok()
                    .is_some_and(|pending| {
                        pending.as_ref().is_none_or(|evidence| !evidence.pending())
                    })
                && !terminal.metadata_failed.load(Ordering::SeqCst)
                && terminal.metadata_enqueued.load(Ordering::SeqCst)
                    == terminal.metadata_retained.load(Ordering::SeqCst)
                && terminal.output.try_lock().ok().is_some_and(|output| {
                    output
                        .evidence
                        .as_ref()
                        .is_some_and(|evidence| evidence.persistence == "retained")
                })
        });
        failed_evidence_retained || terminal_retained
    }
}

impl IdeWorkspaceBroker {
    pub(super) fn register_start(
        &self,
        request: &TerminalStart,
        command: Option<Vec<String>>,
    ) -> Result<(Arc<OriginalStart>, bool), String> {
        if request.request_id.is_nil() || request.scope.expected_project_id.is_nil() {
            return Err("Original terminal request identity is required".into());
        }
        size(request.rows, request.cols)?;
        let mut requests = self
            .starts
            .lock()
            .map_err(|_| "Terminal startup registry is unavailable")?;
        let key = (request.scope.expected_project_id, request.request_id);
        if let Some(original) = requests.get(&key) {
            if !original.matches(request, command.as_deref()) {
                return Err(
                    "Terminal request already names different original input or dimensions".into(),
                );
            }
            return Ok((Arc::clone(original), false));
        }
        let mut settled = self
            .settled_failures
            .lock()
            .map_err(|_| "Terminal settlement records are unavailable")?;
        if let Some(proof) = settled.get(&key) {
            if !same_start(&proof.request, request) {
                return Err(
                    "Terminal request already names different original input or dimensions".into(),
                );
            }
            return Err("Original terminal start already settled without a child. Inspect its history; this request will not launch again.".into());
        }
        let live = self
            .observed
            .lock()
            .map_err(|_| "Terminal observations are unavailable")?
            .get(&key)
            .and_then(std::sync::Weak::upgrade);
        if let Some(terminal) = &live {
            if terminal.original_scope.expected_project_revision
                != request.scope.expected_project_revision
                || terminal.original_scope.working_copy != request.scope.working_copy
                || terminal.original_rows != request.rows
                || terminal.original_cols != request.cols
            {
                return Err(
                    "Terminal request already names different original input or dimensions".into(),
                );
            }
        }
        if self.closing.load(Ordering::SeqCst) && live.is_none() {
            return Err("CodeSwitchOS is closing".into());
        }
        let mut retired = Vec::new();
        for (key, original) in requests.iter() {
            if !original.evictable() {
                continue;
            }
            // Failed starts retain their proof before the actual owner is dropped.
            if original
                .retained
                .try_lock()
                .ok()
                .is_none_or(|failed| failed.is_some())
            {
                let Some(proof) = original.settled_failure() else {
                    continue;
                };
                if !settled.contains_key(key) && settled.len() >= SETTLED_FAILURE_LIMIT {
                    return Err("Terminal failed-start settlement records reached their process-local capacity; original recovery records remain retained".into());
                }
                if let Some(previous) = settled.get(key) {
                    if !same_start(&previous.request, &proof.request)
                        || previous.core_instance != proof.core_instance
                        || previous.core_generation != proof.core_generation
                        || previous.receipt.project_id != proof.receipt.project_id
                        || previous.receipt.process_run_id != proof.receipt.process_run_id
                        || previous.receipt.command_id != proof.receipt.command_id
                        || previous.receipt.event_id != proof.receipt.event_id
                        || previous.receipt.revision != proof.receipt.revision
                        || previous.receipt.project_sequence != proof.receipt.project_sequence
                        || previous.receipt.request_digest != proof.receipt.request_digest
                        || previous.receipt.execution_available != proof.receipt.execution_available
                    {
                        return Err(
                            "Original terminal settlement record conflicts; no start was admitted"
                                .into(),
                        );
                    }
                } else {
                    settled.insert(*key, proof);
                }
            }
            retired.push(*key);
        }
        for key in retired {
            requests.remove(&key);
        }
        drop(settled);
        if requests.len() >= START_OWNER_LIMIT {
            return Err("Original terminal requests still require settlement or recovery".into());
        }
        let activity = if let Some(terminal) = &live {
            terminal.activity.clone()
        } else if let Some(ledger) = &self.activity {
            match workbench::admit(
                ledger,
                Family::Terminal,
                request.request_id,
                request.scope.expected_project_id,
                &(request, &command),
            )? {
                workbench::Admission::New(pending) => Some(pending.retain()),
                workbench::Admission::Existing => return Err(
                    "Original terminal handoff is retained; inspect it instead of starting again"
                        .into(),
                ),
            }
        } else {
            None
        }; // Only cfg(test) Default can create an untracked broker.
        let original = Arc::new(OriginalStart {
            activity,
            request: request.clone(),
            registration: self
                .start_sequence
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |sequence| {
                    sequence.checked_add(1)
                })
                .map_err(|_| "Terminal startup identity sequence is exhausted")?,
            command: if live.is_some() { None } else { command },
            gate: AtomicU8::new(if live.is_some() {
                SPAWN_COMMITTED
            } else {
                PENDING
            }),
            stop: live
                .as_ref()
                .map(|terminal| Arc::clone(&terminal.stop))
                .unwrap_or_else(|| Arc::new(AtomicBool::new(false))),
            finished: AtomicBool::new(live.is_some()),
            retained: Mutex::new(None),
            terminal: Mutex::new(live.clone()),
            launch: Mutex::new(None),
            handoff_failed: AtomicBool::new(false),
            cleanup_scheduled: AtomicBool::new(false),
            binding: Mutex::new(live.as_ref().map(|terminal| terminal.binding.clone())),
            #[cfg(test)]
            before_spawn: Mutex::new(None),
            #[cfg(test)]
            after_spawn_commit: Mutex::new(None),
            #[cfg(test)]
            fail_control_handoff: AtomicBool::new(false),
            #[cfg(test)]
            before_handoff_failure: Mutex::new(None),
            #[cfg(test)]
            before_cleanup_take: Mutex::new(None),
            #[cfg(test)]
            cleanup_workers_started: AtomicUsize::new(0),
        });
        requests.insert(key, Arc::clone(&original));
        Ok((original, live.is_none()))
    }
    pub(super) fn retained_activity(
        &self,
        project: Uuid,
        request: Uuid,
    ) -> Result<Arc<workbench::Retained>, String> {
        if let Some(original) = self
            .starts
            .lock()
            .map_err(|_| "Terminal startup registry is unavailable")?
            .get(&(project, request))
        {
            return original
                .activity
                .as_ref()
                .cloned()
                .ok_or_else(|| "Original terminal activity is unavailable".into());
        }
        self.observed
            .lock()
            .map_err(|_| "Terminal observations are unavailable")?
            .get(&(project, request))
            .and_then(std::sync::Weak::upgrade)
            .and_then(|terminal| terminal.activity.clone())
            .ok_or_else(|| {
                "Original terminal owner is absent; only history inspection is available".into()
            })
    }
    pub(super) fn pending_start_in_copy(
        &self,
        request: &TerminalStart,
        binding: &codeswitch_orchestrator::working_copy::WorkingCopyBinding,
    ) -> Result<bool, String> {
        let requests = self
            .starts
            .lock()
            .map_err(|_| "Terminal startup registry is unavailable")?;
        let registration = requests
            .get(&(request.scope.expected_project_id, request.request_id))
            .ok_or("Original terminal startup ownership is unavailable")?
            .registration;
        let originals: Vec<_> = requests
            .iter()
            .filter(|((project, id), original)| {
                *project == request.scope.expected_project_id
                    && *id != request.request_id
                    && original.registration < registration
            })
            .map(|(_, original)| Arc::clone(original))
            .collect();
        drop(requests);
        Ok(originals
            .iter()
            .any(|original| original.blocks_copy(request.scope.expected_project_id, binding)))
    }
    pub(super) fn original_start(
        &self,
        request: &TerminalStart,
    ) -> Result<Option<Arc<OriginalStart>>, String> {
        let original = self
            .starts
            .lock()
            .map_err(|_| "Terminal startup registry is unavailable")?
            .get(&(request.scope.expected_project_id, request.request_id))
            .cloned();
        if original
            .as_ref()
            .is_some_and(|original| !original.matches(request, None))
        {
            return Err(
                "Terminal request already names different original input or dimensions".into(),
            );
        }
        if original.is_none()
            && self
                .settled_failures
                .lock()
                .map_err(|_| "Terminal settlement records are unavailable")?
                .get(&(request.scope.expected_project_id, request.request_id))
                .is_some_and(|proof| !same_start(&proof.request, request))
        {
            return Err(
                "Terminal request already names different original input or dimensions".into(),
            );
        }
        Ok(original)
    }
    pub(super) fn failed_start_is_settled(
        &self,
        backend: &Backend,
        history: &codeswitch_orchestrator::native_process_evidence::NativeProcessHistory,
    ) -> Result<bool, String> {
        let key = (
            history.intent.descriptor.project_id,
            history.intent.descriptor.request_id,
        );
        let original = self
            .starts
            .lock()
            .map_err(|_| "Terminal startup registry is unavailable")?
            .get(&key)
            .cloned();
        if original
            .as_ref()
            .and_then(|owner| owner.settled_failure())
            .is_some_and(|proof| proof.matches_history(backend, history))
        {
            return Ok(true);
        }
        Ok(self
            .settled_failures
            .lock()
            .map_err(|_| "Terminal settlement records are unavailable")?
            .get(&key)
            .is_some_and(|proof| proof.matches_history(backend, history)))
    }
    pub(super) fn recover_request(
        &self,
        backend: &Backend,
        request: TerminalStart,
    ) -> Result<TerminalRequestInspectResult, String> {
        let original = self.original_start(&request)?;
        let input = TerminalRequestInspectInput {
            project_id: request.scope.expected_project_id,
            request_id: request.request_id,
        };
        let OriginalInspection {
            history,
            terminal,
            live_owner_matches,
        } = self.inspect_original(backend, input.project_id, input.request_id)?;
        // A historical read grants no cleanup/evidence authority. The actual
        // retained owner must belong to this exact native core and request.
        if let Some(original) = original {
            if live_owner_matches && original.finished.load(Ordering::SeqCst) {
                if let Ok(mut retained) = original.retained.try_lock() {
                    if let Some(failed) = retained.as_mut() {
                        if failed.backend.session.instance() == backend.session.instance()
                            && failed.backend.session.generation() == backend.session.generation()
                        {
                            if let Some(evidence) = failed.evidence.as_mut() {
                                evidence.flush_pending()?;
                            }
                            if failed.no_child_proven && failed.child.is_none() {
                                if let Some(writer) = failed.writer.as_ref() {
                                    failed.backend.finish(writer, true)?;
                                    failed.writer = None;
                                }
                            }
                        }
                    }
                }
                let private_terminal = original
                    .terminal
                    .lock()
                    .map_err(|_| "Original terminal metadata is unavailable")?
                    .clone();
                if let Some(private_terminal) = private_terminal.filter(|terminal| {
                    terminal.core_instance == backend.session.instance()
                        && terminal.core_generation == backend.session.generation()
                        && history
                            .as_ref()
                            .is_some_and(|history| history.intent.process_run_id == terminal.id)
                }) {
                    private_terminal.flush_original_metadata()?;
                }
                // An undelivered native child slot can resume cleanup only. The
                // worker takes that exact slot once; it contains no spawn code.
                original.resume_retained_cleanup()?;
            }
            if let Some(terminal) = &terminal {
                terminal.flush_original_metadata()?;
            }
        }
        // Deliberately no fallback to register_start, prepare, or start_command.
        self.inspect_request(backend, input)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::Fixture;
    use super::*;

    fn request(f: &Fixture) -> TerminalStart {
        TerminalStart {
            request_id: Uuid::new_v4(),
            scope: f.scope.clone(),
            rows: 24,
            cols: 80,
        }
    }
    fn command(script: &str) -> CommandBuilder {
        let mut command = CommandBuilder::new("/bin/sh");
        command.args(["-c", script]);
        command
    }
    fn stop(broker: &IdeWorkspaceBroker, request: &TerminalStart) -> TerminalRequestStopResult {
        broker
            .stop_original(TerminalRequestInspectInput {
                project_id: request.scope.expected_project_id,
                request_id: request.request_id,
            })
            .unwrap()
    }
    fn boundary(
        slot: &SpawnBoundary,
    ) -> (
        std::sync::mpsc::Receiver<()>,
        std::sync::mpsc::SyncSender<()>,
    ) {
        let (entered_tx, entered_rx) = std::sync::mpsc::sync_channel(1);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
        *slot.lock().unwrap() = Some((entered_tx, release_rx));
        (entered_rx, release_tx)
    }
    fn launch(
        f: &Fixture,
        broker: &Arc<IdeWorkspaceBroker>,
        request: &TerminalStart,
        original: &Arc<OriginalStart>,
        command: CommandBuilder,
    ) -> std::thread::JoinHandle<Result<TerminalView, String>> {
        let backend = f.backend();
        let broker = Arc::clone(broker);
        let request = request.clone();
        let original = Arc::clone(original);
        std::thread::spawn(move || {
            broker.start_registered(backend, request, original, true, Some(command))
        })
    }
    fn await_settled(
        f: &Fixture,
        broker: &IdeWorkspaceBroker,
        request: &TerminalStart,
    ) -> TerminalView {
        let deadline = Instant::now() + Duration::from_secs(7);
        loop {
            let inspected = broker.recover_request(&f.backend, request.clone()).unwrap();
            if let Some(terminal) = inspected.terminal {
                if terminal.phase == "exited" {
                    return terminal;
                }
            }
            assert!(
                Instant::now() < deadline,
                "original terminal did not settle"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    #[test]
    fn registered_original_stop_precedes_store_wait_and_duplicate_cannot_replace_owner() {
        let f = Fixture::new();
        let broker = Arc::new(IdeWorkspaceBroker::default());
        let request = request(&f);
        let shell = command("printf wrong > unexpected-launch");
        let argv = command_argv(&shell).unwrap();
        let (original, fresh) = broker.register_start(&request, Some(argv.clone())).unwrap();
        assert!(fresh);
        let held_store =
            codeswitch_storage::Store::open(f.root.parent().unwrap().join("state.db"), &[71; 32])
                .unwrap();
        let gate = held_store.dispatch_guard().unwrap();
        let worker = launch(&f, &broker, &request, &original, shell);
        let (same, duplicate_fresh) = broker.register_start(&request, Some(argv)).unwrap();
        assert!(!duplicate_fresh && Arc::ptr_eq(&same, &original));
        let mut changed = request.clone();
        changed.cols += 1;
        assert!(broker.register_start(&changed, None).is_err());
        let before = Instant::now();
        let stopped = stop(&broker, &request);
        assert!(stopped.found && stopped.stop_requested && !stopped.execution_available);
        assert!(before.elapsed() < Duration::from_millis(250));
        assert!(original.cancelled());
        assert!(!worker.is_finished());
        drop(gate);
        assert!(worker
            .join()
            .unwrap()
            .unwrap_err()
            .contains("cancelled before spawn"));
        let history = broker.recover_request(&f.backend, request.clone()).unwrap();
        assert!(history.terminal.is_none());
        let history = history.history.unwrap();
        assert_eq!(history.phase, "launchNotStarted");
        assert!(!history.observations.iter().any(|observation| matches!(
            observation.data,
            NativeProcessData::SpawnObserved { .. }
        )));
        let ids: Vec<_> = history
            .observations
            .iter()
            .map(|observation| observation.event_id)
            .collect();
        let again = broker
            .recover_request(&f.backend, request.clone())
            .unwrap()
            .history
            .unwrap();
        assert_eq!(
            ids,
            again
                .observations
                .iter()
                .map(|observation| observation.event_id)
                .collect::<Vec<_>>()
        );
        assert!(!f.root.join("unexpected-launch").exists());
        assert!(broker
            .start_command(
                f.backend(),
                request,
                command("printf wrong > unexpected-launch")
            )
            .is_err());
        assert!(!f.root.join("unexpected-launch").exists());
    }

    #[test]
    fn cancellation_at_spawn_boundary_records_no_launch_and_late_stop_owns_actual_child() {
        for cancellation_wins in [true, false] {
            let f = Fixture::new();
            let broker = Arc::new(IdeWorkspaceBroker::default());
            let request = request(&f);
            let shell = command("printf x >> launch-count; sleep 20");
            let (original, fresh) = broker
                .register_start(&request, Some(command_argv(&shell).unwrap()))
                .unwrap();
            assert!(fresh);
            let slot = if cancellation_wins {
                &original.before_spawn
            } else {
                &original.after_spawn_commit
            };
            let (entered, release) = boundary(slot);
            let worker = launch(&f, &broker, &request, &original, shell);
            entered.recv_timeout(Duration::from_secs(5)).unwrap();
            let stop_result = stop(&broker, &request);
            assert!(stop_result.found && stop_result.stop_requested);
            assert_eq!(original.cancelled(), cancellation_wins);
            release.send(()).unwrap();
            let result = worker.join().unwrap();
            if cancellation_wins {
                assert!(result.unwrap_err().contains("cancelled before spawn"));
                let history = broker
                    .recover_request(&f.backend, request.clone())
                    .unwrap()
                    .history
                    .unwrap();
                assert_eq!(history.phase, "launchNotStarted");
                assert!(original.terminal.lock().unwrap().is_some());
                assert!(original
                    .retained
                    .lock()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .evidence
                    .is_none());
                assert!(
                    broker
                        .recover_request(&f.backend, request.clone())
                        .unwrap()
                        .failed_start_settled
                );
                let next = TerminalStart {
                    request_id: Uuid::new_v4(),
                    ..request.clone()
                };
                broker.register_start(&next, None).unwrap();
                let retired = broker.recover_request(&f.backend, request.clone()).unwrap();
                assert!(retired.failed_start_settled && retired.terminal.is_none());
                assert_eq!(
                    retired.history.unwrap().receipt.request_digest,
                    history.receipt.request_digest
                );
                assert!(!f.root.join("launch-count").exists());
            } else {
                result.unwrap();
                let settled = await_settled(&f, &broker, &request);
                assert!(settled.observation.ended_at_ms.is_some());
                let history = broker
                    .recover_request(&f.backend, request.clone())
                    .unwrap()
                    .history
                    .unwrap();
                assert_eq!(
                    history
                        .observations
                        .iter()
                        .filter(|observation| matches!(
                            observation.data,
                            NativeProcessData::SpawnObserved { .. }
                        ))
                        .count(),
                    1
                );
                if let Ok(count) = std::fs::read_to_string(f.root.join("launch-count")) {
                    assert_eq!(count, "x");
                }
            }
            let writer = f
                .backend
                .service
                .reserve_working_copy_writer(
                    &f.backend.session,
                    &f.backend.resolve(&f.scope).unwrap().binding,
                    Uuid::new_v4(),
                )
                .unwrap();
            f.backend.finish(&writer, true).unwrap();
        }
    }

    #[test]
    fn failed_control_handoff_retains_actual_child_and_recovers_cleanup_without_reexecution() {
        let f = Fixture::new();
        let broker = Arc::new(IdeWorkspaceBroker::default());
        let request = request(&f);
        let shell = command("printf x >> launch-count; sleep 20");
        let (original, fresh) = broker
            .register_start(&request, Some(command_argv(&shell).unwrap()))
            .unwrap();
        assert!(fresh);
        original.fail_control_handoff.store(true, Ordering::SeqCst);
        let failure = broker
            .start_registered(
                f.backend(),
                request.clone(),
                Arc::clone(&original),
                true,
                Some(shell),
            )
            .unwrap_err();
        assert!(failure.contains("control handoff failed"));
        assert!(original
            .launch
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .child
            .process_id()
            .is_some());
        let before = broker
            .inspect_request(
                &f.backend,
                TerminalRequestInspectInput {
                    project_id: request.scope.expected_project_id,
                    request_id: request.request_id,
                },
            )
            .unwrap()
            .terminal
            .unwrap();
        assert_eq!(before.phase, "unknown");
        let old_receipt = before.evidence.unwrap();
        assert_eq!(old_receipt.persistence, "pending");
        assert!(f
            .backend
            .service
            .reserve_working_copy_writer(
                &f.backend.session,
                &f.backend.resolve(&f.scope).unwrap().binding,
                Uuid::new_v4()
            )
            .is_err());
        let (cleanup_entered, release_cleanup) = boundary(&original.before_cleanup_take);
        broker.recover_request(&f.backend, request.clone()).unwrap();
        cleanup_entered
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        let mut callers = Vec::new();
        for _ in 0..4 {
            let concurrent = Arc::clone(&broker);
            let backend = f.backend();
            let retry = request.clone();
            callers.push(std::thread::spawn(move || {
                concurrent.recover_request(&backend, retry).unwrap()
            }));
        }
        for caller in callers {
            assert!(caller.join().unwrap().terminal.is_some());
        }
        let stopping = Arc::clone(&broker);
        let shutdown = std::thread::spawn(move || stopping.shutdown());
        assert_eq!(original.cleanup_workers_started.load(Ordering::SeqCst), 1);
        assert!(original.launch.lock().unwrap().is_some());
        release_cleanup.send(()).unwrap();
        let recovered = await_settled(&f, &broker, &request);
        shutdown.join().unwrap();
        assert_eq!(original.cleanup_workers_started.load(Ordering::SeqCst), 1);
        assert_eq!(recovered.session_id, before.session_id);
        assert!(recovered.evidence.unwrap().receipt.revision > old_receipt.receipt.revision);
        assert!(original.launch.lock().unwrap().is_none());
        let history = broker
            .recover_request(&f.backend, request.clone())
            .unwrap()
            .history
            .unwrap();
        assert_eq!(
            history
                .observations
                .iter()
                .filter(|observation| matches!(
                    observation.data,
                    NativeProcessData::SpawnObserved { .. }
                ))
                .count(),
            1
        );
        if let Ok(count) = std::fs::read_to_string(f.root.join("launch-count")) {
            assert_eq!(count, "x");
        }
        let writer = f
            .backend
            .service
            .reserve_working_copy_writer(
                &f.backend.session,
                &f.backend.resolve(&f.scope).unwrap().binding,
                Uuid::new_v4(),
            )
            .unwrap();
        f.backend.finish(&writer, true).unwrap();
    }

    #[test]
    fn restart_missing_original_and_provisional_historical_cancel_never_launch_or_relabel() {
        let f = Fixture::new();
        let forgotten = request(&f);
        let previous = IdeWorkspaceBroker::default();
        let (owner, _) = previous.register_start(&forgotten, None).unwrap();
        owner.request_stop();
        drop(previous);
        let reopened = IdeWorkspaceBroker::default();
        let absent = reopened.recover_request(&f.backend, forgotten).unwrap();
        assert!(
            absent.history.is_none() && absent.terminal.is_none() && !absent.execution_available
        );
        assert!(reopened.starts.lock().unwrap().is_empty());

        let first = IdeWorkspaceBroker::default();
        let request = request(&f);
        first
            .start_command(
                f.backend(),
                request.clone(),
                command("printf x >> launch-count"),
            )
            .unwrap();
        await_settled(&f, &first, &request);
        let old = first
            .recover_request(&f.backend, request.clone())
            .unwrap()
            .history
            .unwrap();
        let (provisional, fresh) = reopened.register_start(&request, None).unwrap();
        assert!(fresh);
        provisional.request_stop();
        assert!(reopened
            .start_registered(f.backend(), request.clone(), provisional, fresh, None)
            .unwrap_err()
            .contains("will not launch again"));
        let new = reopened
            .recover_request(&f.backend, request)
            .unwrap()
            .history
            .unwrap();
        assert_eq!(old.receipt.revision, new.receipt.revision);
        assert_eq!(
            old.observations
                .iter()
                .map(|o| o.event_id)
                .collect::<Vec<_>>(),
            new.observations
                .iter()
                .map(|o| o.event_id)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            std::fs::read_to_string(f.root.join("launch-count")).unwrap(),
            "x"
        );
    }

    #[test]
    fn cached_failed_start_proof_rejects_changed_receipt_and_core() {
        let f = Fixture::new();
        let broker = IdeWorkspaceBroker::default();
        let request = request(&f);
        let (original, fresh) = broker.register_start(&request, None).unwrap();
        original.request_stop();
        assert!(broker
            .start_registered(
                f.backend(),
                request.clone(),
                original,
                fresh,
                Some(command("printf wrong > unexpected-launch"))
            )
            .is_err());
        let next = TerminalStart {
            request_id: Uuid::new_v4(),
            ..request.clone()
        };
        broker.register_start(&next, None).unwrap();
        let key = (request.scope.expected_project_id, request.request_id);
        let proof = broker
            .settled_failures
            .lock()
            .unwrap()
            .get(&key)
            .unwrap()
            .clone();
        assert!(
            broker
                .recover_request(&f.backend, request.clone())
                .unwrap()
                .failed_start_settled
        );
        for wrong_core in [false, true] {
            let mut changed = proof.clone();
            if wrong_core {
                changed.core_instance = Uuid::new_v4();
            } else {
                changed.receipt.request_digest = "unrelated retained receipt".into();
            }
            broker.settled_failures.lock().unwrap().insert(key, changed);
            assert!(
                !broker
                    .recover_request(&f.backend, request.clone())
                    .unwrap()
                    .failed_start_settled
            );
        }
        broker.settled_failures.lock().unwrap().insert(key, proof);
        let mut new_core = f.backend();
        new_core.session = Arc::new(new_core.service.begin_execution_lifecycle().unwrap());
        let history_only = broker.recover_request(&new_core, request).unwrap();
        assert!(!history_only.failed_start_settled && history_only.terminal.is_none());
        assert!(!f.root.join("unexpected-launch").exists());
    }

    #[test]
    fn settlement_cache_saturation_and_conflict_preserve_original_owner_without_launch() {
        for conflict in [false, true] {
            let f = Fixture::new();
            let broker = IdeWorkspaceBroker::default();
            let request = request(&f);
            let (original, fresh) = broker.register_start(&request, None).unwrap();
            original.request_stop();
            assert!(broker
                .start_registered(
                    f.backend(),
                    request.clone(),
                    Arc::clone(&original),
                    fresh,
                    Some(command("printf wrong > unexpected-launch"))
                )
                .is_err());
            let proof = original.settled_failure().unwrap();
            {
                let mut cache = broker.settled_failures.lock().unwrap();
                if conflict {
                    let mut changed = proof.clone();
                    changed.receipt.request_digest = "different".into();
                    cache.insert(
                        (request.scope.expected_project_id, request.request_id),
                        changed,
                    );
                } else {
                    for _ in 0..SETTLED_FAILURE_LIMIT {
                        let mut inert = proof.clone();
                        inert.request.request_id = Uuid::new_v4();
                        cache.insert(
                            (request.scope.expected_project_id, inert.request.request_id),
                            inert,
                        );
                    }
                }
            }
            let before: Vec<_> = broker
                .settled_failures
                .lock()
                .unwrap()
                .iter()
                .map(|(key, value)| (*key, value.receipt.request_digest.clone()))
                .collect();
            let next = TerminalStart {
                request_id: Uuid::new_v4(),
                ..request.clone()
            };
            let error = broker.register_start(&next, None).err().unwrap();
            assert!(error.contains(if conflict { "conflicts" } else { "capacity" }));
            assert!(Arc::ptr_eq(
                broker
                    .starts
                    .lock()
                    .unwrap()
                    .get(&(request.scope.expected_project_id, request.request_id))
                    .unwrap(),
                &original
            ));
            assert!(!broker
                .starts
                .lock()
                .unwrap()
                .contains_key(&(next.scope.expected_project_id, next.request_id)));
            let after: Vec<_> = broker
                .settled_failures
                .lock()
                .unwrap()
                .iter()
                .map(|(key, value)| (*key, value.receipt.request_digest.clone()))
                .collect();
            assert_eq!(before, after);
            assert!(!f.root.join("unexpected-launch").exists());
        }
    }

    #[test]
    fn unresolved_start_owners_are_bounded_and_never_evicted_to_admit_new_work() {
        let f = Fixture::new();
        let broker = IdeWorkspaceBroker::default();
        let originals: Vec<_> = (0..START_OWNER_LIMIT)
            .map(|_| {
                let request = request(&f);
                let (owner, _) = broker.register_start(&request, None).unwrap();
                owner.request_stop();
                owner.finished.store(true, Ordering::SeqCst);
                (request, owner)
            })
            .collect();
        assert!(broker.register_start(&request(&f), None).is_err());
        assert_eq!(broker.starts.lock().unwrap().len(), START_OWNER_LIMIT);
        for (request, owner) in originals {
            let (again, fresh) = broker.register_start(&request, None).unwrap();
            assert!(!fresh && Arc::ptr_eq(&owner, &again));
            assert!(again.cancelled());
        }
    }
    #[test]
    fn actual_attempted_spawn_error_keeps_original_writer_and_cannot_be_replayed() {
        use std::os::unix::fs::PermissionsExt;
        let f = Fixture::new();
        let broker = IdeWorkspaceBroker::default();
        let request = request(&f);
        let program = f.root.join("unstartable-terminal");
        std::fs::write(
            &program,
            "#!/codeswitch-disposable-missing-interpreter\nexit 0\n",
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let command = CommandBuilder::new(&program);
        let argv = command_argv(&command).unwrap();
        let (original, fresh) = broker.register_start(&request, Some(argv.clone())).unwrap();
        let error = broker
            .start_registered(
                f.backend(),
                request.clone(),
                Arc::clone(&original),
                fresh,
                Some(command),
            )
            .unwrap_err();
        assert!(error.contains("cleanup is unproven"), "{error}");
        assert_eq!(original.gate.load(Ordering::SeqCst), SPAWN_COMMITTED);
        {
            let retained = original.retained.lock().unwrap();
            let retained = retained.as_ref().unwrap();
            assert!(
                !retained.no_child_proven && retained.child.is_none() && retained.writer.is_some()
            );
        }
        assert!(!original.failed_start_settled() && !original.evictable());
        let observed = broker.recover_request(&f.backend, request.clone()).unwrap();
        assert!(!observed.failed_start_settled);
        assert!(observed
            .history
            .unwrap()
            .observations
            .iter()
            .any(|entry| matches!(entry.data, NativeProcessData::SpawnFailed { .. })));
        assert!(original
            .retained
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .writer
            .is_some());
        let (again, fresh) = broker.register_start(&request, Some(argv)).unwrap();
        assert!(!fresh && Arc::ptr_eq(&again, &original));
        assert!(broker
            .start_registered(
                f.backend(),
                request.clone(),
                again,
                fresh,
                Some(CommandBuilder::new(&program))
            )
            .is_err());
        assert!(f
            .backend
            .service
            .reserve_direct_chat_writer(
                &f.backend.session,
                f.scope.expected_project_id,
                f.scope.expected_project_revision,
                Uuid::new_v4()
            )
            .is_err());
        assert!(stop(&broker, &request).stop_requested);
        assert!(original
            .retained
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .writer
            .is_some());
    }

    #[test]
    fn shutdown_waits_for_original_after_spawn_commit_and_vetoes_unattempted_os_spawn() {
        let f = Fixture::new();
        let broker = Arc::new(IdeWorkspaceBroker::default());
        let request = request(&f);
        let shell = command("printf wrong > unexpected-launch");
        let (original, fresh) = broker
            .register_start(&request, Some(command_argv(&shell).unwrap()))
            .unwrap();
        assert!(fresh);
        let (entered, release) = boundary(&original.after_spawn_commit);
        let worker = launch(&f, &broker, &request, &original, shell);
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(broker.observed.lock().unwrap().is_empty());
        let (shutdown_tx, shutdown_rx) = std::sync::mpsc::sync_channel(1);
        let stopping = Arc::clone(&broker);
        let shutdown = std::thread::spawn(move || {
            stopping.shutdown();
            shutdown_tx.send(()).unwrap();
        });
        let deadline = Instant::now() + Duration::from_secs(1);
        while !broker.closing.load(Ordering::SeqCst) {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert!(shutdown_rx
            .recv_timeout(Duration::from_millis(100))
            .is_err());
        release.send(()).unwrap();
        assert!(worker
            .join()
            .unwrap()
            .unwrap_err()
            .contains("closed before"));
        shutdown_rx.recv_timeout(Duration::from_secs(7)).unwrap();
        shutdown.join().unwrap();
        let inspected = broker.recover_request(&f.backend, request).unwrap();
        assert!(inspected.terminal.is_none());
        let history = inspected.history.unwrap();
        assert_eq!(history.phase, "launchNotStarted");
        assert!(!history.observations.iter().any(|o| matches!(
            o.data,
            NativeProcessData::SpawnFailed { .. } | NativeProcessData::SpawnObserved { .. }
        )));
        assert!(!f.root.join("unexpected-launch").exists());
    }
    #[test]
    fn later_registration_cannot_preempt_original_and_settled_owners_do_not_block_new_work() {
        let f = Fixture::new();
        let broker = IdeWorkspaceBroker::default();
        let first = request(&f);
        let second = request(&f);
        let first_command = command("read answer");
        let second_command = command("printf wrong > unexpected-launch");
        let (earlier, first_fresh) = broker
            .register_start(&first, Some(command_argv(&first_command).unwrap()))
            .unwrap();
        let (later, second_fresh) = broker
            .register_start(&second, Some(command_argv(&second_command).unwrap()))
            .unwrap();
        assert!(earlier.registration < later.registration);
        let live = broker
            .start_registered(
                f.backend(),
                first.clone(),
                earlier,
                first_fresh,
                Some(first_command),
            )
            .unwrap();
        assert!(broker
            .start_registered(
                f.backend(),
                second,
                later,
                second_fresh,
                Some(second_command)
            )
            .unwrap_err()
            .contains("this request was not launched"));
        assert!(stop(&broker, &first).stop_requested);
        assert_eq!(
            await_settled(&f, &broker, &first).session_id,
            live.session_id
        );
        assert!(!f.root.join("unexpected-launch").exists());
        let next = request(&f);
        broker
            .start_command(f.backend(), next.clone(), command("exit 0"))
            .unwrap();
        await_settled(&f, &broker, &next);
    }

    #[test]
    fn shutdown_resumes_child_when_handoff_failure_is_published_after_initial_scan() {
        let f = Fixture::new();
        let broker = Arc::new(IdeWorkspaceBroker::default());
        let request = request(&f);
        let shell = command("sleep 20");
        let (original, fresh) = broker
            .register_start(&request, Some(command_argv(&shell).unwrap()))
            .unwrap();
        assert!(fresh);
        original.fail_control_handoff.store(true, Ordering::SeqCst);
        let (entered, release) = boundary(&original.before_handoff_failure);
        let worker = launch(&f, &broker, &request, &original, shell);
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(original.launch.lock().unwrap().is_some());
        assert!(!original.handoff_failed.load(Ordering::SeqCst));
        let (shutdown_tx, shutdown_rx) = std::sync::mpsc::sync_channel(1);
        let stopping = Arc::clone(&broker);
        let shutdown = std::thread::spawn(move || {
            stopping.shutdown();
            shutdown_tx.send(()).unwrap();
        });
        let deadline = Instant::now() + Duration::from_secs(1);
        while !broker.closing.load(Ordering::SeqCst) {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert!(shutdown_rx
            .recv_timeout(Duration::from_millis(100))
            .is_err());
        assert_eq!(original.cleanup_workers_started.load(Ordering::SeqCst), 0);
        release.send(()).unwrap();
        assert!(worker
            .join()
            .unwrap()
            .unwrap_err()
            .contains("control handoff failed"));
        shutdown_rx.recv_timeout(Duration::from_secs(7)).unwrap();
        shutdown.join().unwrap();
        assert_eq!(original.cleanup_workers_started.load(Ordering::SeqCst), 1);
        assert!(original.launch.lock().unwrap().is_none());
        let recovered = await_settled(&f, &broker, &request);
        assert!(recovered.observation.ended_at_ms.is_some());
    }
}
