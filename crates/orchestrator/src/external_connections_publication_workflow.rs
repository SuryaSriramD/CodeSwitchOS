//! Fixed original publication journal. Live approval and runtime custody are
//! never reconstructed from these authenticated records or remote observations.
use super::{
    broker_journal::digest,
    journal, persistence,
    publication::{self, PublicationPreview},
    publication_checks::{self, PublicationCheckBlocker, RequiredCheckStatus},
    publication_grant::{GrantOwner, PublicationSource, PublicationSourceBinding},
    publication_rest::{
        self, PublicationRemoteObservation, PublicationRestKind, PublicationRestRequest,
    },
    unavailable, Result,
};
use crate::{
    execution::CoreSession,
    integration_check_evidence::{exact_observation_under_dispatch, NativeCheckEvidenceRef},
    integration_checks,
    project_lifecycle::active_project_fence,
    service::CoordinatorService,
};
use codeswitch_storage::{BlobStore, DispatchGuard, ProjectionGuard};
use codeswitch_workspace::{
    source_control::{NativeGitRead, NativePublicationCapture, NativePublicationGitData},
    VolumeCancellation,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    net::SocketAddr,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Binding {
    project: Uuid,
    workflow: Uuid,
    approval: Uuid,
    approval_generation: u64,
    preview_digest: String,
    rest_digest: String,
    git_data_digest: String,
    request_count: usize,
    source: PublicationSourceBinding,
    check: NativeCheckEvidenceRef,
    check_record_digest: String,
    check_evidence_digest: String,
}
#[derive(Clone, Debug, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PublicationWorkflowPhase {
    Approved,
    Intent,
    Observed,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublicationRequestIdentity {
    pub index: usize,
    pub kind: PublicationRestKind,
    pub digest: String,
    pub expected_oid: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    format: u32,
    revision: u64,
    previous_digest: String,
    binding: Binding,
    guards: Vec<ProjectionGuard>,
    phase: PublicationWorkflowPhase,
    request: Option<PublicationRequestIdentity>,
    observation: Option<PublicationRemoteObservation>,
    stopped: bool,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicationWorkflowView {
    pub project: Uuid,
    pub original: Uuid,
    pub approval: Uuid,
    pub revision: u64,
    pub phase: PublicationWorkflowPhase,
    pub preview_digest: String,
    pub rest_digest: String,
    pub git_data_digest: String,
    pub request: Option<PublicationRequestIdentity>,
    pub observation: Option<PublicationRemoteObservation>,
    pub stopped: bool,
}
impl Record {
    fn view(&self) -> PublicationWorkflowView {
        PublicationWorkflowView {
            project: self.binding.project,
            original: self.binding.workflow,
            approval: self.binding.approval,
            revision: self.revision,
            phase: self.phase,
            preview_digest: self.binding.preview_digest.clone(),
            rest_digest: self.binding.rest_digest.clone(),
            git_data_digest: self.binding.git_data_digest.clone(),
            request: self.request.clone(),
            observation: self.observation.clone(),
            stopped: self.stopped,
        }
    }
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicationApprovalPreview {
    pub project: Uuid,
    pub original: Uuid,
    pub approval: Uuid,
    pub preview_digest: String,
    pub rest_digest: String,
    pub git_data_digest: String,
    pub check: NativeCheckEvidenceRef,
    pub digest: String,
}
/// No constructor, Deserialize, historical recovery, caller boolean or fixture
/// issuer. A genuine native issuer must retain candidate and transport custody.
/// Until that implementation exists no publication journal can be armed.
pub struct QualifiedPublicationRuntime {
    core: Weak<CoreSession>,
    original: Uuid,
    approval: Uuid,
    grant_digest: String,
    rest_digest: String,
    peer: SocketAddr,
}
impl QualifiedPublicationRuntime {
    fn matches(&self, source: &PublicationSource, binding: &Binding) -> Result<()> {
        if self
            .core
            .upgrade()
            .is_none_or(|core| !Arc::ptr_eq(&core, &source.core))
            || self.original != binding.workflow
            || self.approval != binding.approval
            || self.grant_digest != binding.source.digest
            || self.rest_digest != binding.rest_digest
            || self.peer.port() != 443
            || !codeswitch_runner::release_dns::public_address(self.peer.ip())
        {
            return Err(unavailable());
        }
        Ok(())
    }
}
#[derive(Clone, Copy)]
pub enum PublicationResponseRoute {
    Submission,
    Reconciliation,
}
/// Response custody will belong to the exact retained native HTTP exchange.
/// Arbitrary renderer bytes and a historical observation cannot construct it.
/// The fixed HTTP driver alone produces it after joining the original exchange.
pub struct NativePublicationResponse {
    original: Uuid,
    approval: Uuid,
    request_digest: String,
    route: PublicationResponseRoute,
    status: u16,
    body: Vec<u8>,
}
/// A freshly persisted intent is a reservation, not proof of transmission. No
/// public request bytes or effect callback can turn this into an HTTP operation.
pub struct NativePublicationIntent {
    view: PublicationWorkflowView,
    request: PublicationRestRequest,
}
impl NativePublicationIntent {
    pub fn view(&self) -> &PublicationWorkflowView {
        &self.view
    }
    pub fn request_digest(&self) -> &str {
        self.request.digest()
    }
}
/// One in-memory owner, created from actual native check/candidate/Git sources.
/// Stored metadata cannot recreate this object, approval acknowledgment, or an
/// uncertain original request. A native driver must retain it before releasing
/// any worker; this module creates no threads and performs no network requests.
pub struct NativePublicationWorkflow {
    source: Arc<PublicationSource>,
    preview: PublicationPreview,
    capture: NativePublicationCapture,
    bundle: NativePublicationGitData,
    binding: Binding,
    approval_digest: String,
    stop: VolumeCancellation,
    created: Instant,
    approval_attempted: bool,
    runtime: Option<QualifiedPublicationRuntime>,
    journal: OriginalJournal,
}
impl NativePublicationWorkflow {
    pub fn prepare(
        grant: &GrantOwner,
        original: Uuid,
        check: NativeCheckEvidenceRef,
        blobs: &BlobStore,
        stop: VolumeCancellation,
    ) -> Result<Self> {
        let source = Arc::new(grant.publication_source()?);
        let binding_source = source.binding()?;
        let project = binding_source.working_copy.project_id;
        if original.is_nil()
            || check.project_id != project
            || !binding_source
                .working_copy
                .working_copy_id
                .starts_with("agent:")
            || stop.is_cancelled()
        {
            return Err(unavailable());
        }
        let inspected = publication_checks::publish(
            &source.service,
            &source.core,
            blobs,
            &stop,
            publication_checks::Selection {
                project,
                original,
                check: &check,
            },
            |value| value,
        )?;
        if inspected.required_check_status != RequiredCheckStatus::Verified
            || !inspected.tree_matches
            || inspected.blockers.iter().any(|b| {
                !matches!(
                    b,
                    PublicationCheckBlocker::PublicationReviewRequired
                        | PublicationCheckBlocker::PublicationApprovalRequired
                        | PublicationCheckBlocker::QualifiedPublicationRuntimeRequired
                )
            })
        {
            return Err(unavailable());
        }
        let gate = source.service.store.dispatch_guard().map_err(persistence)?;
        source.current(&gate)?;
        let preview = publication::read(&source.service, &gate, project, original)?;
        let rest = preview.rest_plan.as_ref().ok_or_else(unavailable)?;
        if preview.content_digest != inspected.preview_digest
            || preview.working_copy != binding_source.working_copy
            || rest.configuration_digest != binding_source.configuration_digest
        {
            return Err(unavailable());
        }
        let record = integration_checks::authenticated_observation(
            &source.service.store,
            check.batch_id,
            0,
        )?
        .ok_or_else(unavailable)?;
        if publication_checks::required_status(record.record()) != RequiredCheckStatus::Verified {
            return Err(unavailable());
        }
        let exact = exact_observation_under_dispatch(
            &source.service,
            &check,
            binding_source.lifecycle_generation,
        )?;
        if digest(&exact)? != digest(&inspected.native_check)?
            || record.record().preparation.source_candidate.candidate_id != inspected.candidate
            || record.record().preparation.source_candidate.merge_digest != inspected.merge_digest
        {
            return Err(unavailable());
        }
        let root = source
            .service
            .verify_working_copy_process_free(&source.core, &preview.working_copy)?;
        let repository = NativeGitRead.open(&root).map_err(persistence)?;
        let capture = NativeGitRead
            .capture_publication(&repository, &preview.snapshot.base_commit)
            .map_err(persistence)?;
        if capture.snapshot() != &preview.snapshot {
            return Err(unavailable());
        }
        let bundle = capture.materialize_git_data().map_err(persistence)?;
        let plan = publication_rest::freeze(&bundle, &preview)?;
        let binding = Binding {
            project,
            workflow: original,
            approval: Uuid::new_v4(),
            approval_generation: 1,
            preview_digest: preview.content_digest.clone(),
            rest_digest: plan.manifest().digest.clone(),
            git_data_digest: plan.manifest().git_data_digest.clone(),
            request_count: plan.request_count(),
            source: binding_source,
            check,
            check_record_digest: digest(record.record())?,
            check_evidence_digest: digest(&exact)?,
        };
        let approval_digest = digest(&("CodeSwitchOS/github-publication-approval/v1", &binding))?;
        drop(gate);
        let owner = Self {
            source,
            preview,
            capture,
            bundle,
            binding,
            approval_digest,
            stop,
            created: Instant::now(),
            approval_attempted: false,
            runtime: None,
            journal: OriginalJournal::default(),
        };
        let gate = owner
            .source
            .service
            .store
            .dispatch_guard()
            .map_err(persistence)?;
        owner.current(&gate)?;
        drop(gate);
        Ok(owner)
    }
    pub fn preview(&self) -> PublicationApprovalPreview {
        PublicationApprovalPreview {
            project: self.binding.project,
            original: self.binding.workflow,
            approval: self.binding.approval,
            preview_digest: self.binding.preview_digest.clone(),
            rest_digest: self.binding.rest_digest.clone(),
            git_data_digest: self.binding.git_data_digest.clone(),
            check: self.binding.check.clone(),
            digest: self.approval_digest.clone(),
        }
    }
    pub fn stop(&self) {
        self.stop.cancel();
    }
    fn current_binding(&self) -> CurrentBinding<'_> {
        CurrentBinding {
            source: &self.source,
            preview: &self.preview,
            capture: &self.capture,
            binding: &self.binding,
            stop: &self.stop,
        }
    }
    fn current(&self, gate: &DispatchGuard<'_>) -> Result<Vec<ProjectionGuard>> {
        self.current_binding().current(gate)
    }
    /// One explicit confirmation of the exact reviewed content and complete
    /// native checks. Losing this commit's reply never recreates approval ACK.
    pub fn approve(&mut self, expected_digest: &str) -> Result<PublicationWorkflowView> {
        self.prepare_approval(expected_digest)?.commit()
    }
    pub fn prepare_approval(
        &mut self,
        expected_digest: &str,
    ) -> Result<NativePublicationApprovalSubmission<'_>> {
        if self.approval_attempted {
            return Err(unavailable());
        }
        self.approval_attempted = true;
        if expected_digest != self.approval_digest
            || self.created.elapsed() > Duration::from_secs(300)
        {
            return Err(unavailable());
        }
        let gate = self
            .source
            .service
            .store
            .dispatch_guard()
            .map_err(persistence)?;
        let guards = self.current(&gate)?;
        let record = Record {
            format: 1,
            revision: 2,
            previous_digest: self.preview.content_digest.clone(),
            binding: self.binding.clone(),
            guards,
            phase: PublicationWorkflowPhase::Approved,
            request: None,
            observation: None,
            stopped: false,
        };
        Ok(NativePublicationApprovalSubmission {
            current: CurrentBinding {
                source: &self.source,
                preview: &self.preview,
                capture: &self.capture,
                binding: &self.binding,
                stop: &self.stop,
            },
            gate,
            journal: &mut self.journal,
            record,
        })
    }
    /// Closed until a genuine native runtime issuer supplies exact live custody.
    /// Historical consent, successful unit tests and an accepting bool cannot.
    pub fn arm(&mut self, runtime: QualifiedPublicationRuntime) -> Result<()> {
        if self.runtime.is_some()
            || self.journal.pending.is_some()
            || self
                .journal
                .last
                .as_ref()
                .is_none_or(|r| r.phase != PublicationWorkflowPhase::Approved)
        {
            return Err(unavailable());
        }
        runtime.matches(&self.source, &self.binding)?;
        let gate = self
            .source
            .service
            .store
            .dispatch_guard()
            .map_err(persistence)?;
        self.current(&gate)?;
        self.journal.observe_last(&self.source.service, &gate)?;
        self.runtime = Some(runtime);
        Ok(())
    }
    /// Reserve exactly the next request before an effect. An uncertain or
    /// conflicting original cannot reach this transition, even after restart.
    pub fn claim_next(&mut self) -> Result<NativePublicationIntent> {
        let source = Arc::clone(&self.source);
        let gate = source.service.store.dispatch_guard().map_err(persistence)?;
        self.claim_next_under_dispatch(&gate)
    }
    fn claim_next_under_dispatch(
        &mut self,
        gate: &DispatchGuard<'_>,
    ) -> Result<NativePublicationIntent> {
        let runtime = self.runtime.as_ref().ok_or_else(unavailable)?;
        runtime.matches(&self.source, &self.binding)?;
        let index = self.journal.next_index()?;
        if index >= self.binding.request_count {
            return Err(unavailable());
        }
        let request = publication_rest::frozen_request(&self.bundle, &self.preview, index)?;
        let guards = self.current(gate)?;
        self.journal.observe_last(&self.source.service, gate)?;
        runtime.matches(&self.source, &self.binding)?;
        let last = self.journal.last.as_ref().ok_or_else(unavailable)?;
        let record = Record {
            format: 1,
            revision: last.revision.checked_add(1).ok_or_else(unavailable)?,
            previous_digest: digest(last)?,
            binding: self.binding.clone(),
            guards,
            phase: PublicationWorkflowPhase::Intent,
            request: Some(PublicationRequestIdentity {
                index,
                kind: request.kind(),
                digest: request.digest().into(),
                expected_oid: request.expected_oid().into(),
            }),
            observation: None,
            stopped: false,
        };
        let view = self.journal.write(&self.source.service, gate, record)?;
        Ok(NativePublicationIntent { view, request })
    }
    /// Exact retained transport response only. Observing an empty lookup is not
    /// permission to recreate or retry the prior request.
    pub fn observe_response(
        &mut self,
        response: &NativePublicationResponse,
    ) -> Result<PublicationWorkflowView> {
        self.runtime
            .as_ref()
            .ok_or_else(unavailable)?
            .matches(&self.source, &self.binding)?;
        let last = self.journal.last.as_ref().ok_or_else(unavailable)?;
        let selected = last.request.as_ref().ok_or_else(unavailable)?;
        if response.original != self.binding.workflow
            || response.approval != self.binding.approval
            || response.request_digest != selected.digest
        {
            return Err(unavailable());
        }
        let request =
            publication_rest::frozen_request(&self.bundle, &self.preview, selected.index)?;
        let observation = if selected.kind == PublicationRestKind::DraftPullRequest {
            let plan = publication_rest::freeze(&self.bundle, &self.preview)?;
            match response.route {
                PublicationResponseRoute::Submission => {
                    plan.observe_created_pull_request(response.status, &response.body)?
                }
                PublicationResponseRoute::Reconciliation => {
                    plan.observe_pull_requests(response.status, &response.body)?
                }
            }
        } else {
            request.observe_object_or_ref(response.status, &response.body)?
        };
        let gate = self
            .source
            .service
            .store
            .dispatch_guard()
            .map_err(persistence)?;
        let guards = self.current(&gate)?;
        self.journal
            .observation(&self.source.service, &gate, guards, observation, false)
    }
    /// Negative settlement only: exact old provenance plus current Core and
    /// lifecycle fence. It remains available after consent/policy revocation.
    pub fn record_uncertain_stop(&mut self) -> Result<PublicationWorkflowView> {
        self.stop.cancel();
        let gate = self
            .source
            .service
            .store
            .dispatch_guard()
            .map_err(persistence)?;
        let guards = self.source.negative_guards(&gate)?;
        self.journal.observation(
            &self.source.service,
            &gate,
            guards,
            PublicationRemoteObservation::Unresolved,
            true,
        )
    }
    pub fn inspect_original_write(&self) -> Result<PublicationWorkflowView> {
        let gate = self
            .source
            .service
            .store
            .dispatch_guard()
            .map_err(persistence)?;
        self.source.negative_guards(&gate)?;
        let selected = self
            .journal
            .pending
            .as_ref()
            .or(self.journal.last.as_ref())
            .ok_or_else(unavailable)?;
        let record = read(
            &self.source.service,
            &gate,
            self.binding.project,
            self.binding.workflow,
            selected.revision,
        )?;
        if record != *selected {
            return Err(unavailable());
        }
        Ok(record.view())
    }
}

struct CurrentBinding<'a> {
    source: &'a PublicationSource,
    preview: &'a PublicationPreview,
    capture: &'a NativePublicationCapture,
    binding: &'a Binding,
    stop: &'a VolumeCancellation,
}
impl CurrentBinding<'_> {
    fn current(&self, gate: &DispatchGuard<'_>) -> Result<Vec<ProjectionGuard>> {
        if self.stop.is_cancelled() {
            return Err(unavailable());
        }
        let guards = self.source.current(gate)?;
        publication::require_current_lifecycle(
            &self.source.service,
            gate,
            self.binding.project,
            self.binding.workflow,
            self.binding.source.lifecycle_generation,
        )?;
        if self.source.binding()? != self.binding.source
            || publication::read(
                &self.source.service,
                gate,
                self.binding.project,
                self.binding.workflow,
            )? != *self.preview
        {
            return Err(unavailable());
        }
        let exact = exact_observation_under_dispatch(
            &self.source.service,
            &self.binding.check,
            self.binding.source.lifecycle_generation,
        )?;
        let record = integration_checks::authenticated_observation(
            &self.source.service.store,
            self.binding.check.batch_id,
            0,
        )?
        .ok_or_else(unavailable)?;
        if digest(&exact)? != self.binding.check_evidence_digest
            || digest(record.record())? != self.binding.check_record_digest
            || publication_checks::required_status(record.record()) != RequiredCheckStatus::Verified
        {
            return Err(unavailable());
        }
        self.source
            .service
            .verify_working_copy_process_free(&self.source.core, &self.preview.working_copy)?;
        self.capture.revalidate().map_err(persistence)?;
        if self.stop.is_cancelled() {
            return Err(unavailable());
        }
        Ok(guards)
    }
}
/// Held real Store guard; desktop checks its exact resource owner using the
/// nonblocking activity ledger before the fixed commit. No generic callback.
pub struct NativePublicationApprovalSubmission<'a> {
    current: CurrentBinding<'a>,
    gate: DispatchGuard<'a>,
    journal: &'a mut OriginalJournal,
    record: Record,
}
impl NativePublicationApprovalSubmission<'_> {
    pub fn commit(self) -> Result<PublicationWorkflowView> {
        if self.current.current(&self.gate)? != self.record.guards {
            return Err(unavailable());
        }
        self.journal
            .write(&self.current.source.service, &self.gate, self.record)
    }
}

#[derive(Default)]
struct OriginalJournal {
    last: Option<Record>,
    pending: Option<Record>,
}
impl OriginalJournal {
    fn write(
        &mut self,
        service: &CoordinatorService,
        gate: &DispatchGuard<'_>,
        record: Record,
    ) -> Result<PublicationWorkflowView> {
        if self.pending.is_some() {
            return Err(unavailable());
        }
        valid(&record)?;
        if let Some(last) = &self.last {
            transition(last, &record)?;
        } else if record.revision != 2 {
            return Err(unavailable());
        }
        // Retain the attempted exact recipe before persistence. An Err or lost
        // ACK never permits this owner to create another write or dispatch.
        self.pending = Some(record);
        let attempted = self.pending.as_ref().ok_or_else(unavailable)?;
        let result = service
            .store
            .commit_with_inventory_with_dispatch(
                gate,
                &publication::key(attempted.binding.project, attempted.binding.workflow),
                attempted.revision - 1,
                &publication::command(attempted.binding.workflow, attempted.revision),
                &value(attempted)?,
                &[],
                &[],
                &attempted.guards,
                &publication::inventory(attempted.binding.project),
            )
            .map_err(persistence)?;
        if result.duplicate || result.revision != attempted.revision {
            return Err(unavailable());
        }
        let view = attempted.view();
        self.last = self.pending.take();
        Ok(view)
    }
    fn observe_last(&self, service: &CoordinatorService, gate: &DispatchGuard<'_>) -> Result<()> {
        if self.pending.is_some() {
            return Err(unavailable());
        }
        let last = self.last.as_ref().ok_or_else(unavailable)?;
        if read(
            service,
            gate,
            last.binding.project,
            last.binding.workflow,
            last.revision,
        )? != *last
        {
            return Err(unavailable());
        }
        Ok(())
    }
    fn next_index(&self) -> Result<usize> {
        if self.pending.is_some() {
            return Err(unavailable());
        }
        let last = self.last.as_ref().ok_or_else(unavailable)?;
        if last.stopped {
            return Err(unavailable());
        }
        match last.phase {
            PublicationWorkflowPhase::Approved => Ok(0),
            PublicationWorkflowPhase::Observed if successful(last) => last
                .request
                .as_ref()
                .ok_or_else(unavailable)?
                .index
                .checked_add(1)
                .ok_or_else(unavailable),
            _ => Err(unavailable()),
        }
    }
    fn observation(
        &mut self,
        service: &CoordinatorService,
        gate: &DispatchGuard<'_>,
        guards: Vec<ProjectionGuard>,
        observation: PublicationRemoteObservation,
        stopped: bool,
    ) -> Result<PublicationWorkflowView> {
        self.observe_last(service, gate)?;
        let last = self.last.as_ref().ok_or_else(unavailable)?;
        let record = Record {
            format: 1,
            revision: last.revision.checked_add(1).ok_or_else(unavailable)?,
            previous_digest: digest(last)?,
            binding: last.binding.clone(),
            guards,
            phase: PublicationWorkflowPhase::Observed,
            request: last.request.clone(),
            observation: Some(observation),
            stopped: last.stopped || stopped,
        };
        self.write(service, gate, record)
    }
}
fn hash(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn valid(record: &Record) -> Result<()> {
    let b = &record.binding;
    if record.format != 1
        || record.revision < 2
        || b.project.is_nil()
        || b.workflow.is_nil()
        || b.approval.get_version_num() != 4
        || b.approval_generation != 1
        || b.source.working_copy.project_id != b.project
        || b.check.project_id != b.project
        || b.source.generation == 0
        || b.source.consent.is_nil()
        || b.source.setup.is_nil()
        || !(3..=22114).contains(&b.request_count)
        || record.guards.is_empty()
        || record.guards.len() > 24
        || record.guards.windows(2).any(|w| w[0].key >= w[1].key)
        || [
            &record.previous_digest,
            &b.preview_digest,
            &b.rest_digest,
            &b.git_data_digest,
            &b.source.digest,
            &b.source.configuration_digest,
            &b.check_record_digest,
            &b.check_evidence_digest,
        ]
        .iter()
        .any(|s| !hash(s, 64))
    {
        return Err(unavailable());
    }
    if record.revision == 2 {
        if record.phase != PublicationWorkflowPhase::Approved
            || record.request.is_some()
            || record.observation.is_some()
            || record.stopped
            || record.previous_digest != b.preview_digest
        {
            return Err(unavailable());
        }
    } else {
        if record.phase == PublicationWorkflowPhase::Approved {
            return Err(unavailable());
        }
        if let Some(request) = &record.request {
            if request.index >= b.request_count
                || !hash(&request.digest, 64)
                || !hash(&request.expected_oid, 40)
                || (request.index == b.request_count - 2)
                    != (request.kind == PublicationRestKind::NewBranch)
                || (request.index == b.request_count - 1)
                    != (request.kind == PublicationRestKind::DraftPullRequest)
            {
                return Err(unavailable());
            }
        } else if !(record.phase == PublicationWorkflowPhase::Observed
            && record.stopped
            && record.observation == Some(PublicationRemoteObservation::Unresolved))
        {
            return Err(unavailable());
        }
        match record.phase {
            PublicationWorkflowPhase::Intent if record.observation.is_some() || record.stopped => {
                return Err(unavailable())
            }
            PublicationWorkflowPhase::Observed if record.observation.is_none() => {
                return Err(unavailable())
            }
            _ => {}
        }
        if let Some(observation) = &record.observation {
            match observation {
                PublicationRemoteObservation::Object { oid } => {
                    if record.request.as_ref().is_none_or(|r| {
                        r.expected_oid != *oid
                            || !matches!(
                                r.kind,
                                PublicationRestKind::Blob
                                    | PublicationRestKind::Tree
                                    | PublicationRestKind::Commit
                            )
                    }) {
                        return Err(unavailable());
                    }
                }
                PublicationRemoteObservation::Branch { oid } => {
                    if record.request.as_ref().is_none_or(|r| {
                        r.expected_oid != *oid || r.kind != PublicationRestKind::NewBranch
                    }) {
                        return Err(unavailable());
                    }
                }
                PublicationRemoteObservation::PullRequest { number, .. } => {
                    if *number == 0
                        || *number > i32::MAX as u64
                        || record
                            .request
                            .as_ref()
                            .is_none_or(|r| r.kind != PublicationRestKind::DraftPullRequest)
                    {
                        return Err(unavailable());
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}
fn successful(record: &Record) -> bool {
    record.phase == PublicationWorkflowPhase::Observed
        && matches!(
            record.observation,
            Some(
                PublicationRemoteObservation::Object { .. }
                    | PublicationRemoteObservation::Branch { .. }
                    | PublicationRemoteObservation::PullRequest { .. }
            )
        )
}
fn transition(previous: &Record, next: &Record) -> Result<()> {
    valid(previous)?;
    valid(next)?;
    if next.binding != previous.binding
        || next.revision != previous.revision.checked_add(1).ok_or_else(unavailable)?
        || next.previous_digest != digest(previous)?
        || (previous.stopped && !next.stopped)
    {
        return Err(unavailable());
    }
    use PublicationWorkflowPhase::*;
    let okay = match (previous.phase, next.phase) {
        (Approved, Intent) => next.request.as_ref().is_some_and(|r| r.index == 0),
        (Approved, Observed) => {
            next.stopped
                && next.request.is_none()
                && next.observation == Some(PublicationRemoteObservation::Unresolved)
        }
        (Intent, Observed) => next.request == previous.request,
        (Observed, Observed) => {
            previous.observation == Some(PublicationRemoteObservation::Unresolved)
                && next.request == previous.request
        }
        (Observed, Intent) => {
            !previous.stopped
                && successful(previous)
                && next
                    .request
                    .as_ref()
                    .zip(previous.request.as_ref())
                    .is_some_and(|(n, p)| n.index == p.index + 1)
        }
        _ => false,
    };
    if !okay {
        return Err(unavailable());
    }
    Ok(())
}
fn value(record: &Record) -> Result<Value> {
    let bytes = serde_json::to_vec(record).map_err(persistence)?;
    if bytes.len() > 64 * 1024 {
        return Err(unavailable());
    }
    serde_json::from_slice(&bytes).map_err(persistence)
}
fn exact(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    project: Uuid,
    original: Uuid,
    revision: u64,
) -> Result<Record> {
    if revision < 2 {
        return Err(unavailable());
    }
    let key = publication::key(project, original);
    let command = publication::command(original, revision);
    let proof = service
        .store
        .authenticated_command_projection(&key, &command)
        .map_err(persistence)?
        .ok_or_else(unavailable)?;
    let record: Record = serde_json::from_value(proof.projection.clone()).map_err(persistence)?;
    valid(&record)?;
    if record.binding.project != project
        || record.binding.workflow != original
        || record.revision != revision
        || proof.result.revision != revision
        || proof.ownership != publication::inventory(project).primary.ownership
    {
        return Err(unavailable());
    }
    service
        .store
        .observe_inventoried_commit_with_dispatch(
            gate,
            &key,
            revision - 1,
            &command,
            &value(&record)?,
            &[],
            &record.guards,
            &publication::inventory(project),
        )
        .map_err(persistence)?;
    Ok(record)
}
fn read(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    project: Uuid,
    original: Uuid,
    revision: u64,
) -> Result<Record> {
    let preview = publication::read(service, gate, project, original)?;
    let record = exact(service, gate, project, original, revision)?;
    let rest = preview.rest_plan.as_ref().ok_or_else(unavailable)?;
    if record.binding.preview_digest != preview.content_digest
        || record.binding.rest_digest != rest.digest
        || record.binding.git_data_digest != rest.git_data_digest
        || record.binding.request_count != rest.object_requests + 2
        || record.binding.source.configuration_digest != rest.configuration_digest
        || record.binding.source.working_copy != preview.working_copy
    {
        return Err(unavailable());
    }
    if revision > 2 {
        let approved = exact(service, gate, project, original, 2)?;
        if approved.binding != record.binding {
            return Err(unavailable());
        }
        let previous = if revision == 3 {
            approved
        } else {
            exact(service, gate, project, original, revision - 1)?
        };
        transition(&previous, &record)?;
    }
    Ok(record)
}
impl CoordinatorService {
    /// Exact bounded historical read. The callback only publishes a retained
    /// response slot; it must not wait, reenter Store, or perform an effect.
    pub fn publish_github_publication_record<T>(
        &self,
        core: &CoreSession,
        project: Uuid,
        original: Uuid,
        revision: u64,
        publish: impl FnOnce(PublicationWorkflowView) -> T,
    ) -> Result<T> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        journal::current_core(self, &gate, core)?;
        let catalog = self.project_catalog(core)?;
        if !catalog.projects.iter().any(|p| p.id == project.to_string()) {
            return Err(unavailable());
        }
        let lifecycle = active_project_fence(&self.store, project)?;
        let record = read(self, &gate, project, original, revision)?;
        if record.binding.source.lifecycle_generation != lifecycle.generation {
            return Err(unavailable());
        }
        Ok(publish(record.view()))
    }
}

#[cfg(test)]
#[path = "external_connections_publication_workflow_tests.rs"]
mod tests;

#[path = "external_connections_publication_http.rs"]
pub(super) mod http;
pub use http::{
    NativePublicationCustody, NativePublicationDispatch, NativePublicationWorker,
    PublicationHttpOwner, PublicationHttpRoute, PublicationStop,
};
