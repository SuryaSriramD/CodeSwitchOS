//! Immutable, unevaluated project learning proposals from an explicit User boundary.
//! This module has no provider, process, evaluation, promotion or context-injection path.
use crate::{
    execution::{self, CoreSession, ExecutionAuthority},
    service::{CoordinatorService, PROJECTION_KEY},
    skills::{PreparedSkillImport, SkillScope},
    Error, Result,
};
use codeswitch_storage::{BlobRef, BlobStore, ProjectionGuard, Store};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
};
use uuid::Uuid;
#[path = "learning_types.rs"]
mod types;
pub use types::*;
#[path = "learning_evidence.rs"]
mod evidence;
#[path = "learning_native_evidence.rs"]
pub(crate) mod native;
pub use native::{LearningNativeObservation, LearningNativePin};
#[path = "learning_native_checkpoint.rs"]
mod checkpoint;
pub use checkpoint::{LearningCheckpointReference, NativeCheckpointEvidenceCodec};
#[path = "learning_context_source.rs"]
pub(crate) mod context_source;
#[path = "learning_export.rs"]
pub(crate) mod export;
#[path = "learning_ledger.rs"]
mod ledger;
#[path = "learning_memory.rs"]
pub mod memory;
pub use context_source::{LearningContextCandidateSource, LearningContextEvidenceSource};
const MAX_REV: u64 = 9_007_199_254_740_991;
const METADATA_BYTES: usize = 256 * 1024;

pub struct LearningProposals<'a> {
    service: &'a CoordinatorService,
}
impl CoordinatorService {
    pub fn learning(&self) -> LearningProposals<'_> {
        LearningProposals { service: self }
    }
}
/// Original data only; never deserialized or restored from historical receipts.
pub struct PreparedLearningProposal {
    view: LearningPreview,
    scope: LearningScope,
    bytes: Vec<u8>,
    bundle: Option<Vec<u8>>,
    evidence: Vec<evidence::Retained>,
    baseline: Option<evidence::Retained>,
    lifecycle: crate::project_lifecycle::ActiveProjectFence,
}
impl PreparedLearningProposal {
    pub fn view(&self) -> LearningPreview {
        self.view.clone()
    }
}
impl LearningProposals<'_> {
    pub fn prepare_user(
        &self,
        session: &CoreSession,
        draft: &LearningDraft,
        skill: Option<&PreparedSkillImport>,
        blobs: &BlobStore,
    ) -> Result<PreparedLearningProposal> {
        validate_draft(draft)?;
        let (resolved, baseline, prior, lifecycle) = {
            let _gate = self.service.store.dispatch_guard().map_err(persist)?;
            let read_budget = draft
                .evidence
                .iter()
                .any(|e| matches!(e, LearningEvidenceRequest::NativeObservation { .. }))
                .then(|| self.service.store.evidence_read_budget(&_gate))
                .transpose()
                .map_err(persist)?;
            selected(self.service, session, &draft.scope)?;
            let lifecycle = crate::project_lifecycle::active_project_fence(
                &self.service.store,
                draft.scope.expected_project_id,
            )?;
            let prior = ledger::read_head(
                &self.service.store,
                draft.scope.expected_project_id,
                draft.proposal_id,
            )?;
            check_prior(
                prior.as_ref(),
                draft.expected_version,
                draft.previous.as_ref(),
            )?;
            let resolved = draft
                .evidence
                .iter()
                .map(|r| {
                    evidence::resolve(
                        self.service,
                        &_gate,
                        session,
                        blobs,
                        draft.scope.expected_project_id,
                        r,
                    )
                })
                .collect::<Result<Vec<_>>>()?;
            let baseline = match &draft.content {
                LearningContent::SkillPatch { baseline, .. } => Some(evidence::resolve(
                    self.service,
                    &_gate,
                    session,
                    blobs,
                    draft.scope.expected_project_id,
                    &LearningEvidenceRequest::SkillVersion {
                        reference: baseline.clone(),
                    },
                )?),
                _ => None,
            };
            if let Some(budget) = read_budget {
                budget.check().map_err(persist)?;
            }
            (resolved, baseline, prior, lifecycle)
        };
        for e in resolved.iter().chain(baseline.iter()) {
            e.authenticate_bytes(blobs)?;
        }
        let bundle = match skill_reference(&draft.content) {
            Some(reference) => Some(
                crate::skills::learning::prepared(
                    skill.ok_or_else(invalid)?,
                    session,
                    &SkillScope {
                        expected_project_id: draft.scope.expected_project_id,
                        expected_project_revision: draft.scope.expected_project_revision,
                    },
                    reference,
                )?
                .to_vec(),
            ),
            None => {
                if skill.is_some() {
                    return Err(invalid());
                }
                None
            }
        };
        let candidate = LearningCandidate {
            project_id: draft.scope.expected_project_id,
            proposal_id: draft.proposal_id,
            version: draft.expected_version + 1,
            previous: draft.previous.clone(),
            title: draft.title.clone(),
            rationale: draft.rationale.clone(),
            confidence_basis_points: draft.confidence_basis_points,
            risk: draft.risk,
            content: draft.content.clone(),
            evidence: resolved.iter().map(evidence::Retained::view).collect(),
            baseline: baseline.as_ref().map(evidence::Retained::view),
            proposed_bundle: bundle.as_ref().map(|b| blob_ref(b)),
            author: LearningAuthor {
                kind: LearningAuthorKind::User,
                core_instance: session.instance(),
                core_generation: session.generation(),
            },
            state: LearningState::StagedUnevaluated,
        };
        validate_candidate(&candidate)?;
        let bytes = bounded_json(&candidate, METADATA_BYTES)?;
        codeswitch_storage::screen_bytes(&bytes).map_err(persist)?;
        let reference = LearningCandidateRef {
            project_id: candidate.project_id,
            proposal_id: candidate.proposal_id,
            version: candidate.version,
            candidate_digest: candidate_digest(&bytes),
        };
        let prepared = PreparedLearningProposal {
            view: LearningPreview {
                preview_id: Uuid::new_v4(),
                reference,
                candidate,
                metadata: blob_ref(&bytes),
                inference_available: false,
                evaluation_available: false,
                promotion_available: false,
                active: false,
            },
            scope: draft.scope.clone(),
            bytes,
            bundle,
            evidence: resolved,
            baseline,
            lifecycle,
        };
        #[cfg(test)]
        tests::after_work(self.service, session, "afterPrepareBytes")?;
        let _gate = self.service.store.dispatch_guard().map_err(persist)?;
        selected(self.service, session, &draft.scope)?;
        recheck_lifecycle(self.service, &prepared)?;
        let current = ledger::read_head(
            &self.service.store,
            draft.scope.expected_project_id,
            draft.proposal_id,
        )?;
        if current.as_ref().map(|s| &s.source) != prior.as_ref().map(|s| &s.source) {
            return Err(invalid());
        }
        recheck_sources(self.service, &prepared, &_gate, session, blobs)?;
        Ok(prepared)
    }
    /// Exact durable ACK recovery precedes fresh-admission checks and never needs a preview.
    pub fn stage_user(
        &self,
        session: &CoreSession,
        request: &StageLearningRequest,
        prepared: Option<&PreparedLearningProposal>,
        blobs: &BlobStore,
    ) -> Result<LearningReceipt> {
        validate_stage(request)?;
        let store = &self.service.store;
        let prior = {
            let _gate = store.dispatch_guard().map_err(persist)?;
            registered(self.service, session, request.reference.project_id)?;
            let prior = ledger::read_head(
                store,
                request.reference.project_id,
                request.reference.proposal_id,
            )?;
            if let Some(r) = ledger::duplicate(store, request, prior.as_ref())? {
                return Ok(r);
            }
            selected(self.service, session, &request.scope)?;
            prior
        };
        let p = prepared.ok_or_else(|| {
            Error::InvalidState(
                "Original learning proposal preparation unavailable; recover the original command receipt"
                    .into(),
            )
        })?;
        if p.scope != request.scope
            || p.view.reference != request.reference
            || p.view.preview_id != request.preview_id
            || p.view.candidate.author.core_instance != session.instance()
            || p.view.candidate.author.core_generation != session.generation()
        {
            return Err(invalid());
        }
        check_prior(
            prior.as_ref(),
            request.expected_version,
            p.view.candidate.previous.as_ref(),
        )?;
        {
            let _gate = store.dispatch_guard().map_err(persist)?;
            selected(self.service, session, &request.scope)?;
            recheck_sources(self.service, p, &_gate, session, blobs)?;
        }
        for e in p.evidence.iter().chain(p.baseline.iter()) {
            e.authenticate_bytes(blobs)?;
        }
        let head = ledger::Head {
            request: request.clone(),
            metadata: p.view.metadata.clone(),
            proposed_bundle: p.view.candidate.proposed_bundle.clone(),
            previous: p.view.candidate.previous.clone(),
            resources: ledger::resources(&p.view.candidate, &p.view.metadata)?,
        };
        ledger::valid(&head)?;
        #[cfg(test)]
        tests::after_work(self.service, session, "beforePut")?;
        {
            // Hold the same dispatch gate across the actual content writes. A
            // prior active observation cannot authorize a later blob write.
            let _gate = store.dispatch_guard().map_err(persist)?;
            selected(self.service, session, &request.scope)?;
            recheck_lifecycle(self.service, p)?;
            recheck_sources(self.service, p, &_gate, session, blobs)?;
            if let Some(b) = &p.bundle {
                if Some(blobs.put(b).map_err(persist)?) != head.proposed_bundle {
                    return Err(invalid());
                }
            }
            if blobs.put(&p.bytes).map_err(persist)? != head.metadata {
                return Err(invalid());
            }
        }
        #[cfg(test)]
        tests::after_work(self.service, session, "afterPut")?;
        let gate = store.dispatch_guard().map_err(persist)?;
        registered(self.service, session, request.reference.project_id)?;
        let current = ledger::read_head(
            store,
            request.reference.project_id,
            request.reference.proposal_id,
        )?;
        if let Some(r) = ledger::duplicate(store, request, current.as_ref())? {
            return Ok(r);
        }
        let guards = selected(self.service, session, &request.scope)?;
        recheck_lifecycle(self.service, p)?;
        if current.as_ref().map(|s| &s.source) != prior.as_ref().map(|s| &s.source) {
            return Err(invalid());
        }
        check_prior(
            current.as_ref(),
            request.expected_version,
            p.view.candidate.previous.as_ref(),
        )?;
        recheck_sources(self.service, p, &gate, session, blobs)?;
        ledger::commit(store, &gate, &head, &guards)
    }
    pub fn receipt(
        &self,
        session: &CoreSession,
        request: &StageLearningRequest,
    ) -> Result<Option<LearningReceipt>> {
        validate_stage(request)?;
        let _gate = self.service.store.dispatch_guard().map_err(persist)?;
        registered(self.service, session, request.reference.project_id)?;
        let head = ledger::read_head(
            &self.service.store,
            request.reference.project_id,
            request.reference.proposal_id,
        )?;
        ledger::duplicate(&self.service.store, request, head.as_ref())
    }
    pub fn inspect(
        &self,
        session: &CoreSession,
        reference: &LearningCandidateRef,
        blobs: &BlobStore,
    ) -> Result<LearningInspection> {
        validate_reference(reference)?;
        let saved = {
            let _gate = self.service.store.dispatch_guard().map_err(persist)?;
            registered(self.service, session, reference.project_id)?;
            let head = ledger::read_head(
                &self.service.store,
                reference.project_id,
                reference.proposal_id,
            )?
            .ok_or_else(invalid)?;
            if head.source.revision < reference.version {
                return Err(invalid());
            }
            let saved = ledger::read_version(
                &self.service.store,
                reference.project_id,
                reference.proposal_id,
                reference.version,
            )?;
            if saved.head.request.reference != *reference {
                return Err(invalid());
            }
            saved
        };
        // Candidate availability and evidence availability are independent facts.
        let candidate = load_candidate(&saved.head, blobs).ok();
        let bundle = match (&saved.head.proposed_bundle, &candidate) {
            (Some(b), Some(c)) => Some(
                if blobs
                    .get(b)
                    .map_err(persist)
                    .and_then(|bytes| {
                        crate::skills::learning::candidate_bytes(
                            &bytes,
                            skill_reference(&c.content).ok_or_else(invalid)?,
                        )
                    })
                    .is_ok()
                {
                    LearningAvailability::Intact
                } else {
                    LearningAvailability::Unavailable
                },
            ),
            (Some(_), None) => Some(LearningAvailability::Unavailable),
            _ => None,
        };
        let mut evidence_views = vec![];
        let mut baseline = None;
        if let Some(c) = &candidate {
            for e in &c.evidence {
                evidence_views.push(self.inspect_evidence(
                    session,
                    reference.project_id,
                    e,
                    blobs,
                )?);
            }
            if let Some(e) = &c.baseline {
                baseline = Some(self.inspect_evidence(session, reference.project_id, e, blobs)?);
            }
        }
        let _gate = self.service.store.dispatch_guard().map_err(persist)?;
        registered(self.service, session, reference.project_id)?;
        let current = ledger::read_version(
            &self.service.store,
            reference.project_id,
            reference.proposal_id,
            reference.version,
        )?;
        let head = ledger::read_head(
            &self.service.store,
            reference.project_id,
            reference.proposal_id,
        )?
        .ok_or_else(invalid)?;
        if current.head != saved.head
            || current.source != saved.source
            || head.source.revision < reference.version
        {
            return Err(invalid());
        }
        Ok(LearningInspection {
            receipt: ledger::receipt(&saved, true),
            candidate_bytes: if candidate.is_some() {
                LearningAvailability::Intact
            } else {
                LearningAvailability::Unavailable
            },
            candidate,
            proposed_bundle_bytes: bundle,
            evidence: evidence_views,
            baseline,
            historical_data_only: true,
            inference_available: false,
            evaluation_available: false,
            promotion_available: false,
            active: false,
        })
    }
    fn inspect_evidence(
        &self,
        session: &CoreSession,
        project: Uuid,
        e: &LearningEvidence,
        blobs: &BlobStore,
    ) -> Result<LearningEvidenceAvailability> {
        let source = {
            let _gate = self.service.store.dispatch_guard().map_err(persist)?;
            registered(self.service, session, project)?;
            let read_budget = matches!(e, LearningEvidence::NativeObservation { .. })
                .then(|| self.service.store.evidence_read_budget(&_gate))
                .transpose()
                .map_err(persist)?;
            let resolved = evidence::resolve(
                self.service,
                &_gate,
                session,
                blobs,
                project,
                &evidence::request(e),
            )
            .ok()
            .filter(|s| s.view() == *e);
            if let Some(budget) = read_budget {
                budget.check().map_err(persist)?;
            }
            resolved
        };
        let bytes_ok = source
            .as_ref()
            .is_some_and(|s| s.authenticate_bytes(blobs).is_ok());
        let _gate = self.service.store.dispatch_guard().map_err(persist)?;
        registered(self.service, session, project)?;
        let read_budget = matches!(e, LearningEvidence::NativeObservation { .. })
            .then(|| self.service.store.evidence_read_budget(&_gate))
            .transpose()
            .map_err(persist)?;
        let same = evidence::resolve(
            self.service,
            &_gate,
            session,
            blobs,
            project,
            &evidence::request(e),
        )
        .is_ok_and(|s| s.view() == *e);
        if let Some(budget) = read_budget {
            budget.check().map_err(persist)?;
        }
        Ok(LearningEvidenceAvailability {
            evidence: e.clone(),
            availability: if bytes_ok && same {
                LearningAvailability::Intact
            } else {
                LearningAvailability::Unavailable
            },
        })
    }
    pub fn history(
        &self,
        session: &CoreSession,
        project: Uuid,
        proposal: Uuid,
        before: Option<u64>,
        limit: usize,
    ) -> Result<LearningVersionPage> {
        if project.is_nil() || proposal.is_nil() || !(1..=16).contains(&limit) {
            return Err(invalid());
        }
        let _gate = self.service.store.dispatch_guard().map_err(persist)?;
        registered(self.service, session, project)?;
        let head =
            ledger::read_head(&self.service.store, project, proposal)?.ok_or_else(invalid)?;
        let mut cursor = before.unwrap_or(head.source.revision + 1);
        if cursor == 0 || cursor > head.source.revision + 1 {
            return Err(invalid());
        }
        let mut items = vec![];
        while cursor > 1 && items.len() < limit {
            cursor -= 1;
            items.push(ledger::receipt(
                &ledger::read_version(&self.service.store, project, proposal, cursor)?,
                true,
            ));
        }
        Ok(LearningVersionPage {
            project_id: project,
            proposal_id: proposal,
            items,
            next_before: (cursor > 1).then_some(cursor),
        })
    }
    pub fn list(
        &self,
        session: &CoreSession,
        project: Uuid,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<LearningListPage> {
        if !(1..=16).contains(&limit) {
            return Err(invalid());
        }
        let _gate = self.service.store.dispatch_guard().map_err(persist)?;
        registered(self.service, session, project)?;
        let prior = cursor
            .map(|s| {
                if s.len() > 1024 {
                    return Err(invalid());
                }
                serde_json::from_str::<Cursor>(s).map_err(|_| invalid())
            })
            .transpose()?;
        if prior.as_ref().is_some_and(|p| {
            p.project != project
                || p.core != session.instance()
                || p.generation != session.generation()
        }) {
            return Err(invalid());
        }
        let page = self
            .service
            .store
            .command_projection_keys_page(
                &ledger::prefix(project),
                prior.as_ref().map(|p| p.after.as_str()),
                prior.as_ref().map(|p| p.upper.as_str()),
                limit,
            )
            .map_err(persist)?;
        let mut items = vec![];
        for k in &page.keys {
            let id = k
                .strip_prefix(&ledger::prefix(project))
                .and_then(|s| Uuid::parse_str(s).ok())
                .filter(|u| k == &ledger::key(project, *u));
            let (receipt, issue) = if let Some(id) = id {
                match ledger::read_head(&self.service.store, project, id) {
                    Ok(Some(s)) => (Some(ledger::receipt(&s, true)), None),
                    _ => (None, Some(LearningHistoryIssue::UnverifiableRecord)),
                }
            } else {
                (None, Some(LearningHistoryIssue::MalformedKey))
            };
            items.push(LearningListItem {
                proposal_id: id,
                receipt,
                issue,
            });
        }
        let next_cursor = if page.has_more {
            Some(
                serde_json::to_string(&Cursor {
                    project,
                    core: session.instance(),
                    generation: session.generation(),
                    after: page.keys.last().ok_or_else(invalid)?.clone(),
                    upper: page.upper_bound.ok_or_else(invalid)?,
                })
                .map_err(persist)?,
            )
        } else {
            None
        };
        Ok(LearningListPage {
            project_id: project,
            items,
            next_cursor,
            non_atomic: true,
        })
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    project: Uuid,
    core: Uuid,
    generation: u64,
    after: String,
    upper: String,
}
fn registered(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
) -> Result<Vec<ProjectionGuard>> {
    let core = ExecutionAuthority::new(&service.store).snapshot()?;
    if project.is_nil()
        || core.core_instance != Some(session.instance())
        || core.core_generation != session.generation()
        || !service
            .project_catalog(session)?
            .projects
            .iter()
            .any(|p| p.id == project.to_string())
    {
        return Err(invalid());
    }
    Ok(vec![ProjectionGuard {
        key: execution::KEY.into(),
        expected_revision: core.revision,
    }])
}
fn selected(
    service: &CoordinatorService,
    session: &CoreSession,
    scope: &LearningScope,
) -> Result<Vec<ProjectionGuard>> {
    let mut guards = registered(service, session, scope.expected_project_id)?;
    let catalog = service.project_catalog(session)?;
    if scope.expected_project_revision == 0
        || scope.expected_project_revision > MAX_REV
        || catalog.selected_project_id != Some(scope.expected_project_id)
        || catalog.project_revision != scope.expected_project_revision
    {
        return Err(invalid());
    }
    guards.push(ProjectionGuard {
        key: PROJECTION_KEY.into(),
        expected_revision: scope.expected_project_revision,
    });
    guards.push(
        crate::project_lifecycle::active_project_fence(&service.store, scope.expected_project_id)?
            .projection_guard,
    );
    Ok(guards)
}
fn recheck_lifecycle(service: &CoordinatorService, p: &PreparedLearningProposal) -> Result<()> {
    let current = crate::project_lifecycle::active_project_fence(
        &service.store,
        p.scope.expected_project_id,
    )?;
    if current.generation != p.lifecycle.generation
        || current.projection_guard.expected_revision
            != p.lifecycle.projection_guard.expected_revision
    {
        return Err(Error::Permission(
            "Project lifecycle changed after learning preview. Prepare a fresh proposal.".into(),
        ));
    }
    Ok(())
}
fn recheck_sources(
    service: &CoordinatorService,
    p: &PreparedLearningProposal,
    gate: &codeswitch_storage::DispatchGuard<'_>,
    session: &CoreSession,
    blobs: &BlobStore,
) -> Result<()> {
    let read_budget = p
        .evidence
        .iter()
        .any(|e| matches!(e, evidence::Retained::Native(_)))
        .then(|| service.store.evidence_read_budget(gate))
        .transpose()
        .map_err(persist)?;
    for s in p.evidence.iter().chain(p.baseline.iter()) {
        let current = evidence::resolve(
            service,
            gate,
            session,
            blobs,
            p.scope.expected_project_id,
            &evidence::request(&s.view()),
        )?;
        if !s.still_current(&current) {
            return Err(invalid());
        }
    }
    if let Some(budget) = read_budget {
        budget.check().map_err(persist)?;
    }
    Ok(())
}
fn check_prior(
    prior: Option<&ledger::Saved>,
    expected: u64,
    previous: Option<&LearningCandidateRef>,
) -> Result<()> {
    let actual = prior.map_or(0, |p| p.source.revision);
    if actual != expected {
        return Err(Error::StaleRevision { expected, actual });
    }
    if prior.map(|p| &p.head.request.reference) != previous {
        return Err(invalid());
    }
    Ok(())
}
fn validate_reference(r: &LearningCandidateRef) -> Result<()> {
    if r.project_id.is_nil()
        || r.proposal_id.is_nil()
        || r.version == 0
        || r.version > MAX_REV
        || !digest(&r.candidate_digest)
    {
        return Err(invalid());
    }
    Ok(())
}
fn validate_previous(r: &LearningCandidateRef, p: Option<&LearningCandidateRef>) -> Result<()> {
    if r.version == 1 {
        if p.is_some() {
            return Err(invalid());
        }
    } else {
        let p = p.ok_or_else(invalid)?;
        validate_reference(p)?;
        if p.project_id != r.project_id
            || p.proposal_id != r.proposal_id
            || p.version + 1 != r.version
        {
            return Err(invalid());
        }
    }
    Ok(())
}
fn validate_stage(r: &StageLearningRequest) -> Result<()> {
    validate_reference(&r.reference)?;
    if r.command_id.is_nil()
        || r.preview_id.is_nil()
        || r.scope.expected_project_id != r.reference.project_id
        || r.scope.expected_project_revision == 0
        || r.scope.expected_project_revision > MAX_REV
        || r.expected_version >= MAX_REV
        || r.expected_version + 1 != r.reference.version
    {
        return Err(invalid());
    }
    Ok(())
}
fn skill_reference(c: &LearningContent) -> Option<&crate::skills::SkillVersionRef> {
    match c {
        LearningContent::MemoryAdd { .. } => None,
        LearningContent::SkillCreate { reference, .. }
        | LearningContent::SkillPatch { reference, .. } => Some(reference),
    }
}
fn validate_draft(d: &LearningDraft) -> Result<()> {
    if d.scope.expected_project_id.is_nil()
        || d.scope.expected_project_revision == 0
        || d.scope.expected_project_revision > MAX_REV
        || d.proposal_id.is_nil()
        || d.expected_version >= MAX_REV
    {
        return Err(invalid());
    }
    let reference = LearningCandidateRef {
        project_id: d.scope.expected_project_id,
        proposal_id: d.proposal_id,
        version: d.expected_version + 1,
        candidate_digest: "0".repeat(64),
    };
    validate_previous(&reference, d.previous.as_ref())?;
    validate_content(
        &d.title,
        &d.rationale,
        d.confidence_basis_points,
        &d.content,
    )?;
    if d.evidence.is_empty() || d.evidence.len() > 16 {
        return Err(invalid());
    }
    let mut seen = BTreeSet::new();
    for r in &d.evidence {
        evidence::validate_request(r)?;
        if !seen.insert(bounded_json(r, 2048)?) {
            return Err(invalid());
        }
    }
    bounded_json(d, METADATA_BYTES)?;
    Ok(())
}
fn validate_content(
    title: &str,
    rationale: &str,
    confidence: u16,
    content: &LearningContent,
) -> Result<()> {
    text(title, 256)?;
    text(rationale, 4096)?;
    if confidence > 10000 {
        return Err(invalid());
    }
    match content {
        LearningContent::MemoryAdd { text: t } => text(t, 16 * 1024)?,
        LearningContent::SkillCreate {
            reference,
            procedure,
        } => {
            crate::skills::learning::validate_reference(reference)?;
            validate_procedure(procedure)?;
        }
        LearningContent::SkillPatch {
            baseline,
            reference,
            procedure,
        } => {
            crate::skills::learning::validate_reference(baseline)?;
            crate::skills::learning::validate_reference(reference)?;
            validate_procedure(procedure)?;
            if baseline.namespace != reference.namespace
                || baseline.name != reference.name
                || baseline.bundle_hash == reference.bundle_hash
            {
                return Err(invalid());
            }
        }
    }
    Ok(())
}
fn validate_procedure(p: &LearningProcedure) -> Result<()> {
    text(&p.applicability, 4096)?;
    for list in [
        &p.preconditions,
        &p.inputs,
        &p.outputs,
        &p.steps,
        &p.verification,
        &p.failure_handling,
        &p.rollback,
    ] {
        if list.is_empty() || list.len() > 32 {
            return Err(invalid());
        }
        for s in list {
            text(s, 2048)?;
        }
    }
    Ok(())
}
fn validate_candidate(c: &LearningCandidate) -> Result<()> {
    if c.project_id.is_nil()
        || c.proposal_id.is_nil()
        || c.version == 0
        || c.version > MAX_REV
        || c.author.core_instance.is_nil()
        || c.author.core_generation == 0
        || c.author.core_generation > MAX_REV
    {
        return Err(invalid());
    }
    validate_previous(
        &LearningCandidateRef {
            project_id: c.project_id,
            proposal_id: c.proposal_id,
            version: c.version,
            candidate_digest: "0".repeat(64),
        },
        c.previous.as_ref(),
    )?;
    validate_content(
        &c.title,
        &c.rationale,
        c.confidence_basis_points,
        &c.content,
    )?;
    if c.evidence.is_empty() || c.evidence.len() > 16 {
        return Err(invalid());
    }
    let mut seen = BTreeSet::new();
    for e in &c.evidence {
        evidence::validate(e)?;
        if matches!(e, LearningEvidence::NativeObservation { observation } if observation.project_id != c.project_id)
        {
            return Err(invalid());
        }
        if !seen.insert(bounded_json(&evidence::request(e), 2048)?) {
            return Err(invalid());
        }
    }
    match (&c.content, &c.baseline, &c.proposed_bundle) {
        (LearningContent::MemoryAdd { .. }, None, None) => {}
        (LearningContent::SkillCreate { .. }, None, Some(b)) => {
            valid_blob(b, crate::skills::learning::MAX_BYTES)?
        }
        (
            LearningContent::SkillPatch { baseline, .. },
            Some(LearningEvidence::SkillVersion { reference, .. }),
            Some(b),
        ) if baseline == reference => {
            evidence::validate(c.baseline.as_ref().ok_or_else(invalid)?)?;
            valid_blob(b, crate::skills::learning::MAX_BYTES)?;
        }
        _ => return Err(invalid()),
    }
    bounded_json(c, METADATA_BYTES)?;
    Ok(())
}
fn load_candidate(h: &ledger::Head, blobs: &BlobStore) -> Result<LearningCandidate> {
    let bytes = blobs.get(&h.metadata).map_err(persist)?;
    if candidate_digest(&bytes) != h.request.reference.candidate_digest {
        return Err(invalid());
    }
    let c: LearningCandidate = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    validate_candidate(&c)?;
    if bounded_json(&c, METADATA_BYTES)? != bytes
        || c.project_id != h.request.reference.project_id
        || c.proposal_id != h.request.reference.proposal_id
        || c.version != h.request.reference.version
        || c.previous != h.previous
        || c.proposed_bundle != h.proposed_bundle
        || ledger::resources(&c, &h.metadata)? != h.resources
    {
        return Err(invalid());
    }
    Ok(c)
}
fn text(s: &str, max: usize) -> Result<()> {
    if s.trim().is_empty()
        || s.len() > max
        || s.chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(invalid());
    }
    codeswitch_storage::screen_bytes(s.as_bytes()).map_err(persist)
}
fn valid_blob(b: &BlobRef, max: usize) -> Result<()> {
    if !digest(&b.hash) || b.size == 0 || b.size > max as u64 {
        return Err(invalid());
    }
    Ok(())
}
fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn blob_ref(b: &[u8]) -> BlobRef {
    BlobRef {
        hash: format!("{:x}", Sha256::digest(b)),
        size: b.len() as u64,
    }
}
fn candidate_digest(b: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(b"CodeSwitchOS/learning-candidate/v1\0");
    hash.update(b);
    format!("{:x}", hash.finalize())
}
fn bounded_json<T: Serialize>(v: &T, max: usize) -> Result<Vec<u8>> {
    struct Sink {
        bytes: Vec<u8>,
        max: usize,
    }
    impl Write for Sink {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            if b.len() > self.max.saturating_sub(self.bytes.len()) {
                return Err(io::Error::other("Learning metadata exceeds bound"));
            }
            self.bytes.try_reserve(b.len()).map_err(io::Error::other)?;
            self.bytes.extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut s = Sink { bytes: vec![], max };
    serde_json::to_writer(&mut s, v).map_err(persist)?;
    Ok(s.bytes)
}
fn invalid() -> Error {
    Error::InvalidState(
        "Learning proposal data or original evidence is missing, stale or inconsistent".into(),
    )
}
fn persist(e: impl std::fmt::Display) -> Error {
    Error::Persistence(e.to_string())
}
#[cfg(test)]
#[path = "learning_tests.rs"]
mod tests;
