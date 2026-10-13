//! One actual worker per original native Send. The pending ledger retains its
//! spawn attempt, sealed launch, join and output; lost IPC replies cannot spawn
//! it again. No saved identity or renderer profile supplies qualified custody.
use super::*;
#[cfg(test)]
use codeswitch_orchestrator::ordinary_history::OrdinaryStartupOutput;
use codeswitch_orchestrator::{
    admission::conversation::{egress::NativeGuardedLaunch, RetainedConversationProfile},
    ordinary_history::{
        NativeOrdinaryOutputBatch, NativeOrdinaryOutputEvidenceProgress as Evidence,
        NativeOrdinarySendControl, OrdinarySendDisposition as SendPhase,
        OrdinaryStartupProgress as Startup,
    },
};
use std::{
    future::Future,
    pin::Pin,
    sync::mpsc,
    task::{Context, Poll, Waker},
    thread::JoinHandle,
};

#[path = "direct_chat_archive_profile_consent.rs"]
pub(in crate::direct_chat) mod profile_consent;

const OUTPUT_RESERVE: usize = 2 * 1024 * 1024;
const STARTUP_LIMIT: Duration = Duration::from_secs(120);
const EVIDENCE_LIMIT: Duration = Duration::from_secs(120);
/// Only the genuine native qualifier can supply both fields. There is no IPC
/// decoder, Clone, saved-profile constructor or accepting issuer in this module.
pub(in crate::direct_chat) struct PreparedLaunch {
    profile: RetainedConversationProfile,
    launch: NativeGuardedLaunch,
    bytes: usize,
}
impl PreparedLaunch {
    pub(in crate::direct_chat) fn new(
        profile: RetainedConversationProfile,
        launch: NativeGuardedLaunch,
    ) -> Result<Self> {
        let bytes = profile
            .retained_bytes()
            .map_err(|e| e.to_string())?
            .checked_add(launch.retained_bytes().map_err(|e| e.to_string())?)
            .filter(|n| *n <= MAX_BODY_BYTES - OUTPUT_RESERVE)
            .ok_or("Qualified startup exceeds its pending budget")?;
        Ok(Self {
            profile,
            launch,
            bytes,
        })
    }
    pub(in crate::direct_chat) fn retained_bytes(&self) -> usize {
        self.bytes
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Phase {
    SpawnAttempted,
    Original,
    Startup,
    ProfileAuthorization,
    UsageApproval,
    InputHeld,
    OutputHeld,
    RecoveryRequired,
}
pub(super) struct Worker {
    identity: RequestIdentity,
    control: NativeOrdinarySendControl,
    launch: Option<PreparedLaunch>,
    bytes: usize,
    phase: Phase,
    join: Option<Arc<OriginalWorkerJoin>>,
    observer: Option<tauri::async_runtime::JoinHandle<()>>,
    // Retain a failed runtime observer result; status must not destroy an
    // arbitrary panic payload while the pending ledger is locked.
    observer_failure: Option<tauri::Error>,
    joined: bool,
    profile_consent: Option<profile_consent::RetainedConsent>,
    // Reading native output consumes it. Retain the exact batch before any
    // parser/publication can fail; a later adapter must acknowledge this owner.
    #[cfg(test)]
    output: Option<OrdinaryStartupOutput>,
    retained_output: Option<NativeOrdinaryOutputBatch>,
}
struct OriginalWorkerJoin {
    key: PendingKey,
    control: NativeOrdinarySendControl,
    handle: Mutex<Option<JoinHandle<()>>>,
    native_joined: AtomicBool,
    native_succeeded: AtomicBool,
}
impl OriginalWorkerJoin {
    fn join_original(&self) {
        let original = {
            let mut handle = self.handle.lock().unwrap_or_else(|p| p.into_inner());
            handle.take()
        };
        let Some(original) = original else { return };
        let joined = original.join();
        self.native_succeeded
            .store(joined.is_ok(), Ordering::Release);
        self.native_joined.store(true, Ordering::Release);
        // Neither the pending ledger nor a native/source mutex spans the OS
        // join or destruction of its possible arbitrary panic payload.
        drop(joined);
    }
}
impl Worker {
    pub(super) fn retained_bytes(&self) -> usize {
        self.bytes
    }
    pub(super) fn matches_original(
        &self,
        key: PendingKey,
        control: &NativeOrdinarySendControl,
    ) -> bool {
        self.identity == *control.identity()
            && self.control.is_same_original(control)
            && self
                .join
                .as_ref()
                .is_none_or(|owner| owner.key == key && owner.control.is_same_original(control))
    }
    fn observe_join(&mut self, key: PendingKey) -> Result<()> {
        let Some(owner) = &self.join else {
            checked(self.observer.is_none() && !self.joined)?;
            return Ok(());
        };
        checked(owner.key == key && owner.control.is_same_original(&self.control))?;
        let Some(observer) = self.observer.as_mut() else {
            return Ok(());
        };
        let mut context = Context::from_waker(Waker::noop());
        if let Poll::Ready(result) = Pin::new(observer).poll(&mut context) {
            self.observer = None;
            match result {
                Ok(()) => {
                    self.joined = owner.native_joined.load(Ordering::Acquire)
                        && owner.native_succeeded.load(Ordering::Acquire);
                }
                Err(error) => self.observer_failure = Some(error),
            }
            if !self.joined {
                self.phase = Phase::RecoveryRequired;
            }
        }
        Ok(())
    }
}
struct Active(Arc<Lifecycle>);
impl Active {
    fn retain(lifecycle: &Arc<Lifecycle>) -> Self {
        lifecycle.active.fetch_add(1, Ordering::SeqCst);
        Self(Arc::clone(lifecycle))
    }
}
impl Drop for Active {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::SeqCst);
    }
}
impl PendingPublications {
    fn original_key(&self, input: &SendRequest) -> Result<Option<PendingKey>> {
        let mut found = None;
        for publication in self.originals.entries.values() {
            if let Publication::Send(owner) = publication {
                if owner.matches_input(input)? {
                    checked(found.replace(publication.key()).is_none())?;
                }
            }
        }
        Ok(found)
    }
    fn original_observation(&mut self, key: PendingKey) -> Result<Status> {
        let control = self.send_control(key)?;
        if let Some(worker) = self.workers.get_mut(&key) {
            checked(
                worker.identity == *control.identity() && worker.control.is_same_original(&control),
            )?;
            worker.observe_join(key)?;
        }
        let message = match self.workers.get(&key).map(|worker| worker.phase) {
            Some(Phase::ProfileAuthorization) => "Review the provider profile before starting this message.",
            Some(Phase::UsageApproval) => "The original startup is waiting for its exact usage approval.",
            Some(Phase::InputHeld) => "The original startup retains input while its qualified response consumer is unavailable.",
            Some(Phase::OutputHeld) => "The original provider output is retained pending authenticated publication.",
            Some(Phase::RecoveryRequired) => "The original startup requires recovery. No replacement attempt was made.",
            _ => "The original send is retained and preparing. Refresh this request for its saved status.",
        };
        wire::send_retained(
            control.identity(),
            match control.provider() {
                codeswitch_storage::ordinary_archive::ArchiveProvider::Codex => ChatProvider::Codex,
                codeswitch_storage::ordinary_archive::ArchiveProvider::Claude => {
                    ChatProvider::Claude
                }
            },
            message,
        )
    }
    fn retain_worker(&mut self, key: PendingKey, launch: Option<PreparedLaunch>) -> Result<()> {
        self.activity.before_existing()?;
        checked(!self.workers.contains_key(&key))?;
        let control = self.send_control(key)?;
        let bytes = launch
            .as_ref()
            .map_or(0, PreparedLaunch::retained_bytes)
            .checked_add(OUTPUT_RESERVE)
            .ok_or(INVALID)?;
        let next = self
            .originals
            .retained_bytes
            .checked_add(bytes)
            .filter(|n| *n <= MAX_BODY_BYTES)
            .ok_or("Original worker exceeds its pending budget")?;
        self.workers.insert(
            key,
            Worker {
                identity: control.identity().clone(),
                control,
                launch,
                bytes,
                phase: Phase::SpawnAttempted,
                join: None,
                observer: None,
                observer_failure: None,
                joined: false,
                profile_consent: None,
                #[cfg(test)]
                output: None,
                retained_output: None,
            },
        );
        self.originals.retained_bytes = next;
        Ok(())
    }
    fn set_worker_phase(&mut self, key: PendingKey, phase: Phase) -> Result<()> {
        self.workers.get_mut(&key).ok_or(INVALID)?.phase = phase;
        Ok(())
    }
    fn retain_worker_startup(&mut self, key: PendingKey) -> Result<()> {
        let launch = self
            .workers
            .get_mut(&key)
            .ok_or(INVALID)?
            .launch
            .take()
            .ok_or("Original qualified launch is unavailable")?;
        let bytes = launch.bytes;
        // Conversion must succeed before releasing the conservative old budget.
        // A failed conversion is spent; the worker and native Send stay retained.
        self.retain_guarded_send_startup(key, launch.profile, launch.launch)?;
        let worker = self.workers.get_mut(&key).ok_or(INVALID)?;
        worker.bytes = worker.bytes.checked_sub(bytes).ok_or(INVALID)?;
        self.originals.retained_bytes = self
            .originals
            .retained_bytes
            .checked_sub(bytes)
            .ok_or(INVALID)?;
        worker.phase = Phase::Startup;
        Ok(())
    }
    fn hold_worker_output_batch(
        &mut self,
        key: PendingKey,
        output: NativeOrdinaryOutputBatch,
    ) -> Result<()> {
        let worker = self.workers.get_mut(&key).ok_or(INVALID)?;
        checked(worker.retained_output.is_none() && output.original() == &worker.identity)?;
        let bytes = output.retained_bytes();
        // The native Send already retains the same sealed allocation before
        // this outward acknowledgment. A size refusal never discards that read.
        worker.retained_output = Some(output);
        worker.phase = Phase::OutputHeld;
        checked(bytes <= OUTPUT_RESERVE)
    }
    #[cfg(test)]
    fn hold_worker_output(&mut self, key: PendingKey, output: OrdinaryStartupOutput) -> Result<()> {
        let worker = self.workers.get_mut(&key).ok_or(INVALID)?;
        checked(worker.output.is_none())?;
        let bytes = output
            .chunks
            .iter()
            .try_fold(0usize, |n, chunk| n.checked_add(chunk.bytes.len()))
            .unwrap_or(usize::MAX);
        // Keep even an unexpected over-budget batch. Refuse all further polls;
        // never discard native observations or reinterpret missing exit status.
        worker.output = Some(output);
        worker.phase = Phase::OutputHeld;
        checked(bytes <= OUTPUT_RESERVE)
    }
}
impl ChatService {
    /// Native producer join. The same prepared handle owns its two sealed values;
    /// no normal renderer preparation can mint them or substitute another launch.
    pub(in crate::direct_chat) fn prepare_qualified_archive_message(
        &self,
        intents: &Mutex<preparation::PreparedIntents>,
        request: preparation::PrepareRequest,
        profile: RetainedConversationProfile,
        launch: NativeGuardedLaunch,
    ) -> Result<preparation::PreparedMessage> {
        self.require_archive_current()?;
        let launch = PreparedLaunch::new(profile, launch)?;
        let b = &self.backend;
        let backend = Backend {
            service: Arc::clone(&b.service),
            session: Arc::clone(&b.session),
            blobs: Arc::clone(&b.blobs),
            workspace_root: b.workspace_root.clone(),
            _application_lock: b._application_lock.try_clone().map_err(|e| e.to_string())?,
        };
        intents
            .lock()
            .map_err(|_| "Original preparation is unavailable")?
            .prepare_archive_qualified(backend, Arc::clone(&self.lifecycle), request, launch)
    }
    /// Actual archive Submit consumer. Recovery first checks the original live
    /// ledger, then protected history; neither path can spawn a replacement.
    pub(in crate::direct_chat) fn submit_archive_message(
        self: &Arc<Self>,
        intents: &Mutex<preparation::PreparedIntents>,
        request: &preparation::SubmitRequest,
    ) -> Result<Status> {
        self.require_archive_current()?;
        {
            let mut pending = self
                .pending_publications
                .lock()
                .map_err(|_| "Original sends are unavailable")?;
            if let Some(key) = pending.original_key(&request.input)? {
                return pending.original_observation(key);
            }
        }
        let consumed = {
            let mut intents = intents
                .lock()
                .map_err(|_| "Original preparation is unavailable")?;
            if intents.has_archive_launch(&request.intent_id) {
                intents.consume_archive(&self.backend, request)?
            } else {
                None
            }
        };
        let Some(mut consumed) = consumed else {
            return preparation::archive::recover_original(&self.backend, request);
        };
        let launch = consumed.take_launch()?;
        let key = self.retain_archive_send(consumed)?;
        self.start_archive_worker(key, Some(launch))?;
        self.pending_publications
            .lock()
            .map_err(|_| "Original send acknowledgment is unavailable")?
            .original_observation(key)
    }
    fn start_archive_worker(
        self: &Arc<Self>,
        key: PendingKey,
        launch: Option<PreparedLaunch>,
    ) -> Result<()> {
        self.require_archive_current()?;
        let mut pending = self
            .pending_publications
            .lock()
            .map_err(|_| "Original sends are unavailable")?;
        pending.retain_worker(key, launch)?;
        let control = pending.workers.get(&key).ok_or(INVALID)?.control.clone();
        let chat = Arc::clone(self);
        let active = Active::retain(&self.lifecycle);
        // Retain both actual handles before releasing the original thread.
        // The observer joins independently of pending/source/ledger locks.
        let (release, wait) = mpsc::channel();
        #[cfg(test)]
        let cleanup = tests::take_cleanup();
        match std::thread::Builder::new()
            .name("archive-original-startup".into())
            .spawn(move || {
                let _active = active;
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    wait.recv()
                        .map_err(|_| "Original startup was not released")?;
                    #[cfg(test)]
                    tests::install_cleanup(cleanup);
                    chat.run_archive_worker(key, &control)
                }));
                if !matches!(result, Ok(Ok(()))) {
                    control.request_stop();
                    if let Ok(mut pending) = chat.pending_publications.lock() {
                        let _ = pending.stop_send_startup(key);
                        pending.fail_profile_consent(key);
                        let _ = pending.set_worker_phase(key, Phase::RecoveryRequired);
                    }
                }
            }) {
            Ok(handle) => {
                let worker = pending.workers.get_mut(&key).ok_or(INVALID)?;
                let original = Arc::new(OriginalWorkerJoin {
                    key,
                    control: worker.control.clone(),
                    handle: Mutex::new(Some(handle)),
                    native_joined: AtomicBool::new(false),
                    native_succeeded: AtomicBool::new(false),
                });
                worker.join = Some(Arc::clone(&original));
                worker.observer = Some(tauri::async_runtime::spawn_blocking(move || {
                    original.join_original();
                }));
                drop(pending);
                release
                    .send(())
                    .map_err(|_| "Original startup release is unresolved.".into())
            }
            Err(_) => {
                pending.set_worker_phase(key, Phase::RecoveryRequired)?;
                Err("Original startup worker could not start; its send remains retained.".into())
            }
        }
    }
    fn run_archive_worker(
        self: &Arc<Self>,
        key: PendingKey,
        control: &NativeOrdinarySendControl,
    ) -> Result<()> {
        let started = Instant::now();
        for expected in [
            SendPhase::OriginRetained,
            SendPhase::WriterHeld,
            SendPhase::RunHeld,
            SendPhase::FreshRetained,
        ] {
            self.worker_positive(control, started)?;
            let mut pending = self.pending_publications.lock().map_err(|_| INVALID)?;
            pending.set_worker_phase(key, Phase::Original)?;
            checked(pending.advance_send(key)? == expected)?;
        }
        self.attach_archive_send(key)?;
        self.worker_positive(control, started)?;
        self.pending_publications
            .lock()
            .map_err(|_| INVALID)?
            .retain_worker_startup(key)?;
        loop {
            self.worker_positive(control, started)?;
            let progress = self
                .pending_publications
                .lock()
                .map_err(|_| INVALID)?
                .advance_send_startup(key)?;
            match progress {
                Startup::Prepared | Startup::Metadata | Startup::NewSession => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Startup::ProfileAuthorizationRequired => {
                    let mut pending = self.pending_publications.lock().map_err(|_| INVALID)?;
                    pending.advance_profile_consent(key)?;
                    drop(pending);
                    std::thread::sleep(Duration::from_millis(10));
                }
                Startup::ReadyForAdmission => break,
                _ => return Err("Original startup needs recovery before admission".into()),
            }
        }
        self.worker_positive(control, started)?;
        let progress = self
            .pending_publications
            .lock()
            .map_err(|_| INVALID)?
            .admit_send_startup(key)?;
        match progress {
            Startup::UsageApprovalRequired => self
                .pending_publications
                .lock()
                .map_err(|_| INVALID)?
                .set_worker_phase(key, Phase::UsageApproval)?,
            Startup::InputHeld => self
                .pending_publications
                .lock()
                .map_err(|_| INVALID)?
                .set_worker_phase(key, Phase::InputHeld)?,
            _ => return Err("Original startup admission is unresolved".into()),
        }
        // The real response activation/protocol consumer must be joined before
        // this worker may write user input. Native negative control remains
        // serviced while it is held; no bare UI approval advances this stage.
        while !control.requested() && !self.lifecycle.closing.load(Ordering::Acquire) {
            if started.elapsed() >= STARTUP_LIMIT {
                control.request_stop();
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        {
            let mut pending = self.pending_publications.lock().map_err(|_| INVALID)?;
            pending.stop_send_startup(key)?;
            if progress == Startup::InputHeld {
                if let Some(output) = pending.capture_send_startup_output(key)? {
                    pending.hold_worker_output_batch(key, output)?;
                } else {
                    pending.set_worker_phase(key, Phase::RecoveryRequired)?;
                    return Ok(());
                }
            } else {
                pending.set_worker_phase(key, Phase::RecoveryRequired)?;
                return Ok(());
            }
        }
        // This is original metadata settlement after negative Stop, not a new
        // positive dispatch. Each bounded proof step releases the pending ledger.
        // The genuine consumed batch and its one receipt request remain in Send
        // on interruption, error, or lost outward acknowledgment.
        let evidence_started = Instant::now();
        loop {
            if self.lifecycle.closing.load(Ordering::Acquire)
                || evidence_started.elapsed() >= EVIDENCE_LIMIT
            {
                return Err("Original output remains retained for evidence recovery".into());
            }
            let mut pending = self.pending_publications.lock().map_err(|_| INVALID)?;
            match pending.advance_send_output_evidence(key)? {
                Evidence::Inspecting => {}
                Evidence::Prepared => {
                    pending.publish_send_output_evidence(key)?;
                    break;
                }
                Evidence::Published => break,
            }
            drop(pending);
            std::thread::yield_now();
        }
        loop {
            if self.lifecycle.closing.load(Ordering::Acquire)
                || evidence_started.elapsed() >= EVIDENCE_LIMIT
            {
                return Err("Original parsed output remains retained for recovery".into());
            }
            // Same lock order as existing callback publication: runtime then
            // pending. Each bounded source/child step releases both locks.
            let progress = {
                let mut runtime = self.archive_runtime.lock().map_err(|_| INVALID)?;
                let mut pending = self.pending_publications.lock().map_err(|_| INVALID)?;
                runtime
                    .as_mut()
                    .ok_or(INVALID)?
                    .output(self, &mut pending, key)?
            };
            if progress == output::Progress::Held {
                return Ok(());
            }
            std::thread::yield_now();
        }
    }
    fn worker_positive(&self, control: &NativeOrdinarySendControl, started: Instant) -> Result<()> {
        if control.requested() || started.elapsed() >= STARTUP_LIMIT {
            return Err("Original startup was stopped or reached its deadline".into());
        }
        self.require_archive_current()
    }
}

#[cfg(test)]
#[path = "direct_chat_archive_worker_tests.rs"]
mod tests;
