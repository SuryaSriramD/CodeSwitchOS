//! Actual bounded original-checkout preview. No filesystem/Store mutation,
//! check result, review consent, writer reservation or application is created.
use super::*;
use codeswitch_workspace::{
    observe_candidate_destination, CandidateDestinationObservation, VolumeOperationOptions,
};
pub use codeswitch_workspace::{
    CandidateDestinationChange as IntegrationDestinationChange,
    CandidateDestinationEntry as IntegrationDestinationEntry,
    CandidateDestinationIndexEntry as IntegrationDestinationIndexEntry,
    CandidateDestinationIssue as IntegrationDestinationIssue,
    CandidateDestinationKind as IntegrationDestinationKind,
    CandidateDestinationLimits as IntegrationDestinationLimits,
};
use std::time::{Duration, Instant};
const PAGE_BYTES: usize = 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(30);
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IntegrationDestinationRequest {
    pub project_id: Uuid,
    pub candidate_id: Uuid,
    pub expected_revision: u64,
    pub expected_merge_digest: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum IntegrationDestinationBlocker {
    CurrentInputsUnavailable,
    HeadChanged,
    IndexConflicts,
    AffectedPathsNeedReview,
    CompleteChecksUnavailable,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationDestinationSummary {
    pub version: u32,
    pub request: IntegrationDestinationRequest,
    pub candidate_source: CheckSource,
    pub observation_digest: String,
    pub candidate_content_digest: String,
    pub total_paths: usize,
    pub issue_paths: usize,
    pub source_head: Option<String>,
    pub observed_head: Option<String>,
    pub head_changed: bool,
    pub index_hash: Option<String>,
    pub index_entry_count: usize,
    pub index_conflict_path_count: usize,
    pub index_compared_to_capture: bool,
    pub coverage: &'static str,
    pub limits: IntegrationDestinationLimits,
    pub current_inputs_at_observation: bool,
    pub blockers: Vec<IntegrationDestinationBlocker>,
    pub preview_only: bool,
    pub atomic: bool,
    pub execution_available: bool,
    pub application_available: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationDestinationPage {
    pub project_id: Uuid,
    pub candidate_id: Uuid,
    pub merge_digest: String,
    pub observation_digest: String,
    pub after: usize,
    pub total_paths: usize,
    pub entries: Vec<IntegrationDestinationEntry>,
    pub next_after: Option<usize>,
}
/// Original immutable sampled data, never an execution/approval owner. One
/// broker may retain one sample; a page never silently re-observes source files.
pub struct AuthenticatedIntegrationDestination {
    request: IntegrationDestinationRequest,
    receipt: IntegrationCandidateReceipt,
    observed: CandidateDestinationObservation,
    summary: IntegrationDestinationSummary,
    core_instance: Uuid,
    core_generation: u64,
    stop: VolumeCancellation,
}
struct Deadline(Option<std::sync::mpsc::SyncSender<()>>);
impl Deadline {
    fn new(stop: &VolumeCancellation) -> Result<Self> {
        let (send, recv) = std::sync::mpsc::sync_channel(0);
        let stop = stop.clone();
        std::thread::Builder::new()
            .name("destination-preview-deadline".into())
            .spawn(move || {
                if matches!(
                    recv.recv_timeout(DEADLINE),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                ) {
                    stop.cancel();
                }
            })
            .map_err(persist)?;
        Ok(Self(Some(send)))
    }
}
impl Drop for Deadline {
    fn drop(&mut self) {
        self.0.take();
    }
}
impl IntegrationCandidates<'_> {
    pub fn observe_destination(
        &self,
        session: &CoreSession,
        request: &IntegrationDestinationRequest,
        blobs: &BlobStore,
        stop: &VolumeCancellation,
    ) -> Result<AuthenticatedIntegrationDestination> {
        if request.project_id.is_nil()
            || request.candidate_id.is_nil()
            || request.expected_revision != 1
            || !hash(&request.expected_merge_digest)
        {
            return Err(invalid());
        }
        checkpoint(stop)?;
        let started = Instant::now();
        let _deadline = Deadline::new(stop)?;
        let (receipt, inputs) = {
            let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
            registered(self.coordinator, session, request.project_id)?;
            read_index(&self.coordinator.store, request.project_id)?;
            let receipt = read_record(
                &self.coordinator.store,
                request.project_id,
                request.candidate_id,
            )?
            .ok_or_else(invalid)?;
            if receipt.record.revision != request.expected_revision
                || receipt.record.merge_digest != request.expected_merge_digest
                || receipt.record.outcome != IntegrationCandidateOutcome::Clean
            {
                return Err(invalid());
            }
            let inputs = historical_inputs(self.coordinator, &receipt.record)?;
            source_path(self.coordinator, session, &inputs.capture)?;
            (receipt, inputs)
        };
        let frozen = blobs.get(&receipt.record.frozen_record).map_err(persist)?;
        let ComputedCandidate {
            baseline, merge, ..
        } = compute_retained(
            self.coordinator,
            session,
            &receipt.record.request,
            &inputs,
            blobs,
            stop,
        )?;
        if frozen_bytes(&merge, stop)? != frozen || !matches_result(&receipt.record, &merge) {
            return Err(invalid());
        }
        checkpoint(stop)?;
        let remaining = DEADLINE
            .checked_sub(started.elapsed())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| {
                stop.cancel();
                invalid()
            })?;
        let observed = observe_candidate_destination(
            &baseline,
            &merge,
            &VolumeOperationOptions {
                timeout: remaining,
                cancellation: stop.clone(),
                ..VolumeOperationOptions::default()
            },
        )
        .map_err(|e| {
            Error::InvalidState(format!("Destination preview could not be completed: {e}"))
        })?;
        #[cfg(test)]
        destination_hooks::after_observation();
        let current = {
            let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
            authenticate(self.coordinator, session, request, &receipt)?;
            source_path(self.coordinator, session, &inputs.capture)?;
            current_eligibility(self.coordinator, session, &receipt.record)?
        };
        checkpoint(stop)?;
        if started.elapsed() >= DEADLINE {
            stop.cancel();
            return Err(invalid());
        }
        let record = observed.record();
        let issue_paths = record
            .entries
            .iter()
            .filter(|e| !e.issues.is_empty())
            .count();
        let mut blockers = vec![];
        if !current {
            blockers.push(IntegrationDestinationBlocker::CurrentInputsUnavailable);
        }
        if record.head_changed {
            blockers.push(IntegrationDestinationBlocker::HeadChanged);
        }
        if record.index_conflict_path_count != 0 {
            blockers.push(IntegrationDestinationBlocker::IndexConflicts);
        }
        if issue_paths != 0 {
            blockers.push(IntegrationDestinationBlocker::AffectedPathsNeedReview);
        }
        blockers.push(IntegrationDestinationBlocker::CompleteChecksUnavailable);
        let observation_digest = digest(&(
            "integrationDestinationV1",
            request,
            &receipt.record,
            &receipt.source,
            observed.digest(),
            current,
            session.instance(),
            session.generation(),
        ))?;
        let summary = IntegrationDestinationSummary {
            version: 1,
            request: request.clone(),
            candidate_source: receipt.source.clone(),
            observation_digest,
            candidate_content_digest: receipt
                .record
                .candidate
                .as_ref()
                .ok_or_else(invalid)?
                .content_digest
                .clone(),
            total_paths: record.entries.len(),
            issue_paths,
            source_head: record.source_head.clone(),
            observed_head: record.observed_head.clone(),
            head_changed: record.head_changed,
            index_hash: record.index_hash.clone(),
            index_entry_count: record.index_entry_count,
            index_conflict_path_count: record.index_conflict_path_count,
            index_compared_to_capture: false,
            coverage: "affectedPathsAndIndex",
            limits: record.limits.clone(),
            current_inputs_at_observation: current,
            blockers,
            preview_only: true,
            atomic: false,
            execution_available: false,
            application_available: false,
        };
        let result = AuthenticatedIntegrationDestination {
            request: request.clone(),
            receipt,
            observed,
            summary,
            core_instance: session.instance(),
            core_generation: session.generation(),
            stop: stop.clone(),
        };
        self.verify_destination(session, &result, &result.summary.observation_digest)?;
        Ok(result)
    }
    pub fn destination_summary(
        &self,
        session: &CoreSession,
        preview: &AuthenticatedIntegrationDestination,
    ) -> Result<IntegrationDestinationSummary> {
        self.verify_destination(session, preview, &preview.summary.observation_digest)?;
        Ok(preview.summary.clone())
    }
    pub fn destination_page(
        &self,
        session: &CoreSession,
        preview: &AuthenticatedIntegrationDestination,
        expected_digest: &str,
        after: usize,
        limit: usize,
    ) -> Result<IntegrationDestinationPage> {
        if !(1..=64).contains(&limit) || after > preview.observed.record().entries.len() {
            return Err(invalid());
        }
        self.verify_destination(session, preview, expected_digest)?;
        let entries = &preview.observed.record().entries;
        let mut end = after;
        let mut bytes = 0usize;
        for entry in entries.iter().skip(after).take(limit) {
            checkpoint(&preview.stop)?;
            let size = serde_json::to_vec(entry).map_err(persist)?.len();
            if bytes
                .checked_add(size + 1)
                .is_none_or(|n| n > PAGE_BYTES - 1024)
            {
                if end == after {
                    return Err(invalid());
                }
                break;
            }
            bytes += size + 1;
            end += 1;
        }
        let page = IntegrationDestinationPage {
            project_id: preview.request.project_id,
            candidate_id: preview.request.candidate_id,
            merge_digest: preview.request.expected_merge_digest.clone(),
            observation_digest: expected_digest.into(),
            after,
            total_paths: entries.len(),
            entries: entries[after..end].to_vec(),
            next_after: (end < entries.len()).then_some(end),
        };
        if serde_json::to_vec(&page).map_err(persist)?.len() > PAGE_BYTES {
            return Err(invalid());
        }
        self.verify_destination(session, preview, expected_digest)?;
        Ok(page)
    }
    fn verify_destination(
        &self,
        session: &CoreSession,
        preview: &AuthenticatedIntegrationDestination,
        expected: &str,
    ) -> Result<()> {
        if !hash(expected)
            || expected != preview.summary.observation_digest
            || session.instance() != preview.core_instance
            || session.generation() != preview.core_generation
        {
            return Err(invalid());
        }
        checkpoint(&preview.stop)?;
        let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
        authenticate(
            self.coordinator,
            session,
            &preview.request,
            &preview.receipt,
        )?;
        checkpoint(&preview.stop)
    }
}
fn authenticate(
    service: &CoordinatorService,
    session: &CoreSession,
    request: &IntegrationDestinationRequest,
    receipt: &IntegrationCandidateReceipt,
) -> Result<()> {
    registered(service, session, request.project_id)?;
    read_index(&service.store, request.project_id)?;
    let current = read_record(&service.store, request.project_id, request.candidate_id)?
        .ok_or_else(invalid)?;
    let inputs = historical_inputs(service, &current.record)?;
    source_path(service, session, &inputs.capture)?;
    if json(&current.record)? != json(&receipt.record)?
        || json(&current.source)? != json(&receipt.source)?
    {
        return Err(invalid());
    }
    Ok(())
}
fn source_path(
    service: &CoordinatorService,
    session: &CoreSession,
    capture: &CaptureRecord,
) -> Result<()> {
    let catalog = service.project_catalog(session)?;
    let project = catalog
        .projects
        .iter()
        .find(|p| p.id == capture.project_id.to_string())
        .ok_or_else(invalid)?;
    if std::path::Path::new(&project.root_path) != capture.source_root {
        return Err(invalid());
    }
    Ok(())
}
fn current_eligibility(
    service: &CoordinatorService,
    session: &CoreSession,
    record: &IntegrationCandidateRecord,
) -> Result<bool> {
    let catalog = service.project_catalog(session)?;
    if catalog.selected_project_id != Some(record.request.selection.expected_project_id) {
        return Ok(false);
    }
    let Some(team) =
        PlanRegistry::new(&service.store).snapshot(record.request.selection.expected_team_id)?
    else {
        return Ok(false);
    };
    let mut request = record.request.clone();
    request.expected_project_revision = catalog.project_revision;
    request.expected_team_revision = team.revision;
    match current_inputs(service, session, &request) {
        Ok((inputs, _)) => Ok(inputs.proofs == record.inputs),
        Err(e @ Error::Persistence(_)) => Err(e),
        Err(_) => Ok(false),
    }
}
#[cfg(test)]
pub(crate) mod destination_hooks {
    use std::cell::RefCell;
    thread_local! {pub static AFTER:RefCell<Option<Box<dyn FnOnce()>>>=const{RefCell::new(None)};}
    pub(super) fn after_observation() {
        AFTER.with_borrow_mut(|h| {
            if let Some(h) = h.take() {
                h();
            }
        });
    }
}
