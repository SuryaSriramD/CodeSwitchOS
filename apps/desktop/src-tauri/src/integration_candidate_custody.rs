//! Fixed production adapters for candidate publication and saved review. This
//! module cannot apply a candidate, execute a check or release process owners.
use super::*;
use crate::native_activity::{
    candidate_task::{self, Admission},
    resources::Resources,
    Family, NativeActivity,
};
use sha2::{Digest, Sha256};

#[derive(Clone)]
pub(crate) enum Request {
    Candidate(Box<IntegrationCandidateRequest>),
    Review(ApplicationReviewRequest),
}
/// Constructed only after the original fixed callback has returned successful
/// immutable publication. The worker and all cancellation timers still require
/// actual joins; this is not a generic effect-completion or history capability.
#[derive(Clone)]
pub(crate) struct Completion {
    request_digest: String,
    receipt_digest: String,
}
fn digest(value: &impl Serialize) -> Result<String, String> {
    let bytes = serde_json::to_vec(value).map_err(|_| FAILED)?;
    if bytes.len() > 1024 * 1024 {
        return Err(FAILED.into());
    }
    Ok(format!("{:x}", Sha256::digest(bytes)))
}
impl Request {
    pub(crate) fn family(&self) -> Family {
        match self {
            Self::Candidate(_) => Family::CandidateCreate,
            Self::Review(_) => Family::CandidateReview,
        }
    }
    pub(crate) fn id(&self) -> Uuid {
        match self {
            Self::Candidate(r) => r.command_id,
            Self::Review(r) => r.command_id,
        }
    }
    pub(crate) fn project(&self) -> Uuid {
        match self {
            Self::Candidate(r) => r.selection.expected_project_id,
            Self::Review(r) => r.project_id,
        }
    }
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.id().is_nil() || self.project().is_nil() {
            return Err(FAILED.into());
        }
        match self {
            Self::Candidate(r) => bounded(r),
            Self::Review(r) => application_reviews::request_ok(r),
        }
    }
    pub(crate) fn same(&self, other: &Self) -> Result<bool, String> {
        match (self, other) {
            (Self::Candidate(a), Self::Candidate(b)) => same(a, b),
            (Self::Review(a), Self::Review(b)) => Ok(a == b),
            _ => Ok(false),
        }
    }
    fn digest(&self) -> Result<String, String> {
        match self {
            Self::Candidate(r) => digest(r),
            Self::Review(r) => digest(r),
        }
    }
    pub(crate) fn verify_completion(
        &self,
        resources: &Resources,
        completion: &Completion,
    ) -> Result<(), String> {
        if self.digest()? != completion.request_digest {
            return Err(FAILED.into());
        }
        let service = resources.service().integration_candidates();
        let actual = match self {
            Self::Candidate(r) => {
                candidate_digest(&core(service.receipt(resources.session(), r))?.ok_or(FAILED)?)?
            }
            Self::Review(r) => review_digest(
                &core(service.application_review_receipt(resources.session(), r))?.ok_or(FAILED)?,
            )?,
        };
        if actual != completion.receipt_digest {
            return Err(FAILED.into());
        }
        Ok(())
    }
}
fn candidate_digest(receipt: &IntegrationCandidateReceipt) -> Result<String, String> {
    // Duplicate is an ACK observation, not immutable record content.
    digest(&(&receipt.record, &receipt.source))
}
fn review_digest(receipt: &ApplicationReviewReceipt) -> Result<String, String> {
    if receipt.phase != ApplicationReviewPhase::Ready || receipt.application_available {
        return Err(FAILED.into());
    }
    let mut exact = receipt.clone();
    exact.duplicate = false;
    digest(&exact)
}
pub(super) fn completed_candidate(
    request: &IntegrationCandidateRequest,
    receipt: &IntegrationCandidateReceipt,
) -> Result<Completion, String> {
    if !same(request, &receipt.record.request)? {
        return Err(FAILED.into());
    }
    Ok(Completion {
        request_digest: digest(request)?,
        receipt_digest: candidate_digest(receipt)?,
    })
}
pub(super) fn completed_review(
    request: &ApplicationReviewRequest,
    receipt: &ApplicationReviewReceipt,
) -> Result<Completion, String> {
    if *request != receipt.request {
        return Err(FAILED.into());
    }
    Ok(Completion {
        request_digest: digest(request)?,
        receipt_digest: review_digest(receipt)?,
    })
}
pub(super) fn held(resources: &Resources) -> Result<Held, String> {
    Ok(Held {
        service: Arc::clone(resources.service()),
        session: Arc::clone(resources.session()),
        blobs: Arc::clone(resources.blobs()),
        _app_lock: resources
            .application_lock()
            .try_clone()
            .map_err(|_| FAILED)?,
    })
}
pub(super) fn create(
    activity: &Arc<NativeActivity>,
    broker: &Arc<CandidateBroker>,
    request: IntegrationCandidateRequest,
    runtime: impl FnOnce() -> Result<Arc<Mutex<DesktopRuntime>>, String>,
) -> Result<CreationView, String> {
    bounded(&request)?;
    match candidate_task::admit(activity, Request::Candidate(Box::new(request.clone())))? {
        Admission::Existing(task) => {
            // Poll only the retained original observer. This IPC never waits
            // for native/TLS or cancellation-timer joins and cannot create work.
            task.observe(true)?;
            task.validate_live_if_retained()?;
            broker.view(request.command_id)
        }
        Admission::New(task) => {
            let resources = task.bind(&runtime()?)?;
            broker.start_retained(held(&resources)?, request, task)
        }
    }
}
pub(super) fn review(
    activity: &Arc<NativeActivity>,
    broker: &Arc<CandidateBroker>,
    request: ApplicationReviewRequest,
    runtime: impl FnOnce() -> Result<Arc<Mutex<DesktopRuntime>>, String>,
) -> Result<ReviewOperationView, String> {
    application_reviews::request_ok(&request)?;
    match candidate_task::admit(activity, Request::Review(request.clone()))? {
        Admission::Existing(task) => {
            // Poll only the retained original observer. This IPC never waits
            // for native/TLS or cancellation-timer joins and cannot create work.
            task.observe(true)?;
            task.validate_live_if_retained()?;
            broker.reviews.view(&request)?.ok_or_else(|| FAILED.into())
        }
        Admission::New(task) => {
            let resources = task.bind(&runtime()?)?;
            application_reviews::start_retained(broker, held(&resources)?, request, task)
        }
    }
}
