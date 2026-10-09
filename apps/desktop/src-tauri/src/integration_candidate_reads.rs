//! Seven fixed saved-review read callbacks. No writer, application, cleanup or
//! restart authority is manufactured from a cache entry or returned DTO.
use super::*;
use crate::native_activity::{
    candidate_read::{self, Admission},
    resources::Resources,
    Family, NativeActivity,
};
use sha2::{Digest, Sha256};
#[derive(Clone)]
pub(crate) struct Request {
    original: ReviewReadRequest,
    kind: ReadKind,
    manifest: Option<String>,
    run_pins: Option<runs::RunPins>,
}
/// Sealed to the fixed synchronous read adapter after its complete borrowed
/// ReadWork has unwound and exact original receipt was reread. This says nothing
/// about application effects described by the historical data.
#[derive(Clone)]
pub(crate) struct Completion {
    request_digest: String,
    receipt_digest: String,
}
fn digest(value: &impl Serialize) -> Result<String, String> {
    let bytes = serde_json::to_vec(value).map_err(|_| FAILED)?;
    if bytes.len() > SMALL {
        return Err(FAILED.into());
    }
    Ok(format!("{:x}", Sha256::digest(bytes)))
}
impl Request {
    fn digest(&self) -> Result<String, String> {
        digest(&(
            &self.original,
            self.kind,
            &self.manifest,
            self.run_pins.as_ref().map(|p| (p.history_read_id, p.after)),
        ))
    }
    #[cfg(test)]
    pub(crate) fn fixture(
        original: ReviewReadRequest,
        kind: ReadKind,
        manifest: Option<String>,
        run_pins: Option<runs::RunPins>,
    ) -> Self {
        Self {
            original,
            kind,
            manifest,
            run_pins,
        }
    }
    #[cfg(test)]
    pub(crate) fn original(&self) -> &ReviewReadRequest {
        &self.original
    }
    pub(crate) fn review_request(&self) -> &ApplicationReviewRequest {
        &self.original.request
    }
    pub(crate) fn family(&self) -> Family {
        Family::CandidateRead
    }
    pub(crate) fn id(&self) -> Uuid {
        self.original.read_id
    }
    pub(crate) fn project(&self) -> Uuid {
        self.original.request.project_id
    }
    pub(crate) fn validate(&self) -> Result<(), String> {
        validate_read(&self.original, self.kind, &self.manifest, &self.run_pins)
    }
    pub(crate) fn deadline(&self) -> Result<Instant, String> {
        Instant::now()
            .checked_add(READ_BUDGET)
            .ok_or_else(|| FAILED.into())
    }
    pub(crate) fn same(&self, other: &Self) -> Result<bool, String> {
        Ok(self.original == other.original
            && self.kind == other.kind
            && self.manifest == other.manifest
            && self.run_pins == other.run_pins)
    }
    pub(crate) fn matches_original(&self, request: &ReviewReadRequest) -> bool {
        &self.original == request
    }
    pub(crate) fn verify_completion(
        &self,
        resources: &Resources,
        completion: &Completion,
    ) -> Result<(), String> {
        if self.digest()? != completion.request_digest
            || receipt(resources, &self.original.request)? != completion.receipt_digest
        {
            return Err(FAILED.into());
        }
        Ok(())
    }
}
fn receipt(resources: &Resources, request: &ApplicationReviewRequest) -> Result<String, String> {
    let mut original = core(
        resources
            .service()
            .integration_candidates()
            .application_review_receipt(resources.session(), request),
    )?
    .ok_or(FAILED)?;
    receipt_ok(&original, request)?;
    original.duplicate = false;
    digest(&original)
}
/// Same original request is occupied before any runtime/ReadPermit/Inputs or
/// deadline worker. A cached or evicted duplicate never executes another read.
pub(super) async fn read(
    activity: &Arc<NativeActivity>,
    parent: &Arc<CandidateBroker>,
    original: ReviewReadRequest,
    kind: ReadKind,
    manifest: Option<String>,
    run_pins: Option<runs::RunPins>,
    runtime: impl FnOnce() -> Result<Arc<Mutex<crate::DesktopRuntime>>, String>,
) -> Result<ReviewReadView, String> {
    // Validate bounded caller data before cloning into retained state.
    validate_read(&original, kind, &manifest, &run_pins)?;
    let request = Request {
        original,
        kind,
        manifest,
        run_pins,
    };
    let task = match candidate_read::admit(activity, request.clone())? {
        Admission::Existing(task) => {
            task.observe(true)?;
            task.validate_live_if_retained()?;
            return delivered(&task, &parent.reviews, &request.original)?
                .ok_or_else(|| FAILED.into());
        }
        Admission::New(task) => task,
    };
    let resources = task.bind(&runtime()?)?;
    let held = super::super::custody::held(&resources)?;
    let broker = Arc::clone(parent);
    let read_request = request.clone();
    let stop = task.stop.clone();
    let end = task.deadline();
    let requested = Arc::clone(&task.requested);
    task.spawn(move || {
        execute(
            &broker,
            &held,
            &resources,
            &read_request,
            stop,
            end,
            requested,
        )
    })?;
    // Future Drop clears only its waker; the setup ledger retains the original.
    task.reply().await?;
    delivered(&task, &parent.reviews, &request.original)?.ok_or_else(|| FAILED.into())
}
fn execute(
    parent: &Arc<CandidateBroker>,
    held: &Held,
    resources: &Resources,
    request: &Request,
    stop: VolumeCancellation,
    end: Instant,
    requested: Arc<AtomicBool>,
) -> (Result<(), String>, Option<Completion>) {
    // Called only inside the retained worker's timer scope. All inner native and
    // workspace deadline workers join that same collector on this exact thread.
    let work = match begin_read_with_owner(
        parent,
        request.original.clone(),
        request.kind,
        request.manifest.clone(),
        request.run_pins.clone(),
        Some((stop, end, requested)),
    ) {
        Ok(BeginRead::Work(work)) => work,
        // A pre-existing cache is historical; it cannot create this marker.
        Ok(BeginRead::Cached(_historical_view)) => return (Ok(()), None),
        Err(error) => return (Err(error), None),
    };
    let before = receipt(resources, &request.original.request);
    let outcome = before
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|_| parent.reviews.run_read(held, &work));
    let completed = outcome.is_ok();
    // finish_work drops all borrowed ReadWork/permits/timers before publishing
    // the historical result. A failed publication cannot yield completion.
    let view = match parent.reviews.finish_work(work, outcome) {
        Ok(view) => view,
        Err(error) => return (Err(error), None),
    };
    if !completed || view.phase != ReadPhase::Complete || view.in_flight {
        return (Ok(()), None);
    }
    let checked = (|| {
        let before = before?;
        if receipt(resources, &request.original.request)? != before {
            return Err(FAILED.to_string());
        }
        Ok(Completion {
            request_digest: request.digest()?,
            receipt_digest: before,
        })
    })();
    match checked {
        Ok(completion) => (Ok(()), Some(completion)),
        Err(error) => (Err(error), None),
    }
}

fn delivered(
    task: &candidate_read::Task,
    broker: &ReviewBroker,
    request: &ReviewReadRequest,
) -> Result<Option<ReviewReadView>, String> {
    task.deliver(|original| {
        receipt_ok(original, &request.request)?;
        broker.read_view(request)
    })
}
pub(super) fn status(
    activity: &Arc<NativeActivity>,
    parent: &CandidateBroker,
    request: &ReviewReadRequest,
) -> Result<Option<ReviewReadView>, String> {
    let Some(task) = candidate_read::original(activity, request)? else {
        return if !parent.reviews.has_read(request)? {
            Ok(None)
        } else {
            Err(FAILED.into())
        };
    };
    task.observe(true)?;
    delivered(&task, &parent.reviews, request)
}
pub(super) fn stop(
    activity: &Arc<NativeActivity>,
    parent: &CandidateBroker,
    request: &ReviewReadRequest,
) -> Result<ReviewReadView, String> {
    candidate_read::cancel(activity, request)?; // Always before current access/Store.
    parent.reviews.request_read_stop(request)?;
    let task = candidate_read::original(activity, request)?.ok_or(FAILED)?;
    delivered(&task, &parent.reviews, request)?.ok_or_else(|| FAILED.into())
}
