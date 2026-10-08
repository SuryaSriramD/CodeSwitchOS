//! Saved, read-only original-checkout reviews. No application effect or consent.
use super::*;
use codeswitch_workspace::{
    classify_candidate_application, prepare_candidate_application, ApplicationChange,
    ApplicationManifest, ApplicationRecovery, FileFingerprint, RetainedCandidateApplication,
    Snapshot, VolumeOperationOptions,
};
use std::{
    cell::Cell,
    sync::mpsc,
    time::{Duration, Instant},
};

#[path = "integration_application_review_codec.rs"]
mod codec;
#[path = "integration_application_review_history.rs"]
mod history;
#[path = "integration_application_review_ledger.rs"]
mod ledger;
pub use history::*;
#[path = "integration_application.rs"]
mod application;
pub use application::{
    ApplicationRunHistory, ApplicationRunOutcome, ApplicationStepHistory, ApplicationStepIssue,
    ApplicationStepPage,
};
#[cfg(test)]
#[path = "integration_application_review_tests.rs"]
mod tests;

const PREPARATION_CEILING: Duration = Duration::from_secs(300);
const READ_CEILING: Duration = Duration::from_secs(30);
const RECORD_BYTES: usize = 64 * 1024;
const PAGE_SIZE: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplicationReviewRequest {
    pub command_id: Uuid,
    pub project_id: Uuid,
    pub candidate_id: Uuid,
    pub expected_revision: u64,
    pub expected_merge_digest: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApplicationReviewPhase {
    Intent,
    Planned,
    Ready,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationReviewReceipt {
    pub request: ApplicationReviewRequest,
    pub revision: u64,
    pub phase: ApplicationReviewPhase,
    pub manifest_digest: Option<String>,
    pub change_count: Option<usize>,
    pub before_image_bytes: Option<u64>,
    pub before_xattr_bytes: Option<u64>,
    pub source: CheckSource,
    pub duplicate: bool,
    pub application_available: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationReviewPage {
    pub command_id: Uuid,
    pub manifest_digest: String,
    pub after: usize,
    pub total_changes: usize,
    pub changes: Vec<ApplicationChange>,
    pub next_after: Option<usize>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ApplicationReviewBlobStatus {
    Verified,
    Missing,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationReviewBlobObservation {
    pub reference: BlobRef,
    pub status: ApplicationReviewBlobStatus,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationReviewInspection {
    pub receipt: ApplicationReviewReceipt,
    pub blobs: Vec<ApplicationReviewBlobObservation>,
    pub planned_streams_authenticated: bool,
    pub owner_available: bool,
}
/// Existing is authenticated history, including incomplete history. It has no
/// sampler/handles. Only the originally returned Inputs may prepare once.
pub enum ApplicationReviewStart<'s> {
    Existing(Box<ApplicationReviewReceipt>),
    Inputs(Box<AuthenticatedApplicationReviewInputs<'s>>),
}
pub enum ApplicationReviewPreparation<'i, 's> {
    Existing(Box<ApplicationReviewReceipt>),
    Prepared(Box<PreparedApplicationReview<'i, 's>>),
}
/// Owned immutable inputs, not deserializable authority. Keep this object in the
/// original executor callback while its borrowed preparation is alive.
pub struct AuthenticatedApplicationReviewInputs<'s> {
    coordinator: &'s CoordinatorService,
    session: CoreSession,
    baseline: Snapshot,
    merge: SnapshotMerge,
    intent: ledger::Record,
    budget: Budget,
    sampling_started: Cell<bool>,
}
/// Retains the one original sampled manifest/xattrs and open filesystem handles.
/// Never exposes the low-level primitive's advance/effect interface.
pub struct PreparedApplicationReview<'i, 's> {
    inputs: &'i AuthenticatedApplicationReviewInputs<'s>,
    sample: RetainedCandidateApplication<'i>,
    record: ledger::Record,
    pending: Option<ledger::Record>,
    published: usize,
}
/// Authenticated immutable data only. Reopening does not recover sampler or
/// application handles. A fresh classification only observes current state.
pub struct SavedApplicationReview {
    record: ledger::Record,
    receipt: ApplicationReviewReceipt,
    baseline: Snapshot,
    merge: SnapshotMerge,
    decoded: codec::Decoded,
    core_instance: Uuid,
    core_generation: u64,
}

struct Budget {
    stop: VolumeCancellation,
    deadline: Instant,
    wake: Option<mpsc::SyncSender<()>>,
}
impl Budget {
    fn new(options: &VolumeOperationOptions, ceiling: Duration) -> Result<Self> {
        if options.timeout.is_zero() {
            return Err(invalid());
        }
        let duration = options.timeout.min(ceiling);
        let deadline = Instant::now().checked_add(duration).ok_or_else(invalid)?;
        let stop = options.cancellation.clone();
        let timer_stop = stop.clone();
        let (send, recv) = mpsc::sync_channel(0);
        std::thread::Builder::new()
            .name("application-review-deadline".into())
            .spawn(move || {
                if matches!(
                    recv.recv_timeout(deadline.saturating_duration_since(Instant::now())),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    timer_stop.cancel();
                }
            })
            .map_err(persist)?;
        let result = Self {
            stop,
            deadline,
            wake: Some(send),
        };
        result.check()?;
        Ok(result)
    }
    fn check(&self) -> Result<()> {
        if Instant::now() >= self.deadline {
            self.stop.cancel();
        }
        checkpoint(&self.stop)
    }
    fn options(&self) -> Result<VolumeOperationOptions> {
        self.check()?;
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            self.stop.cancel();
            return Err(invalid());
        }
        Ok(VolumeOperationOptions {
            timeout: remaining,
            cancellation: self.stop.clone(),
            ..VolumeOperationOptions::default()
        })
    }
}
impl Drop for Budget {
    fn drop(&mut self) {
        self.wake.take();
    }
}

impl<'s> IntegrationCandidates<'s> {
    /// Explicit trusted Rust user operation. Exact old ACK precedes Stop, decode
    /// and any fresh checkout observation. Incomplete history cannot be resumed.
    pub fn review_inputs(
        &self,
        session: &CoreSession,
        request: &ApplicationReviewRequest,
        blobs: &BlobStore,
        options: &VolumeOperationOptions,
    ) -> Result<ApplicationReviewStart<'s>> {
        ledger::validate_request(request)?;
        {
            let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
            registered(self.coordinator, session, request.project_id)?;
            if let Some(saved) = ledger::read(self.coordinator, request)? {
                return Ok(ApplicationReviewStart::Existing(Box::new(
                    saved.receipt(true)?,
                )));
            }
        }
        let budget = Budget::new(options, PREPARATION_CEILING)?;
        let (candidate, input, original_root) = {
            let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
            budget.check()?;
            let candidate = candidate_source(self.coordinator, session, request)?;
            current(self.coordinator, session, &candidate.record)?;
            let input = historical_inputs(self.coordinator, &candidate.record)?;
            let original_root = root_resource(self.coordinator, session, &input.capture)?;
            (candidate, input, original_root)
        };
        let parts = decode_candidate(
            self.coordinator,
            session,
            &candidate,
            &input,
            blobs,
            &budget,
        )?;
        let intent = ledger::Record {
            revision: 1,
            request: request.clone(),
            request_digest: digest(request)?,
            owner: Uuid::new_v4(),
            requested_by: CheckProvenance {
                actor: CheckProvenanceActor::User,
                core_instance: session.instance(),
                core_generation: session.generation(),
            },
            candidate: candidate.record,
            candidate_source: candidate.source,
            capture_chunks: input.capture.chunks,
            original_root,
            plan: None,
        };
        budget.check()?;
        Ok(ApplicationReviewStart::Inputs(Box::new(
            AuthenticatedApplicationReviewInputs {
                coordinator: self.coordinator,
                session: session.clone(),
                baseline: parts.baseline,
                merge: parts.merge,
                intent,
                budget,
                sampling_started: Cell::new(false),
            },
        )))
    }
    pub fn application_review_receipt(
        &self,
        session: &CoreSession,
        request: &ApplicationReviewRequest,
    ) -> Result<Option<ApplicationReviewReceipt>> {
        ledger::validate_request(request)?;
        let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
        registered(self.coordinator, session, request.project_id)?;
        ledger::read(self.coordinator, request)?
            .map(|r| r.receipt(true))
            .transpose()
    }
    /// Read-only recovery inspection, including incomplete plans. Missing blobs
    /// remain missing; authentication failures are errors, never "not found".
    pub fn inspect_application_review(
        &self,
        session: &CoreSession,
        request: &ApplicationReviewRequest,
        blobs: &BlobStore,
        options: &VolumeOperationOptions,
    ) -> Result<ApplicationReviewInspection> {
        let budget = Budget::new(options, READ_CEILING)?;
        let saved = {
            let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
            registered(self.coordinator, session, request.project_id)?;
            ledger::read(self.coordinator, request)?.ok_or_else(invalid)?
        };
        let record = &saved.record;
        let references = record
            .capture_chunks
            .iter()
            .chain(std::iter::once(&record.candidate.frozen_record))
            .chain(record.plan.iter().flat_map(|p| p.ordered_refs()));
        let mut observations = Vec::new();
        let mut all_planned = true;
        let source_count = record.capture_chunks.len() + 1;
        for (index, reference) in references.enumerate() {
            budget.check()?;
            let status = match blobs.get(reference) {
                Ok(_) => ApplicationReviewBlobStatus::Verified,
                Err(codeswitch_storage::Error::Io(e))
                    if e.kind() == std::io::ErrorKind::NotFound =>
                {
                    ApplicationReviewBlobStatus::Missing
                }
                Err(e) => return Err(persist(e)),
            };
            if index >= source_count && status == ApplicationReviewBlobStatus::Missing {
                all_planned = false;
            }
            observations.push(ApplicationReviewBlobObservation {
                reference: reference.clone(),
                status,
            });
        }
        let verified = if let Some(plan) = &record.plan {
            if all_planned {
                codec::decode(plan, blobs, &|| budget.check())?;
                true
            } else {
                false
            }
        } else {
            false
        };
        {
            let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
            registered(self.coordinator, session, request.project_id)?;
            let now = ledger::read(self.coordinator, request)?.ok_or_else(invalid)?;
            if json(&now.record)? != json(record)? {
                return Err(invalid());
            }
        }
        budget.check()?;
        Ok(ApplicationReviewInspection {
            receipt: saved.receipt(true)?,
            blobs: observations,
            planned_streams_authenticated: verified,
            owner_available: false,
        })
    }
    pub fn open_application_review(
        &self,
        session: &CoreSession,
        request: &ApplicationReviewRequest,
        blobs: &BlobStore,
        options: &VolumeOperationOptions,
    ) -> Result<SavedApplicationReview> {
        ledger::validate_request(request)?;
        let budget = Budget::new(options, READ_CEILING)?;
        let (record, receipt, input) = {
            let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
            registered(self.coordinator, session, request.project_id)?;
            budget.check()?;
            let saved = ledger::read(self.coordinator, request)?.ok_or_else(invalid)?;
            if saved.record.revision != 3 {
                return Err(Error::InvalidState(
                    "Saved review is incomplete; its original sampler cannot be restored".into(),
                ));
            }
            let input = historical_inputs(self.coordinator, &saved.record.candidate)?;
            let receipt = saved.receipt(true)?;
            (saved.record, receipt, input)
        };
        let candidate = IntegrationCandidateReceipt {
            record: record.candidate.clone(),
            source: record.candidate_source.clone(),
            duplicate: true,
        };
        let parts = decode_candidate(
            self.coordinator,
            session,
            &candidate,
            &input,
            blobs,
            &budget,
        )?;
        let decoded = codec::decode(record.plan.as_ref().ok_or_else(invalid)?, blobs, &|| {
            budget.check()
        })?;
        correspondence(&parts.baseline, &parts.merge, &decoded.manifest, &budget)?;
        {
            let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
            registered(self.coordinator, session, request.project_id)?;
            let saved = ledger::read(self.coordinator, request)?.ok_or_else(invalid)?;
            if json(&saved.record)? != json(&record)? {
                return Err(invalid());
            }
        }
        budget.check()?;
        Ok(SavedApplicationReview {
            record,
            receipt,
            baseline: parts.baseline,
            merge: parts.merge,
            decoded,
            core_instance: session.instance(),
            core_generation: session.generation(),
        })
    }
}
impl<'s> AuthenticatedApplicationReviewInputs<'s> {
    pub fn stop_token(&self) -> VolumeCancellation {
        self.budget.stop.clone()
    }
    /// The returned owner borrows these inputs. A failed actual sample is never
    /// called again, even if a new cancellation token exists elsewhere.
    pub fn prepare_review_user(&mut self) -> Result<ApplicationReviewPreparation<'_, 's>> {
        if self.sampling_started.get() {
            return Err(Error::InvalidState(
                "Original checkout sampling was already attempted".into(),
            ));
        }
        let saved = ledger::commit(self.coordinator, &self.session, &self.intent, &self.budget)?;
        if saved.record.revision != 1 || saved.record.owner != self.intent.owner {
            return Ok(ApplicationReviewPreparation::Existing(Box::new(
                saved.receipt(true)?,
            )));
        }
        {
            // The Intent ACK is history, not admission for a first sample after
            // a long retry gap. Revalidate current scope/core at this boundary.
            let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
            registered(
                self.coordinator,
                &self.session,
                self.intent.request.project_id,
            )?;
            current(self.coordinator, &self.session, &self.intent.candidate)?;
            let head = ledger::read(self.coordinator, &self.intent.request)?.ok_or_else(invalid)?;
            if json(&head.record)? != json(&self.intent)? {
                return Err(invalid());
            }
            self.budget.check()?;
            self.sampling_started.set(true);
        }
        #[cfg(test)]
        hooks::SAMPLES.with(|n| n.set(n.get() + 1));
        let sample =
            prepare_candidate_application(&self.baseline, &self.merge, &self.budget.options()?)
                .map_err(|e| {
                    Error::InvalidState(format!("Application review sampling failed: {e}"))
                })?;
        self.budget.check()?;
        correspondence(&self.baseline, &self.merge, sample.manifest(), &self.budget)?;
        let record = self.intent.clone();
        Ok(ApplicationReviewPreparation::Prepared(Box::new(
            PreparedApplicationReview {
                inputs: self,
                sample,
                record,
                pending: None,
                published: 0,
            },
        )))
    }
}
impl PreparedApplicationReview<'_, '_> {
    pub fn stop_token(&self) -> VolumeCancellation {
        self.inputs.budget.stop.clone()
    }
    pub fn advance(&mut self, blobs: &BlobStore) -> Result<ApplicationReviewReceipt> {
        let service = self.inputs.coordinator;
        if let Some(next) = &self.pending {
            if next.revision == 3 {
                let acknowledged = {
                    let _gate = service.store.dispatch_guard().map_err(persist)?;
                    ledger::ack(service, next)?
                };
                if let Some(saved) = acknowledged {
                    self.record = saved.record.clone();
                    self.pending = None;
                    return saved.receipt(true);
                }
                // Reused before-content and frozen candidate bytes are direct
                // review resources too. Historical ACK above does not require
                // their continued physical presence; a fresh Ready does.
                for reference in next
                    .capture_chunks
                    .iter()
                    .chain(std::iter::once(&next.candidate.frozen_record))
                {
                    self.inputs.budget.check()?;
                    blobs.get(reference).map_err(persist)?;
                }
                // A previous per-put verification is not proof that all planned
                // encrypted bytes still exist at this fresh Ready boundary.
                let decoded =
                    codec::decode(next.plan.as_ref().ok_or_else(invalid)?, blobs, &|| {
                        self.inputs.budget.check()
                    })?;
                if decoded.manifest != *self.sample.manifest() {
                    return Err(invalid());
                }
                self.inputs.budget.check()?;
            }
            let saved = ledger::commit(service, &self.inputs.session, next, &self.inputs.budget)?;
            self.record = saved.record.clone();
            self.pending = None;
            return saved.receipt(true);
        }
        if self.record.revision == 3 {
            let saved = ledger::read(service, &self.record.request)?.ok_or_else(invalid)?;
            return saved.receipt(true);
        }
        self.inputs.budget.check()?;
        if self.record.revision == 1 {
            let plan = codec::encode(
                self.sample.manifest(),
                |p| self.sample.before_xattrs(p),
                &|| self.inputs.budget.check(),
                &mut |_, _, _| Ok(()),
            )?;
            let mut next = self.record.clone();
            next.revision = 2;
            next.plan = Some(plan);
            self.pending = Some(next);
            return self.advance(blobs);
        }
        let plan = self.record.plan.as_ref().ok_or_else(invalid)?;
        let count = plan.ordered_refs().count();
        if self.published < count {
            {
                let _gate = service.store.dispatch_guard().map_err(persist)?;
                registered(
                    service,
                    &self.inputs.session,
                    self.record.request.project_id,
                )?;
                let saved = ledger::read(service, &self.record.request)?.ok_or_else(invalid)?;
                if json(&saved.record)? != json(&self.record)? {
                    return Err(invalid());
                }
            }
            let expected = plan
                .ordered_refs()
                .nth(self.published)
                .ok_or_else(invalid)?
                .clone();
            let mut wrote = false;
            let regenerated = codec::encode(
                self.sample.manifest(),
                |p| self.sample.before_xattrs(p),
                &|| self.inputs.budget.check(),
                &mut |index, bytes, reference| {
                    if index == self.published {
                        if reference != &expected || wrote {
                            return Err(invalid());
                        }
                        self.inputs.budget.check()?;
                        #[cfg(test)]
                        if hooks::FAIL_BEFORE_PUT.replace(false) {
                            return Err(persist("synthetic pre-put failure"));
                        }
                        let actual = blobs.put(bytes).map_err(persist)?;
                        #[cfg(test)]
                        {
                            hooks::PUTS.with(|n| n.set(n.get() + 1));
                            if hooks::STOP_AFTER_PUT.replace(false) {
                                self.inputs.budget.stop.cancel();
                            }
                        }
                        self.inputs.budget.check()?;
                        if actual != expected || blobs.get(&actual).map_err(persist)? != bytes {
                            return Err(invalid());
                        }
                        wrote = true;
                    }
                    Ok(())
                },
            )?;
            if regenerated != *plan || !wrote {
                return Err(invalid());
            }
            self.inputs.budget.check()?;
            self.published += 1;
            return ledger::read(service, &self.record.request)?
                .ok_or_else(invalid)?
                .receipt(false);
        }
        let mut next = self.record.clone();
        next.revision = 3;
        self.pending = Some(next);
        self.advance(blobs)
    }
}
impl SavedApplicationReview {
    pub fn receipt(&self) -> &ApplicationReviewReceipt {
        &self.receipt
    }
    fn authenticate(&self, service: &CoordinatorService, session: &CoreSession) -> Result<()> {
        if session.instance() != self.core_instance || session.generation() != self.core_generation
        {
            return Err(invalid());
        }
        let _gate = service.store.dispatch_guard().map_err(persist)?;
        registered(service, session, self.record.request.project_id)?;
        let saved = ledger::read(service, &self.record.request)?.ok_or_else(invalid)?;
        if json(&saved.record)? != json(&self.record)? {
            return Err(invalid());
        }
        Ok(())
    }
    pub fn page(
        &self,
        service: &CoordinatorService,
        session: &CoreSession,
        after: usize,
    ) -> Result<ApplicationReviewPage> {
        self.authenticate(service, session)?;
        let entries = &self.decoded.manifest.changes;
        if after > entries.len() || (after != 0 && !after.is_multiple_of(PAGE_SIZE)) {
            return Err(invalid());
        }
        let end = after.saturating_add(PAGE_SIZE).min(entries.len());
        Ok(ApplicationReviewPage {
            command_id: self.record.request.command_id,
            manifest_digest: self
                .record
                .plan
                .as_ref()
                .ok_or_else(invalid)?
                .manifest_digest
                .clone(),
            after,
            total_changes: entries.len(),
            changes: entries[after..end].to_vec(),
            next_after: (end < entries.len()).then_some(end),
        })
    }
    pub fn before_xattrs(
        &self,
        service: &CoordinatorService,
        session: &CoreSession,
        index: usize,
        blobs: &BlobStore,
        options: &VolumeOperationOptions,
    ) -> Result<Option<Vec<u8>>> {
        let budget = Budget::new(options, READ_CEILING)?;
        self.authenticate(service, session)?;
        let bytes = codec::read_xattrs(
            self.record.plan.as_ref().ok_or_else(invalid)?,
            &self.decoded,
            index,
            blobs,
            &|| budget.check(),
        )?;
        self.authenticate(service, session)?;
        budget.check()?;
        Ok(bytes)
    }
    pub fn current_inputs_available(
        &self,
        service: &CoordinatorService,
        session: &CoreSession,
    ) -> Result<bool> {
        self.authenticate(service, session)?;
        match current(service, session, &self.record.candidate) {
            Ok(_) => Ok(true),
            Err(e @ Error::Persistence(_)) => Err(e),
            Err(_) => Ok(false),
        }
    }
    pub fn classify_current_checkout(
        &self,
        service: &CoordinatorService,
        session: &CoreSession,
        options: &VolumeOperationOptions,
    ) -> Result<ApplicationRecovery> {
        let budget = Budget::new(options, READ_CEILING)?;
        self.authenticate(service, session)?;
        let result = classify_candidate_application(
            &self.baseline,
            &self.merge,
            &self.decoded.manifest,
            &budget.options()?,
        )
        .map_err(|e| Error::InvalidState(format!("Saved review classification failed: {e}")))?;
        self.authenticate(service, session)?;
        budget.check()?;
        Ok(result)
    }
}

fn candidate_source(
    service: &CoordinatorService,
    session: &CoreSession,
    r: &ApplicationReviewRequest,
) -> Result<IntegrationCandidateReceipt> {
    registered(service, session, r.project_id)?;
    let receipt = authenticated_preparation_source(&service.store, r.project_id, r.candidate_id)?;
    if receipt.record.revision != r.expected_revision
        || receipt.record.merge_digest != r.expected_merge_digest
    {
        return Err(invalid());
    }
    Ok(receipt)
}
fn current(
    service: &CoordinatorService,
    session: &CoreSession,
    record: &IntegrationCandidateRecord,
) -> Result<Vec<ProjectionGuard>> {
    let catalog = service.project_catalog(session)?;
    if catalog.selected_project_id != Some(record.request.selection.expected_project_id) {
        return Err(invalid());
    }
    let team = PlanRegistry::new(&service.store)
        .snapshot(record.request.selection.expected_team_id)?
        .ok_or_else(invalid)?;
    let mut request = record.request.clone();
    request.expected_project_revision = catalog.project_revision;
    request.expected_team_revision = team.revision;
    let (input, mut guards) = current_inputs(service, session, &request)?;
    if input.proofs != record.inputs {
        return Err(invalid());
    }
    root_resource(service, session, &input.capture)?;
    guards.push(ProjectionGuard {
        key: super::ledger::record_key(request.selection.expected_project_id, record.candidate_id),
        expected_revision: 1,
    });
    Ok(guards)
}
fn root_resource(
    service: &CoordinatorService,
    session: &CoreSession,
    capture: &CaptureRecord,
) -> Result<codeswitch_storage::InventoryResource> {
    let catalog = service.project_catalog(session)?;
    let project = catalog
        .projects
        .iter()
        .find(|p| p.id == capture.project_id.to_string())
        .ok_or_else(invalid)?;
    if std::path::Path::new(&project.root_path) != capture.source_root {
        return Err(invalid());
    }
    crate::service::projects::project_inventory(project)
        .resources
        .into_iter()
        .next()
        .ok_or_else(invalid)
}
fn decode_candidate(
    service: &CoordinatorService,
    session: &CoreSession,
    receipt: &IntegrationCandidateReceipt,
    input: &Inputs,
    blobs: &BlobStore,
    budget: &Budget,
) -> Result<ComputedCandidate> {
    budget.check()?;
    let frozen = blobs.get(&receipt.record.frozen_record).map_err(persist)?;
    budget.check()?;
    let parts = compute_retained(
        service,
        session,
        &receipt.record.request,
        input,
        blobs,
        &budget.stop,
    )?;
    if frozen_bytes(&parts.merge, &budget.stop)? != frozen
        || !matches_result(&receipt.record, &parts.merge)
    {
        return Err(invalid());
    }
    budget.check()?;
    Ok(parts)
}
fn correspondence(
    baseline: &Snapshot,
    merge: &SnapshotMerge,
    manifest: &ApplicationManifest,
    budget: &Budget,
) -> Result<()> {
    if manifest.baseline_capture_digest
        != baseline
            .capture_digest_with_cancellation(&budget.stop)
            .map_err(persist)?
        || manifest.merge_digest != merge.digest()
        || manifest.production_authorized
    {
        return Err(invalid());
    }
    let mut old = baseline.files().peekable();
    let mut new = merge.candidate().ok_or_else(invalid)?.files().peekable();
    let mut index = 0usize;
    let mut bytes = 0u64;
    while old.peek().is_some() || new.peek().is_some() {
        budget.check()?;
        let path = match (old.peek(), new.peek()) {
            (Some(a), Some(b)) => a.0.min(b.0),
            (Some(a), None) => a.0,
            (None, Some(b)) => b.0,
            _ => return Err(invalid()),
        };
        let b = if old.peek().is_some_and(|e| e.0 == path) {
            old.next()
        } else {
            None
        };
        let a = if new.peek().is_some_and(|e| e.0 == path) {
            new.next()
        } else {
            None
        };
        if b.map(|e| (e.1, e.2)) == a.map(|e| (e.1, e.2)) {
            continue;
        }
        let change = manifest
            .changes
            .get(index)
            .filter(|c| c.path == path)
            .ok_or_else(invalid)?;
        let fingerprint = |value: Option<(&str, &[u8], bool)>| -> Result<Option<FileFingerprint>> {
            value
                .map(|(_, b, x)| {
                    budget.check()?;
                    let result = FileFingerprint::from_bytes(b, x).map_err(persist)?;
                    budget.check()?;
                    Ok(result)
                })
                .transpose()
        };
        if change.before.as_ref().map(|b| &b.fingerprint) != fingerprint(b)?.as_ref()
            || change.after.as_ref() != fingerprint(a)?.as_ref()
        {
            return Err(invalid());
        }
        bytes = bytes
            .checked_add(b.map_or(0, |e| e.1.len() as u64))
            .ok_or_else(invalid)?;
        index += 1;
    }
    if index != manifest.changes.len() || bytes != manifest.before_image_bytes {
        return Err(invalid());
    }
    budget.check()
}
#[cfg(test)]
mod hooks {
    use std::cell::Cell;
    thread_local! {
        pub(super) static SAMPLES:Cell<usize>=const{Cell::new(0)};
        pub(super) static PUTS:Cell<usize>=const{Cell::new(0)};
        pub(super) static FAIL_BEFORE_PUT:Cell<bool>=const{Cell::new(false)};
        pub(super) static STOP_AFTER_PUT:Cell<bool>=const{Cell::new(false)};
        pub(super) static FAIL_BEFORE_COMMIT:Cell<u64>=const{Cell::new(0)};
        pub(super) static LOSE_ACK:Cell<u64>=const{Cell::new(0)};
    }
}
