//! Original saved-review callbacks and immutable read caches. No Apply authority.
use super::{bounded, core, CandidateBroker, DesktopState, Held, InspectionPermit, ReadPermit};
use codeswitch_orchestrator::integration_candidate::*;
use codeswitch_workspace::{ApplicationRecovery, VolumeCancellation, VolumeOperationOptions};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::State;
use uuid::Uuid;
#[path = "integration_application_reviews_types.rs"]
mod types;
pub(crate) use types::*;
#[path = "integration_application_runs.rs"]
mod runs;
pub(crate) use runs::*;
#[path = "integration_candidate_reads.rs"]
pub(crate) mod tracked_reads;
const FAILED: &str = "The original saved review or its authenticated source is unavailable. Recover its exact receipt; no application was performed.";
const BUSY: &str = "Another original review or read is still retained. Finish it or request Stop.";
const SMALL: usize = 64 * 1024;
const PAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_SAFE: u64 = (1u64 << 53) - 1;
const PREPARE_BUDGET: Duration = Duration::from_secs(300);
const READ_BUDGET: Duration = Duration::from_secs(30);

enum Control {
    Retry,
    Stop,
}
struct Completion {
    receipt: Option<ApplicationReviewReceipt>,
    error: bool,
}
impl Completion {
    fn failed(error: bool) -> Self {
        Self {
            receipt: None,
            error,
        }
    }
}
struct Entry {
    view: ReviewOperationView,
    stop: VolumeCancellation,
    requested: Arc<AtomicBool>,
    sender: SyncSender<Control>,
    resume: OperationPhase,
    created: Instant,
}
struct ReadEntry {
    run_pins: Option<runs::RunPins>,
    view: ReviewReadView,
    manifest: Option<String>,
    stop: VolumeCancellation,
    requested: Arc<AtomicBool>,
    created: Instant,
}
struct CachedReader {
    data: SavedApplicationReview,
    request: ApplicationReviewRequest,
    manifest: String,
    classification: Option<(ClassificationSummary, ApplicationRecovery)>,
}
#[cfg(test)]
type ReviewHook = Arc<dyn Fn(&str) + Send + Sync>;
#[derive(Default)]
pub(super) struct ReviewBroker {
    entries: Mutex<BTreeMap<Uuid, Entry>>,
    reads: Mutex<BTreeMap<Uuid, ReadEntry>>,
    reader: Mutex<Option<CachedReader>>,
    run_cache: Mutex<runs::RunCache>,
    history: Mutex<BTreeMap<Uuid, ApplicationReviewHistoryCursor>>,
    history_stop: Mutex<Option<VolumeCancellation>>,
    shutting_down: AtomicBool,
    #[cfg(test)]
    hook: Mutex<Option<ReviewHook>>,
}
/// This timer begins before scheduling. Core receives only remaining duration and
/// the same token, so neither callback queueing nor retry rearms the operation.
struct Deadline {
    end: Instant,
    stop: VolumeCancellation,
    requested: Arc<AtomicBool>,
    _timer: codeswitch_workspace::ReviewDeadline,
}
impl Deadline {
    fn new(stop: VolumeCancellation, duration: Duration) -> Result<Self, String> {
        let end = Instant::now().checked_add(duration).ok_or(FAILED)?;
        Self::at(stop, end, Arc::new(AtomicBool::new(false)))
    }
    fn at(
        stop: VolumeCancellation,
        end: Instant,
        requested: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        let timer = codeswitch_workspace::ReviewDeadline::new(
            end,
            stop.clone(),
            Some(Arc::clone(&requested)),
        )
        .map_err(|_| FAILED)?;
        Ok(Self {
            end,
            stop,
            requested,
            _timer: timer,
        })
    }
    fn remaining(&self) -> Duration {
        let remaining = self.end.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            self.requested.store(true, Ordering::Release);
            self.stop.cancel();
        }
        remaining
    }
    fn options(&self) -> VolumeOperationOptions {
        // An exact committed ACK is allowed even after Stop. A positive tiny
        // duration lets core perform its ACK-first check; cancelled token still
        // prevents fresh sampling, blob puts or other new work.
        VolumeOperationOptions {
            timeout: self.remaining().max(Duration::from_nanos(1)),
            cancellation: self.stop.clone(),
            ..VolumeOperationOptions::default()
        }
    }
}
fn valid_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(super) fn request_ok(r: &ApplicationReviewRequest) -> Result<(), String> {
    if r.command_id.is_nil()
        || r.project_id.is_nil()
        || r.candidate_id.is_nil()
        || r.expected_revision != 1
        || !valid_hash(&r.expected_merge_digest)
    {
        return Err(FAILED.into());
    }
    bounded(r)
}
fn output_bound(value: &impl Serialize, max: usize) -> Result<(), String> {
    struct Count {
        total: usize,
        max: usize,
    }
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() > self.max.saturating_sub(self.total) {
                return Err(std::io::Error::other("review response bound"));
            }
            self.total += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Count { total: 0, max }, value).map_err(|_| FAILED.into())
}
fn receipt_ok(
    r: &ApplicationReviewReceipt,
    request: &ApplicationReviewRequest,
) -> Result<(), String> {
    if r.request != *request || r.application_available {
        return Err(FAILED.into());
    }
    // Existing wire uses JSON numbers for event counters. Fail closed instead of
    // silently rounding a theoretically oversized durable sequence in JS.
    output_bound(r, SMALL)?;
    let value = serde_json::to_value(r).map_err(|_| FAILED)?;
    fn safe(value: &serde_json::Value) -> bool {
        match value {
            serde_json::Value::Number(n) => n.as_u64().is_some_and(|n| n <= MAX_SAFE),
            serde_json::Value::Array(a) => a.iter().all(safe),
            serde_json::Value::Object(o) => o.values().all(safe),
            _ => true,
        }
    }
    if !safe(&value) {
        return Err(FAILED.into());
    }
    output_bound(r, SMALL)
}
fn page_range(after: usize, total: usize) -> Result<std::ops::Range<usize>, String> {
    if total > 100_000 || after > total || !after.is_multiple_of(128) {
        return Err(FAILED.into());
    }
    Ok(after..after.saturating_add(128).min(total))
}
impl ReviewBroker {
    #[cfg(test)]
    fn at(&self, point: &str) {
        let hook = self.hook.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook(point);
        }
    }
    #[cfg(not(test))]
    fn at(&self, _: &str) {}
    pub(super) fn view(
        &self,
        request: &ApplicationReviewRequest,
    ) -> Result<Option<ReviewOperationView>, String> {
        request_ok(request)?;
        let mut entries = self.entries.lock().map_err(|_| FAILED)?;
        let Some(entry) = entries.get_mut(&request.command_id) else {
            return Ok(None);
        };
        if entry.view.request != *request {
            return Err(FAILED.into());
        }
        if entry.requested.load(Ordering::Acquire) && !entry.view.stop_requested {
            entry.view.stop_requested = true;
            entry.view.retry_available = false;
            entry.view.revision = entry.view.revision.checked_add(1).ok_or(FAILED)?;
        }
        Ok(Some(entry.view.clone()))
    }
    fn update(
        &self,
        id: Uuid,
        work: impl FnOnce(&mut Entry),
    ) -> Result<ReviewOperationView, String> {
        let mut entries = self.entries.lock().map_err(|_| FAILED)?;
        let e = entries.get_mut(&id).ok_or(FAILED)?;
        work(e);
        e.view.stop_requested |= e.requested.load(Ordering::Acquire);
        e.view.retry_available = e.view.owner_retained
            && !e.view.in_flight
            && !e.view.stop_requested
            && e.view.phase == OperationPhase::PersistencePending;
        e.view.revision = e.view.revision.checked_add(1).ok_or(FAILED)?;
        Ok(e.view.clone())
    }
    fn finish(
        &self,
        request: &ApplicationReviewRequest,
        receipt: Option<ApplicationReviewReceipt>,
        error: bool,
    ) {
        let invalid_receipt = receipt
            .as_ref()
            .is_some_and(|r| receipt_ok(r, request).is_err());
        let error = error || invalid_receipt;
        let receipt = receipt.filter(|r| receipt_ok(r, request).is_ok());
        let _ = self.update(request.command_id, |e| {
            if let Some(receipt) = receipt {
                e.view.receipt = Some(receipt);
            }
            e.view.phase = if e
                .view
                .receipt
                .as_ref()
                .is_some_and(|r| r.phase == ApplicationReviewPhase::Ready)
            {
                OperationPhase::Ready
            } else if e.requested.load(Ordering::Acquire) {
                OperationPhase::Stopped
            } else if error {
                OperationPhase::Failed
            } else {
                OperationPhase::HistoryOnly
            };
            e.view.in_flight = false;
            e.view.owner_retained = false;
            e.view.error_code = error.then_some(ErrorCode::Unavailable);
        });
    }
    fn stopped_receipt(&self, held: &Held, request: &ApplicationReviewRequest) -> Completion {
        let receipt = held
            .service
            .integration_candidates()
            .application_review_receipt(&held.session, request)
            .ok()
            .flatten();
        Completion {
            receipt,
            error: false,
        }
    }
    fn pause(
        &self,
        request: &ApplicationReviewRequest,
        receiver: &Receiver<Control>,
        deadline: &Deadline,
        resume: OperationPhase,
    ) -> bool {
        if deadline.stop.is_cancelled() || deadline.remaining().is_zero() {
            return false;
        }
        if self
            .update(request.command_id, |e| {
                e.resume = resume;
                e.view.phase = OperationPhase::PersistencePending;
                e.view.in_flight = false;
                e.view.error_code = Some(ErrorCode::PersistenceUncertain);
            })
            .is_err()
        {
            return false;
        }
        self.at("persistencePending");
        let message = loop {
            if deadline.stop.is_cancelled() || deadline.remaining().is_zero() {
                break Ok(Control::Stop);
            }
            match receiver.recv_timeout(deadline.remaining().min(Duration::from_millis(100))) {
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                result => break result,
            }
        };
        match message {
            Ok(Control::Retry) if !deadline.stop.is_cancelled() => true,
            _ => {
                deadline.requested.store(true, Ordering::Release);
                deadline.stop.cancel();
                false
            }
        }
    }
    fn execute(
        &self,
        held: &Held,
        request: &ApplicationReviewRequest,
        receiver: Receiver<Control>,
        deadline: &Deadline,
    ) -> Completion {
        let service = held.service.integration_candidates();
        let mut inputs = loop {
            self.at("beforeInputs");
            match service.review_inputs(&held.session, request, &held.blobs, &deadline.options()) {
                Ok(ApplicationReviewStart::Existing(receipt)) => {
                    return Completion {
                        receipt: Some(*receipt),
                        error: false,
                    };
                }
                Ok(ApplicationReviewStart::Inputs(inputs)) => break inputs,
                Err(codeswitch_orchestrator::Error::Persistence(_)) => {
                    if !self.pause(request, &receiver, deadline, OperationPhase::Preparing) {
                        return self.stopped_receipt(held, request);
                    }
                }
                Err(_) => {
                    return Completion::failed(!deadline.requested.load(Ordering::Acquire));
                }
            }
        };
        self.at("inputsRetained");
        loop {
            match inputs.prepare_review_user() {
                Ok(ApplicationReviewPreparation::Existing(receipt)) => {
                    return Completion {
                        receipt: Some(*receipt),
                        error: false,
                    };
                }
                Ok(ApplicationReviewPreparation::Prepared(mut original)) => {
                    self.at("sampleRetained");
                    loop {
                        match original.advance(&held.blobs) {
                            Ok(receipt) => {
                                if receipt_ok(&receipt, request).is_err() {
                                    return Completion::failed(true);
                                }
                                if receipt.phase == ApplicationReviewPhase::Ready {
                                    return Completion {
                                        receipt: Some(receipt),
                                        error: false,
                                    };
                                }
                                if self
                                    .update(request.command_id, |e| {
                                        e.view.phase = OperationPhase::Saving;
                                        e.view.receipt = Some(receipt);
                                        e.view.error_code = None;
                                    })
                                    .is_err()
                                {
                                    return self.stopped_receipt(held, request);
                                }
                                self.at("advanced");
                            }
                            Err(codeswitch_orchestrator::Error::Persistence(_)) => {
                                if !self.pause(request, &receiver, deadline, OperationPhase::Saving)
                                {
                                    return self.stopped_receipt(held, request);
                                }
                            }
                            Err(_) => {
                                return Completion::failed(
                                    !deadline.requested.load(Ordering::Acquire),
                                );
                            }
                        }
                    }
                }
                Err(codeswitch_orchestrator::Error::Persistence(_)) => {
                    if !self.pause(request, &receiver, deadline, OperationPhase::Preparing) {
                        return self.stopped_receipt(held, request);
                    }
                }
                Err(_) => {
                    return Completion::failed(!deadline.requested.load(Ordering::Acquire));
                }
            }
        }
    }
    fn control(
        &self,
        request: &ApplicationReviewRequest,
        stop: bool,
    ) -> Result<ReviewOperationView, String> {
        request_ok(request)?;
        let mut entries = if stop {
            self.entries.try_lock().map_err(|_| FAILED)?
        } else {
            self.entries.lock().map_err(|_| FAILED)?
        };
        let e = entries.get_mut(&request.command_id).ok_or(FAILED)?;
        if e.view.request != *request {
            return Err(FAILED.into());
        }
        if stop {
            let changed = !e.view.stop_requested;
            e.requested.store(true, Ordering::Release);
            e.stop.cancel();
            e.view.stop_requested = true;
            e.view.retry_available = false;
            let _ = e.sender.try_send(Control::Stop);
            if !changed {
                return Ok(e.view.clone());
            }
        } else {
            if !e.view.retry_available
                || e.stop.is_cancelled()
                || !e.view.owner_retained
                || e.view.in_flight
            {
                return Err(FAILED.into());
            }
            e.sender.try_send(Control::Retry).map_err(|_| BUSY)?;
            e.view.phase = e.resume;
            e.view.in_flight = true;
            e.view.retry_available = false;
            e.view.error_code = None;
        }
        e.view.revision = e.view.revision.checked_add(1).ok_or(FAILED)?;
        Ok(e.view.clone())
    }
    fn register_history(&self, stop: VolumeCancellation) -> Result<(), String> {
        self.at("historyBeforeRegistration");
        let mut registered = self.history_stop.lock().map_err(|_| FAILED)?;
        // Shutdown publishes the flag before acquiring this mutex. Registration
        // therefore either rejects or exposes the exact token to shutdown.
        if self.shutting_down.load(Ordering::Acquire) {
            stop.cancel();
            return Err(BUSY.into());
        }
        *registered = Some(stop);
        Ok(())
    }
    pub(super) fn shutdown(&self) {
        self.shutting_down.store(true, Ordering::Release);
        if let Ok(entries) = self.entries.lock() {
            for e in entries.values() {
                e.requested.store(true, Ordering::Release);
                e.stop.cancel();
                let _ = e.sender.try_send(Control::Stop);
            }
        }
        if let Ok(stop) = self.history_stop.lock() {
            if let Some(stop) = &*stop {
                stop.cancel();
            }
        }
        if let Ok(reads) = self.reads.lock() {
            for r in reads.values() {
                r.requested.store(true, Ordering::Release);
                r.stop.cancel();
            }
        }
    }
}
#[cfg(test)]
fn start(
    parent: &Arc<CandidateBroker>,
    runtime: Arc<Mutex<super::DesktopRuntime>>,
    request: ApplicationReviewRequest,
) -> Result<ReviewOperationView, String> {
    start_inner(parent, request, None, move || Held::capture(&runtime))
}
pub(super) fn start_retained(
    parent: &Arc<CandidateBroker>,
    held: Held,
    request: ApplicationReviewRequest,
    task: Arc<crate::native_activity::candidate_task::Task>,
) -> Result<ReviewOperationView, String> {
    start_inner(parent, request, Some(task), move || Ok(held))
}
fn start_inner(
    parent: &Arc<CandidateBroker>,
    request: ApplicationReviewRequest,
    task: Option<Arc<crate::native_activity::candidate_task::Task>>,
    held: impl FnOnce() -> Result<Held, String> + Send + 'static,
) -> Result<ReviewOperationView, String> {
    request_ok(&request)?;
    let broker = Arc::clone(&parent.reviews);
    if let Some(view) = broker.view(&request)? {
        return Ok(view);
    }
    let read = ReadPermit::acquire(Arc::clone(&parent.read_busy))?;
    let stop = task
        .as_ref()
        .map_or_else(VolumeCancellation::default, |task| task.stop.clone());
    let permit = InspectionPermit::acquire(parent, &stop)?;
    let fixed_end = Instant::now().checked_add(PREPARE_BUDGET).ok_or(FAILED)?;
    let requested = Arc::new(AtomicBool::new(false));
    let (sender, receiver) = mpsc::sync_channel(1);
    {
        let mut entries = broker.entries.lock().map_err(|_| FAILED)?;
        if broker.shutting_down.load(Ordering::Acquire) {
            return Err(BUSY.into());
        }
        if entries.len() >= 64 {
            let oldest = entries
                .iter()
                .filter(|(_, e)| !e.view.owner_retained)
                .min_by_key(|(_, e)| e.created)
                .map(|(id, _)| *id)
                .ok_or(BUSY)?;
            entries.remove(&oldest);
        }
        entries.insert(
            request.command_id,
            Entry {
                view: ReviewOperationView {
                    request: request.clone(),
                    revision: 1,
                    phase: OperationPhase::Preparing,
                    in_flight: true,
                    owner_retained: true,
                    stop_requested: false,
                    retry_available: false,
                    receipt: None,
                    error_code: None,
                    application_available: false,
                },
                stop: stop.clone(),
                requested: Arc::clone(&requested),
                sender,
                resume: OperationPhase::Preparing,
                created: Instant::now(),
            },
        );
    }
    // No active full reader can be displaced: the original read reservation and
    // candidate inspection permit have both been acquired before this point.
    let reset = (|| {
        broker.reader.lock().map_err(|_| FAILED)?.take();
        parent.inspection.lock().map_err(|_| FAILED)?.take();
        parent.destination.lock().map_err(|_| FAILED)?.take();
        Ok::<(), &str>(())
    })();
    if reset.is_err() {
        broker.finish(&request, None, true);
        return Err(FAILED.into());
    }
    drop(read);
    let original = Arc::clone(&broker);
    let thread_request = request.clone();
    let work = move || {
        let held_permit = permit;
        let outcome = (|| {
            let deadline = Deadline::at(stop, fixed_end, requested)?;
            let held = held()?;
            let done = original.execute(&held, &thread_request, receiver, &deadline);
            let completion = done
                .receipt
                .as_ref()
                .filter(|receipt| receipt.phase == ApplicationReviewPhase::Ready && !done.error)
                .map(|receipt| super::custody::completed_review(&thread_request, receipt))
                .transpose()?;
            Ok::<_, String>((done, completion))
        })();
        drop(held_permit);
        match outcome {
            Ok((done, completion)) => {
                original.finish(&thread_request, done.receipt, done.error);
                Ok(completion)
            }
            Err(error) => {
                original.finish(&thread_request, None, true);
                Err(error)
            }
        }
    };
    let spawned = match task {
        Some(task) => task.spawn(work),
        None => {
            #[cfg(test)]
            {
                std::thread::Builder::new()
                    .name("saved-review-legacy-fixture".into())
                    .spawn(move || {
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
                    })
                    .map(|_| ())
                    .map_err(|_| FAILED.to_string())
            }
            #[cfg(not(test))]
            {
                let _ = work;
                Err(FAILED.to_string())
            }
        }
    };
    if spawned.is_err() {
        broker.finish(&request, None, true);
    }
    broker.view(&request)?.ok_or_else(|| FAILED.into())
}

#[tauri::command]
pub(crate) fn prepare_application_review(
    state: State<'_, DesktopState>,
    request: ApplicationReviewRequest,
) -> Result<ReviewOperationView, String> {
    super::custody::review(&state.native_activity, &state.candidates, request, || {
        state.startup.runtime()
    })
}
#[tauri::command]
pub(crate) fn get_application_review_status(
    state: State<'_, DesktopState>,
    request: ApplicationReviewRequest,
) -> Result<Option<ReviewOperationView>, String> {
    crate::native_activity::candidate_task::refresh(
        &state.native_activity,
        &super::custody::Request::Review(request.clone()),
    )?;
    state.candidates.reviews.view(&request)
}
#[tauri::command]
pub(crate) fn retry_application_review(
    state: State<'_, DesktopState>,
    request: ApplicationReviewRequest,
) -> Result<ReviewOperationView, String> {
    state.candidates.reviews.control(&request, false)
}
#[tauri::command]
pub(crate) fn stop_application_review(
    state: State<'_, DesktopState>,
    request: ApplicationReviewRequest,
) -> Result<ReviewOperationView, String> {
    crate::native_activity::candidate_task::cancel(
        &state.native_activity,
        &super::custody::Request::Review(request.clone()),
    )?;
    state.candidates.reviews.control(&request, true)
}
#[tauri::command]
pub(crate) async fn get_application_review_lookup(
    state: State<'_, DesktopState>,
    request: ApplicationReviewRequest,
) -> Result<ReviewLookup, String> {
    super::run(state, move |held, parent| {
        request_ok(&request)?;
        let operation = parent.reviews.view(&request)?;
        let receipt = core(
            held.service
                .integration_candidates()
                .application_review_receipt(&held.session, &request),
        )?;
        if let Some(r) = &receipt {
            receipt_ok(r, &request)?;
        }
        let attempt = operation.as_ref().map_or("unseen", |v| {
            if v.owner_retained {
                "inFlight"
            } else {
                "terminal"
            }
        });
        Ok(ReviewLookup {
            request,
            attempt,
            operation,
            receipt,
        })
    })
    .await
}

struct ReadWork {
    run_pins: Option<runs::RunPins>,
    request: ReviewReadRequest,
    kind: ReadKind,
    manifest: Option<String>,
    deadline: Deadline,
    _read: ReadPermit,
    _inspection: Option<InspectionPermit>,
}
impl ReviewBroker {
    fn read_view(&self, request: &ReviewReadRequest) -> Result<Option<ReviewReadView>, String> {
        request_ok(&request.request)?;
        if request.read_id.is_nil() {
            return Err(FAILED.into());
        }
        let mut reads = self.reads.lock().map_err(|_| FAILED)?;
        let Some(r) = reads.get_mut(&request.read_id) else {
            return Ok(None);
        };
        if r.view.request != request.request {
            return Err(FAILED.into());
        }
        if r.requested.load(Ordering::Acquire) && !r.view.stop_requested {
            r.view.stop_requested = true;
            r.view.revision = r.view.revision.checked_add(1).ok_or(FAILED)?;
        }
        Ok(Some(r.view.clone()))
    }
    fn has_read(&self, request: &ReviewReadRequest) -> Result<bool, String> {
        request_ok(&request.request)?;
        let reads = self.reads.lock().map_err(|_| FAILED)?;
        match reads.get(&request.read_id) {
            None => Ok(false),
            Some(read) if read.view.request == request.request => Ok(true),
            Some(_) => Err(FAILED.into()),
        }
    }
    #[cfg(test)]
    fn stop_read(&self, request: &ReviewReadRequest) -> Result<ReviewReadView, String> {
        self.request_read_stop(request)?;
        self.read_view(request)?.ok_or_else(|| FAILED.into())
    }
    // Negative-only control: never clone a content response outside its gate.
    fn request_read_stop(&self, request: &ReviewReadRequest) -> Result<(), String> {
        request_ok(&request.request)?;
        let mut reads = self.reads.try_lock().map_err(|_| FAILED)?;
        let r = reads.get_mut(&request.read_id).ok_or(FAILED)?;
        if r.view.request != request.request {
            return Err(FAILED.into());
        }
        let changed = !r.view.stop_requested;
        r.requested.store(true, Ordering::Release);
        r.stop.cancel();
        r.view.stop_requested = true;
        if changed {
            r.view.revision = r.view.revision.checked_add(1).ok_or(FAILED)?;
        }
        Ok(())
    }
    fn finish_read(
        &self,
        request: &ReviewReadRequest,
        result: Result<ReviewReadResult, String>,
    ) -> Result<ReviewReadView, String> {
        let result = result.and_then(|result| {
            output_bound(&result, SMALL)?;
            Ok(result)
        });
        let mut reads = self.reads.lock().map_err(|_| FAILED)?;
        let r = reads.get_mut(&request.read_id).ok_or(FAILED)?;
        if r.view.request != request.request {
            return Err(FAILED.into());
        }
        match result {
            Ok(result) => {
                r.view.result = Some(result);
                r.view.phase = ReadPhase::Complete;
            }
            Err(_) => {
                r.view.phase = if r.requested.load(Ordering::Acquire) {
                    ReadPhase::Stopped
                } else {
                    ReadPhase::Failed
                };
                r.view.error_code = Some(ErrorCode::Unavailable);
            }
        }
        r.view.in_flight = false;
        r.view.stop_requested |= r.requested.load(Ordering::Acquire);
        r.view.revision = r.view.revision.checked_add(1).ok_or(FAILED)?;
        Ok(r.view.clone())
    }
    fn finish_work(
        &self,
        work: ReadWork,
        result: Result<ReviewReadResult, String>,
    ) -> Result<ReviewReadView, String> {
        let request = work.request.clone();
        drop(work);
        self.at("readReservationsReleased");
        self.finish_read(&request, result)
    }
    fn run_read(&self, held: &Held, work: &ReadWork) -> Result<ReviewReadResult, String> {
        self.at("readEntered");
        let service = held.service.integration_candidates();
        let request = &work.request.request;
        match work.kind {
            ReadKind::Inspect => {
                let inspection = core(service.inspect_application_review(
                    &held.session,
                    request,
                    &held.blobs,
                    &work.deadline.options(),
                ))?;
                receipt_ok(&inspection.receipt, request)?;
                if inspection.owner_available || inspection.blobs.len() > 45 {
                    return Err(FAILED.into());
                }
                Ok(ReviewReadResult::Inspect { inspection })
            }
            ReadKind::Open => {
                // Only data is cached. The returned type cannot supply a sampler
                // or application control handles even after core restart.
                let data = core(service.open_application_review(
                    &held.session,
                    request,
                    &held.blobs,
                    &work.deadline.options(),
                ))?;
                let receipt = data.receipt().clone();
                receipt_ok(&receipt, request)?;
                let current_inputs_available =
                    core(data.current_inputs_available(&held.service, &held.session))?;
                if work.deadline.remaining().is_zero() || work.deadline.stop.is_cancelled() {
                    return Err(FAILED.into());
                }
                let manifest = receipt.manifest_digest.clone().ok_or(FAILED)?;
                *self.reader.lock().map_err(|_| FAILED)? = Some(CachedReader {
                    data,
                    request: request.clone(),
                    manifest,
                    classification: None,
                });
                Ok(ReviewReadResult::Open {
                    summary: OpenSummary {
                        receipt,
                        current_inputs_available,
                        owner_available: false,
                        application_available: false,
                    },
                })
            }
            ReadKind::Classify => {
                self.clear_run_classification()?;
                let mut cache = self.reader.lock().map_err(|_| FAILED)?;
                let cached = cache.as_mut().ok_or(FAILED)?;
                if cached.request != *request || Some(&cached.manifest) != work.manifest.as_ref() {
                    return Err(FAILED.into());
                }
                let result = core(cached.data.classify_current_checkout(
                    &held.service,
                    &held.session,
                    &work.deadline.options(),
                ))?;
                if result.manifest_digest != cached.manifest
                    || result.can_resume
                    || result.proves_effect_execution
                    || result.entries.len() > 100_000
                {
                    return Err(FAILED.into());
                }
                let mut counts = RecoveryCounts::default();
                for entry in &result.entries {
                    counts.add(entry.kind);
                }
                let time = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|_| FAILED)?
                    .as_millis();
                if time > u128::from(MAX_SAFE)
                    || work.deadline.remaining().is_zero()
                    || work.deadline.stop.is_cancelled()
                {
                    return Err(FAILED.into());
                }
                let summary = ClassificationSummary {
                    request: request.clone(),
                    read_id: work.request.read_id,
                    manifest_digest: cached.manifest.clone(),
                    completed_at_unix_ms: time as u64,
                    total_entries: result.entries.len(),
                    counts,
                    git_unchanged: result.git_unchanged,
                    can_resume: false,
                    proves_effect_execution: false,
                    application_available: false,
                };
                cached.classification = Some((summary.clone(), result));
                Ok(ReviewReadResult::Classify { summary })
            }
            ReadKind::RunHistory
            | ReadKind::RunSteps
            | ReadKind::RunInspect
            | ReadKind::RunClassify => self.run_journal_read(held, work),
        }
    }
}
enum BeginRead {
    Cached(ReviewReadView),
    Work(ReadWork),
}
#[cfg(test)]
fn begin_read(
    parent: &Arc<CandidateBroker>,
    request: ReviewReadRequest,
    kind: ReadKind,
    manifest: Option<String>,
) -> Result<BeginRead, String> {
    begin_read_with_pins(parent, request, kind, manifest, None)
}
fn validate_read(
    request: &ReviewReadRequest,
    kind: ReadKind,
    manifest: &Option<String>,
    run_pins: &Option<runs::RunPins>,
) -> Result<(), String> {
    request_ok(&request.request)?;
    if request.read_id.is_nil()
        || manifest.as_ref().is_some_and(|m| !valid_hash(m))
        || (kind == ReadKind::Classify) != manifest.is_some()
        || matches!(
            kind,
            ReadKind::RunSteps | ReadKind::RunInspect | ReadKind::RunClassify
        ) != run_pins.is_some()
        || run_pins.as_ref().is_some_and(|p| {
            p.history_read_id.is_nil()
                || (kind == ReadKind::RunSteps) != p.after.is_some()
                || p.after.is_some_and(|v| v > runs::MAX_STEPS)
        })
    {
        return Err(FAILED.into());
    }
    Ok(())
}
#[cfg(test)]
fn begin_read_with_pins(
    parent: &Arc<CandidateBroker>,
    request: ReviewReadRequest,
    kind: ReadKind,
    manifest: Option<String>,
    run_pins: Option<runs::RunPins>,
) -> Result<BeginRead, String> {
    begin_read_with_owner(parent, request, kind, manifest, run_pins, None)
}
fn begin_read_with_owner(
    parent: &Arc<CandidateBroker>,
    request: ReviewReadRequest,
    kind: ReadKind,
    manifest: Option<String>,
    run_pins: Option<runs::RunPins>,
    owner: Option<(VolumeCancellation, Instant, Arc<AtomicBool>)>,
) -> Result<BeginRead, String> {
    validate_read(&request, kind, &manifest, &run_pins)?;
    let broker = &parent.reviews;
    {
        let reads = broker.reads.lock().map_err(|_| FAILED)?;
        if let Some(old) = reads.get(&request.read_id) {
            if old.view.request != request.request
                || old.view.kind != kind
                || old.manifest != manifest
                || old.run_pins != run_pins
            {
                return Err(FAILED.into());
            }
            drop(reads);
            return Ok(BeginRead::Cached(
                broker.read_view(&request)?.ok_or(FAILED)?,
            ));
        }
        if broker.shutting_down.load(Ordering::Acquire) || reads.values().any(|r| r.view.in_flight)
        {
            return Err(BUSY.into());
        }
    }
    let read = ReadPermit::acquire(Arc::clone(&parent.read_busy))?;
    let (stop, end, requested) = owner.map_or_else(
        || {
            Ok::<_, String>((
                VolumeCancellation::default(),
                Instant::now().checked_add(READ_BUDGET).ok_or(FAILED)?,
                Arc::new(AtomicBool::new(false)),
            ))
        },
        Ok,
    )?;
    if stop.is_cancelled() || Instant::now() >= end {
        return Err(FAILED.into());
    }
    let inspection = if matches!(
        kind,
        ReadKind::Inspect | ReadKind::RunHistory | ReadKind::RunSteps | ReadKind::RunInspect
    ) {
        None
    } else {
        Some(InspectionPermit::acquire(parent, &stop)?)
    };
    let deadline = Deadline::at(stop.clone(), end, requested)?;
    {
        let mut reads = broker.reads.lock().map_err(|_| FAILED)?;
        if broker.shutting_down.load(Ordering::Acquire) {
            return Err(BUSY.into());
        }
        if reads.len() >= 64 {
            let oldest = reads
                .iter()
                .filter(|(_, r)| !r.view.in_flight)
                .min_by_key(|(_, r)| r.created)
                .map(|(id, _)| *id)
                .ok_or(BUSY)?;
            reads.remove(&oldest);
        }
        reads.insert(
            request.read_id,
            ReadEntry {
                run_pins: run_pins.clone(),
                view: ReviewReadView {
                    request: request.request.clone(),
                    read_id: request.read_id,
                    kind,
                    revision: 1,
                    phase: ReadPhase::Running,
                    in_flight: true,
                    stop_requested: false,
                    result: None,
                    error_code: None,
                    application_available: false,
                },
                manifest: manifest.clone(),
                stop,
                requested: Arc::clone(&deadline.requested),
                created: Instant::now(),
            },
        );
    }
    Ok(BeginRead::Work(ReadWork {
        run_pins,
        request,
        kind,
        manifest,
        deadline,
        _read: read,
        _inspection: inspection,
    }))
}
async fn read_command(
    state: State<'_, DesktopState>,
    request: ReviewReadRequest,
    kind: ReadKind,
    manifest: Option<String>,
) -> Result<ReviewReadView, String> {
    read_command_with_pins(state, request, kind, manifest, None).await
}
async fn read_command_with_pins(
    state: State<'_, DesktopState>,
    request: ReviewReadRequest,
    kind: ReadKind,
    manifest: Option<String>,
    run_pins: Option<runs::RunPins>,
) -> Result<ReviewReadView, String> {
    tracked_reads::read(
        &state.native_activity,
        &state.candidates,
        request,
        kind,
        manifest,
        run_pins,
        || state.startup.runtime(),
    )
    .await
}

#[tauri::command]
pub(crate) async fn inspect_application_review(
    state: State<'_, DesktopState>,
    request: ReviewReadRequest,
) -> Result<ReviewReadView, String> {
    read_command(state, request, ReadKind::Inspect, None).await
}
#[tauri::command]
pub(crate) async fn open_application_review(
    state: State<'_, DesktopState>,
    request: ReviewReadRequest,
) -> Result<ReviewReadView, String> {
    read_command(state, request, ReadKind::Open, None).await
}
#[tauri::command]
pub(crate) async fn classify_application_review(
    state: State<'_, DesktopState>,
    request: ClassifyRequest,
) -> Result<ReviewReadView, String> {
    read_command(
        state,
        ReviewReadRequest {
            request: request.request,
            read_id: request.read_id,
        },
        ReadKind::Classify,
        Some(request.manifest_digest),
    )
    .await
}
#[tauri::command]
pub(crate) async fn get_application_review_read_status(
    state: State<'_, DesktopState>,
    request: ReviewReadRequest,
) -> Result<Option<ReviewReadView>, String> {
    tracked_reads::status(&state.native_activity, &state.candidates, &request).await
}
#[tauri::command]
pub(crate) async fn stop_application_review_read(
    state: State<'_, DesktopState>,
    request: ReviewReadRequest,
) -> Result<ReviewReadView, String> {
    tracked_reads::stop(&state.native_activity, &state.candidates, &request).await
}
#[tauri::command]
pub(crate) async fn get_application_review_page(
    state: State<'_, DesktopState>,
    request: ReviewPageRequest,
) -> Result<ReviewPage, String> {
    super::run(state, move |held, parent| {
        review_page(&parent.reviews, &held, request)
    })
    .await
}
fn review_page(
    broker: &ReviewBroker,
    held: &Held,
    request: ReviewPageRequest,
) -> Result<ReviewPage, String> {
    request_ok(&request.request)?;
    if !valid_hash(&request.manifest_digest) {
        return Err(FAILED.into());
    }
    let cache = broker.reader.lock().map_err(|_| FAILED)?;
    let reader = cache.as_ref().ok_or(FAILED)?;
    if reader.request != request.request || reader.manifest != request.manifest_digest {
        return Err(FAILED.into());
    }
    let page = core(
        reader
            .data
            .page(&held.service, &held.session, request.after),
    )?;
    if page.command_id != request.request.command_id
        || page.manifest_digest != request.manifest_digest
    {
        return Err(FAILED.into());
    }
    let result = ReviewPage {
        request: request.request,
        manifest_digest: page.manifest_digest,
        after: page.after,
        total_changes: page.total_changes,
        changes: page.changes.iter().map(Into::into).collect(),
        next_after: page.next_after,
        application_available: false,
    };
    output_bound(&result, PAGE_BYTES)?;
    Ok(result)
}
#[tauri::command]
pub(crate) async fn get_application_review_classification_page(
    state: State<'_, DesktopState>,
    request: ClassificationPageRequest,
) -> Result<ClassificationPage, String> {
    super::run(state, move |held, parent| {
        classification_page(&parent.reviews, &held, request)
    })
    .await
}
fn classification_page(
    broker: &ReviewBroker,
    held: &Held,
    request: ClassificationPageRequest,
) -> Result<ClassificationPage, String> {
    request_ok(&request.request)?;
    if request.read_id.is_nil() || !valid_hash(&request.manifest_digest) {
        return Err(FAILED.into());
    }
    let cache = broker.reader.lock().map_err(|_| FAILED)?;
    let reader = cache.as_ref().ok_or(FAILED)?;
    if reader.request != request.request || reader.manifest != request.manifest_digest {
        return Err(FAILED.into());
    }
    // This authenticates the original record/current reader core. The returned
    // eligibility may be false; historical observations remain data, not authority.
    core(
        reader
            .data
            .current_inputs_available(&held.service, &held.session),
    )?;
    let (summary, data) = reader.classification.as_ref().ok_or(FAILED)?;
    if summary.read_id != request.read_id {
        return Err(FAILED.into());
    }
    let range = page_range(request.after, data.entries.len())?;
    let result = ClassificationPage {
        request: request.request,
        read_id: request.read_id,
        manifest_digest: request.manifest_digest,
        after: range.start,
        total_entries: data.entries.len(),
        entries: data.entries[range.clone()].iter().map(Into::into).collect(),
        next_after: (range.end < data.entries.len()).then_some(range.end),
        can_resume: false,
        proves_effect_execution: false,
        application_available: false,
    };
    output_bound(&result, PAGE_BYTES)?;
    Ok(result)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReviewHistoryPage {
    project_id: Uuid,
    entries: Vec<ApplicationReviewHistoryEntry>,
    scanned_keys: usize,
    next_cursor_token: Option<Uuid>,
    non_atomic: bool,
    application_available: bool,
}
#[tauri::command]
pub(crate) async fn list_application_reviews(
    state: State<'_, DesktopState>,
    request: ReviewHistoryRequest,
) -> Result<ReviewHistoryPage, String> {
    let parent = Arc::clone(&state.candidates);
    let read = ReadPermit::acquire(Arc::clone(&parent.read_busy))?;
    let broker = Arc::clone(&parent.reviews);
    if broker.shutting_down.load(Ordering::Acquire) {
        return Err(BUSY.into());
    }
    let stop = VolumeCancellation::default();
    let deadline = Deadline::new(stop.clone(), READ_BUDGET)?;
    broker.register_history(stop)?;
    struct HistoryRead {
        broker: Arc<ReviewBroker>,
        _permit: ReadPermit,
    }
    impl Drop for HistoryRead {
        fn drop(&mut self) {
            if let Ok(mut token) = self.broker.history_stop.lock() {
                token.take();
            }
        }
    }
    let original = HistoryRead {
        broker: Arc::clone(&broker),
        _permit: read,
    };
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let _original = original;
        let held = Held::capture(&runtime)?;
        history_page(&broker, &held, request, &deadline)
    })
    .await
    .map_err(|_| FAILED.to_string())?
}
fn history_page(
    broker: &ReviewBroker,
    held: &Held,
    request: ReviewHistoryRequest,
    deadline: &Deadline,
) -> Result<ReviewHistoryPage, String> {
    if request.project_id.is_nil()
        || !(1..=16).contains(&request.limit)
        || request.cursor_token.is_some_and(|t| t.is_nil())
    {
        return Err(FAILED.into());
    }
    let cursor = request
        .cursor_token
        .map(|t| {
            broker
                .history
                .lock()
                .map_err(|_| FAILED)?
                .get(&t)
                .cloned()
                .ok_or(FAILED)
        })
        .transpose()?;
    let page = core(
        held.service
            .integration_candidates()
            .list_application_reviews(
                &held.session,
                request.project_id,
                cursor.as_ref(),
                request.limit,
                &deadline.options(),
            ),
    )?;
    for entry in &page.entries {
        if let Some(receipt) = &entry.receipt {
            receipt_ok(receipt, &receipt.request)?;
        }
    }
    let next_cursor_token = if let Some(cursor) = page.next_cursor {
        let token = Uuid::new_v4();
        let mut cache = broker.history.lock().map_err(|_| FAILED)?;
        if cache.len() >= 8 {
            if let Some(first) = cache.keys().next().copied() {
                cache.remove(&first);
            }
        }
        cache.insert(token, cursor);
        Some(token)
    } else {
        None
    };
    let result = ReviewHistoryPage {
        project_id: page.project_id,
        entries: page.entries,
        scanned_keys: page.scanned_keys,
        next_cursor_token,
        non_atomic: true,
        application_available: false,
    };
    output_bound(&result, SMALL)?;
    Ok(result)
}
#[cfg(test)]
#[path = "integration_application_reviews_tests.rs"]
mod tests;
