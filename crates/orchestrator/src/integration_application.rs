//! Actual retained journal adapter, with no production mutation constructor.
//! A saved review or reopened history cannot create this borrowed effect owner.
use super::*;
use codeswitch_workspace::{
    ApplicationClaim, ApplicationEffectKind, ApplicationJournal, ApplicationObservation,
    ApplicationProgress, ClaimedApplicationEffect,
};
#[path = "integration_application_ledger.rs"]
mod ledger;
type ReviewRecord = super::ledger::Record;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApplicationRunOutcome {
    PrimitiveComplete,
    ReconciliationRequired,
    Stopped,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationRunHistory {
    pub request: ApplicationReviewRequest,
    pub manifest_digest: String,
    pub operation_id: Uuid,
    pub revision: u64,
    pub claim_count: u64,
    pub observation_count: u64,
    pub source: CheckSource,
    pub outcome: Option<ApplicationRunOutcome>,
    pub writer_reconciliation_required: bool,
    pub stop_requested: bool,
    pub can_resume: bool,
    pub production_authorized: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ApplicationStepIssue {
    UnverifiableClaim,
    UnverifiableObservation,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationStepHistory {
    pub sequence: u64,
    pub claim: Option<serde_json::Value>,
    pub observation: Option<serde_json::Value>,
    pub observation_pending: bool,
    pub issues: Vec<ApplicationStepIssue>,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationStepPage {
    pub run_id: Uuid,
    pub head_revision: u64,
    pub after: u64,
    pub claimed_steps: u64,
    pub entries: Vec<ApplicationStepHistory>,
    pub next_after: Option<u64>,
    pub can_resume: bool,
}
fn view(service: &CoordinatorService, saved: &ledger::Saved) -> Result<ApplicationRunHistory> {
    let state = ExecutionAuthority::new(&service.store).snapshot()?;
    let run = state
        .application_runs
        .get(&saved.head.run_id)
        .ok_or_else(invalid)?;
    Ok(ApplicationRunHistory {
        request: saved.origin.request.clone(),
        manifest_digest: saved.origin.manifest_digest.clone(),
        operation_id: saved.origin.operation_id,
        revision: saved.head.revision,
        claim_count: saved.head.claims,
        observation_count: saved.head.observations,
        source: saved.source.clone(),
        outcome: saved.outcome.as_ref().map(|o| o.kind),
        writer_reconciliation_required: run.unknown,
        stop_requested: run.stop_requested,
        can_resume: false,
        production_authorized: false,
    })
}
impl IntegrationCandidates<'_> {
    pub fn application_run_history(
        &self,
        session: &CoreSession,
        request: &ApplicationReviewRequest,
    ) -> Result<Option<ApplicationRunHistory>> {
        let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
        registered(self.coordinator, session, request.project_id)?;
        ledger::read(self.coordinator, request)?
            .as_ref()
            .map(|s| view(self.coordinator, s))
            .transpose()
    }
    /// Bounded original sequence slots; unavailable steps never disappear from
    /// the page. A page or a complete outcome cannot recreate execution handles.
    pub fn application_run_steps(
        &self,
        session: &CoreSession,
        request: &ApplicationReviewRequest,
        after: u64,
        options: &VolumeOperationOptions,
    ) -> Result<ApplicationStepPage> {
        let budget = Budget::new(options, READ_CEILING)?;
        let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
        registered(self.coordinator, session, request.project_id)?;
        let saved = ledger::read(self.coordinator, request)?.ok_or_else(invalid)?;
        if after > saved.head.claims {
            return Err(invalid());
        }
        let end = after.saturating_add(128).min(saved.head.claims);
        let mut entries = Vec::new();
        for sequence in after..end {
            budget.check()?;
            let mut issues = Vec::new();
            let claim = match ledger::read_step(self.coordinator, &saved.origin, sequence, false) {
                Ok(s) => Some(s.data),
                Err(_) => {
                    issues.push(ApplicationStepIssue::UnverifiableClaim);
                    None
                }
            };
            let observation = if sequence < saved.head.observations {
                match ledger::read_step(self.coordinator, &saved.origin, sequence, true) {
                    Ok(s) => Some(s.data),
                    Err(_) => {
                        issues.push(ApplicationStepIssue::UnverifiableObservation);
                        None
                    }
                }
            } else {
                None
            };
            entries.push(ApplicationStepHistory {
                sequence,
                claim,
                observation,
                observation_pending: sequence >= saved.head.observations,
                issues,
            });
        }
        budget.check()?;
        Ok(ApplicationStepPage {
            run_id: request.command_id,
            head_revision: saved.head.revision,
            after,
            claimed_steps: saved.head.claims,
            entries,
            next_after: (end < saved.head.claims).then_some(end),
            can_resume: false,
        })
    }
    /// Inspect only the review bound by the authenticated run. Missing encrypted
    /// chunks remain explicit; this never constructs or resumes a writer owner.
    pub fn inspect_application_run(
        &self,
        session: &CoreSession,
        request: &ApplicationReviewRequest,
        blobs: &BlobStore,
        options: &VolumeOperationOptions,
    ) -> Result<ApplicationReviewInspection> {
        let budget = Budget::new(options, READ_CEILING)?;
        let origin = {
            let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
            registered(self.coordinator, session, request.project_id)?;
            ledger::read(self.coordinator, request)?
                .ok_or_else(invalid)?
                .origin
        };
        let result =
            self.inspect_application_review(session, request, blobs, &budget.options()?)?;
        budget.check()?;
        let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
        registered(self.coordinator, session, request.project_id)?;
        let actual = ledger::read(self.coordinator, request)?.ok_or_else(invalid)?;
        if json(&actual.origin)? != json(&origin)? || result.receipt.source != origin.ready_source {
            return Err(invalid());
        }
        budget.check()?;
        Ok(result)
    }
    /// Fresh data-only classification through the exact saved review and its
    /// authenticated original journal. Saved observations supply comparison
    /// identities only; they cannot restore an effect owner or authorize Apply.
    pub fn classify_application_run(
        &self,
        session: &CoreSession,
        request: &ApplicationReviewRequest,
        blobs: &BlobStore,
        options: &VolumeOperationOptions,
    ) -> Result<ApplicationRecovery> {
        let budget = Budget::new(options, READ_CEILING)?;
        let (origin, head, review) = {
            let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
            registered(self.coordinator, session, request.project_id)?;
            let s = ledger::read(self.coordinator, request)?.ok_or_else(invalid)?;
            (s.origin, s.head, s.review)
        };
        let input = historical_inputs(self.coordinator, &review.candidate)?;
        let candidate = IntegrationCandidateReceipt {
            record: review.candidate.clone(),
            source: review.candidate_source.clone(),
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
        let plan = review.plan.as_ref().ok_or_else(invalid)?;
        let decoded = codec::decode(plan, blobs, &|| budget.check())?;
        correspondence(&parts.baseline, &parts.merge, &decoded.manifest, &budget)?;
        if decoded.manifest.operation_id != origin.operation_id
            || plan.manifest_digest != origin.manifest_digest
        {
            return Err(invalid());
        }
        let mut journal =
            ledger::ClassificationJournal::new(self.coordinator, &origin, &head, &budget)?;
        let mut journal_error = None;
        let result = codeswitch_workspace::classify_candidate_application_with_journal(
            &parts.baseline,
            &parts.merge,
            &decoded.manifest,
            head.claims,
            &mut |sequence| match journal.next(sequence) {
                Ok(pair) => Ok(Some(pair)),
                Err(error) => {
                    journal_error = Some(error);
                    Err(codeswitch_workspace::Error::Integrity)
                }
            },
            &budget.options()?,
        );
        if let Some(error) = journal_error {
            return Err(error);
        }
        let result = result.map_err(persist)?;
        journal.finish()?;
        #[cfg(test)]
        hooks::classify_finish()?;
        budget.check()?;
        {
            let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
            registered(self.coordinator, session, request.project_id)?;
            let actual = ledger::read(self.coordinator, request)?.ok_or_else(invalid)?;
            if json(&actual.origin)? != json(&origin)? || json(&actual.head)? != json(&head)? {
                return Err(invalid());
            }
        }
        budget.check()?;
        Ok(result)
    }
}
/// Only a newly created original wrapper can produce a borrowed adapter owner.
/// There is intentionally no public or production admission constructor.
#[allow(dead_code)]
pub(super) struct ApplicationInputs<'s> {
    review: Box<AuthenticatedApplicationReviewInputs<'s>>,
}
#[allow(dead_code)]
pub(super) struct ApplicationOwner<'i, 's> {
    review: Box<PreparedApplicationReview<'i, 's>>,
    journal: Option<JournalAdapter<'i, 's>>,
    reserved: bool,
}
#[allow(dead_code)]
impl<'s> ApplicationInputs<'s> {
    pub(super) fn prepare(&mut self) -> Result<ApplicationOwner<'_, 's>> {
        let review = match self.review.prepare_review_user()? {
            ApplicationReviewPreparation::Prepared(p) => p,
            ApplicationReviewPreparation::Existing(_) => return Err(invalid()),
        };
        Ok(ApplicationOwner {
            review,
            journal: None,
            reserved: false,
        })
    }
}
/// Test entry authenticates genuine source data and creates a NEW original
/// sample. It supplies no positive production check/consent/qualification proof.
#[cfg(test)]
pub(super) fn fixture_inputs<'s>(
    service: &'s CoordinatorService,
    session: &CoreSession,
    request: &ApplicationReviewRequest,
    blobs: &BlobStore,
    options: &VolumeOperationOptions,
) -> Result<ApplicationInputs<'s>> {
    match service
        .integration_candidates()
        .review_inputs(session, request, blobs, options)?
    {
        ApplicationReviewStart::Inputs(review) => Ok(ApplicationInputs { review }),
        ApplicationReviewStart::Existing(_) => Err(invalid()),
    }
}
#[allow(dead_code)]
impl ApplicationOwner<'_, '_> {
    pub(super) fn stop_token(&self) -> VolumeCancellation {
        self.review.stop_token()
    }
    pub(super) fn request_stop(&mut self) -> Result<()> {
        self.review.stop_token().cancel();
        if let Some(j) = &mut self.journal {
            j.fence()?;
        }
        Ok(())
    }
    pub(super) fn advance(&mut self, blobs: &BlobStore) -> Result<ApplicationProgress> {
        if let Some(journal) = &mut self.journal {
            let gate = journal
                .inputs
                .coordinator
                .store
                .dispatch_guard()
                .map_err(persist)?;
            let reservation = journal
                .pending
                .as_ref()
                .is_some_and(|p| p.head.revision == 1);
            let acknowledged = journal.pending_ack()?;
            drop(gate);
            if reservation && acknowledged {
                self.reserved = true;
                return Ok(ApplicationProgress::Prepared);
            }
        }
        if self.review.record.revision < 3 {
            self.review.advance(blobs)?;
            return Ok(ApplicationProgress::Prepared);
        }
        if self.journal.is_none() {
            let inputs = self.review.inputs;
            inputs.budget.check()?;
            let decoded = codec::decode(
                self.review.record.plan.as_ref().ok_or_else(invalid)?,
                blobs,
                &|| inputs.budget.check(),
            )?;
            if decoded.manifest != *self.review.sample.manifest() {
                return Err(invalid());
            }
            correspondence(
                &inputs.baseline,
                &inputs.merge,
                &decoded.manifest,
                &inputs.budget,
            )?;
            let saved = super::ledger::read(inputs.coordinator, &self.review.record.request)?
                .ok_or_else(invalid)?;
            let scope = execution::PhysicalScope::observe(inputs.baseline.source_root())?;
            if scope.identity.device != decoded.manifest.root.device
                || scope.identity.inode != decoded.manifest.root.inode
            {
                return Err(invalid());
            }
            let origin = ledger::Origin {
                request: saved.record.request.clone(),
                ready_source: saved.source,
                operation_id: decoded.manifest.operation_id,
                manifest_digest: self.review.sample.manifest_digest().into(),
                scope,
                production_authorized: false,
            };
            self.journal = Some(JournalAdapter {
                inputs,
                review: saved.record,
                origin,
                manifest: decoded.manifest,
                pending: None,
                stop_pending: None,
                errors: None,
            });
        }
        let journal = self.journal.as_mut().ok_or_else(invalid)?;
        if !self.reserved {
            // Exact committed reservation ACKs above precede physical presence,
            // Stop and current eligibility. A fresh reservation rechecks all data.
            for reference in journal
                .review
                .capture_chunks
                .iter()
                .chain(std::iter::once(&journal.review.candidate.frozen_record))
            {
                journal.inputs.budget.check()?;
                blobs.get(reference).map_err(persist)?;
            }
            let decoded = codec::decode(
                journal.review.plan.as_ref().ok_or_else(invalid)?,
                blobs,
                &|| journal.inputs.budget.check(),
            )?;
            if decoded.manifest != journal.manifest {
                return Err(invalid());
            }
            journal.reserve()?;
            self.reserved = true;
            return Ok(ApplicationProgress::Prepared);
        }
        let result = self.review.sample.advance(journal);
        if let Some(error) = journal.errors.take() {
            if self.review.sample.progress() == ApplicationProgress::ReconciliationRequired
                && self.review.sample.pending_observation().is_none()
            {
                journal.finish(ApplicationRunOutcome::ReconciliationRequired)?;
            }
            return Err(error);
        }
        match result {
            Ok(ApplicationProgress::Complete) => {
                journal.finish(ApplicationRunOutcome::PrimitiveComplete)?;
                Ok(ApplicationProgress::Complete)
            }
            Ok(ApplicationProgress::ReconciliationRequired) => {
                journal.finish(ApplicationRunOutcome::ReconciliationRequired)?;
                Ok(ApplicationProgress::ReconciliationRequired)
            }
            Ok(other) => Ok(other),
            Err(error) => {
                // A still-pending observation must retain its exact ACK path;
                // no final record may freeze an earlier counter head.
                if self.review.sample.pending_observation().is_none()
                    && self.review.stop_token().is_cancelled()
                {
                    journal.finish(ApplicationRunOutcome::Stopped)?;
                }
                Err(Error::InvalidState(format!(
                    "Original application token stopped: {error}"
                )))
            }
        }
    }
}
struct JournalAdapter<'i, 's> {
    inputs: &'i AuthenticatedApplicationReviewInputs<'s>,
    review: ReviewRecord,
    origin: ledger::Origin,
    manifest: ApplicationManifest,
    pending: Option<ledger::Pending>,
    stop_pending: Option<(
        execution::application::Journal,
        execution::application::Companion,
    )>,
    errors: Option<Error>,
}
impl JournalAdapter<'_, '_> {
    fn source(&self) -> (&CoordinatorService, &CoreSession) {
        (self.inputs.coordinator, &self.inputs.session)
    }
    fn commit(&mut self, gate: &codeswitch_storage::DispatchGuard<'_>) -> Result<()> {
        let pending = self.pending.as_ref().ok_or_else(invalid)?;
        #[cfg(test)]
        if hooks::FAIL_BEFORE_COMMIT.get() == pending.head.revision {
            hooks::FAIL_BEFORE_COMMIT.set(0);
            return Err(persist("synthetic before application journal commit"));
        }
        pending
            .companion
            .commit(&self.inputs.coordinator.store, gate, &pending.journal)?;
        #[cfg(test)]
        if hooks::LOSE_ACK.get() == pending.head.revision {
            hooks::LOSE_ACK.set(0);
            return Err(persist("synthetic lost application journal ACK"));
        }
        self.pending = None;
        Ok(())
    }
    fn pending_ack(&mut self) -> Result<bool> {
        let Some(p) = &self.pending else {
            return Ok(false);
        };
        if p.companion
            .acknowledged(&self.inputs.coordinator.store, &p.journal)?
            .is_some()
        {
            self.pending = None;
            return Ok(true);
        }
        Ok(false)
    }
    fn reserve(&mut self) -> Result<()> {
        let service = self.inputs.coordinator;
        let gate = service.store.dispatch_guard().map_err(persist)?;
        if self.pending_ack()? {
            return Ok(());
        }
        self.inputs.budget.check()?;
        if ledger::read(service, &self.origin.request)?.is_some() {
            return Err(invalid());
        }
        // Retain the exact companion across an uncommitted failure. Fresh current
        // authentication does not replace its original optimistic guards.
        current(service, &self.inputs.session, &self.review.candidate)?;
        if self.pending.is_none() {
            self.pending = Some(ledger::reserve(
                service,
                &self.inputs.session,
                &self.origin,
                &self.review,
            )?);
        }
        self.commit(&gate)
    }
    fn current_claim(&self, claim: &ApplicationClaim) -> Result<ledger::Saved> {
        self.inputs.budget.check()?;
        let (service, session) = self.source();
        current(service, session, &self.review.candidate)?;
        let saved = ledger::read(service, &self.origin.request)?.ok_or_else(invalid)?;
        let execution = ExecutionAuthority::new(&service.store).snapshot()?;
        let run = execution
            .application_runs
            .get(&saved.head.run_id)
            .ok_or_else(invalid)?;
        if saved.outcome.is_some()
            || run.unknown
            || run.stop_requested
            || run.lease.admitted_core_generation != session.generation()
            || run.lease.state != execution::LeaseState::Held
            || saved.head.claims != claim.sequence + 1
            || saved.head.observations != claim.sequence
            || saved.head.pending_claim.as_deref() != Some(digest(claim)?.as_str())
        {
            return Err(invalid());
        }
        self.inputs.budget.check()?;
        Ok(saved)
    }
    fn validate_claim(&self, c: &ApplicationClaim) -> Result<()> {
        let change = self
            .manifest
            .changes
            .get(c.change_index)
            .ok_or_else(invalid)?;
        if c.operation_id != self.origin.operation_id
            || c.manifest_digest != self.origin.manifest_digest
            || c.original != change.before
            || c.after != change.after
            || c.installed_mode != change.installed_mode
        {
            return Err(invalid());
        }
        if c.kind == ApplicationEffectKind::CreateParent {
            if c.retained_name.is_some()
                || !change.path.starts_with(&format!("{}/", c.path))
                || c.path.is_empty()
            {
                return Err(invalid());
            }
        } else if c.path != change.path
            || c.retained_name.as_deref() != Some(change.retained_name.as_str())
        {
            return Err(invalid());
        }
        Ok(())
    }
    fn claim_effect(
        &mut self,
        c: &ApplicationClaim,
        effect: &mut ClaimedApplicationEffect<'_>,
    ) -> Result<()> {
        self.validate_claim(c)?;
        let service = self.inputs.coordinator;
        let gate = service.store.dispatch_guard().map_err(persist)?;
        let acked = self.pending_ack()?;
        if !acked {
            self.inputs.budget.check()?;
            let saved = ledger::read(service, &self.origin.request)?.ok_or_else(invalid)?;
            let old = if saved.head.claims > c.sequence {
                let old = ledger::read_step(service, &saved.origin, c.sequence, false)?;
                if old.data != json(c)? {
                    return Err(invalid());
                }
                true
            } else {
                false
            };
            if !old {
                current(service, &self.inputs.session, &self.review.candidate)?;
                if let Some(pending) = &self.pending {
                    if pending.head.claims != c.sequence + 1
                        || pending.head.pending_claim.as_deref() != Some(digest(c)?.as_str())
                    {
                        return Err(invalid());
                    }
                } else {
                    self.pending = Some(ledger::claim(service, &self.inputs.session, &saved, c)?);
                }
                self.commit(&gate)?;
            }
        }
        // ACK is historical; it does not authorize even an unentered token.
        self.current_claim(c)?;
        if c.kind == ApplicationEffectKind::StageFile {
            drop(gate);
            self.inputs.budget.check()?;
            #[cfg(test)]
            hooks::effect(c, false)?;
            self.inputs.budget.check()?;
            effect.run().map_err(persist)?;
        } else {
            #[cfg(test)]
            hooks::effect(c, true)?;
            self.inputs.budget.check()?;
            effect.run().map_err(persist)?;
            drop(gate);
        }
        #[cfg(test)]
        hooks::after_effect(c)?;
        Ok(())
    }
    fn observation(&mut self, o: &ApplicationObservation) -> Result<()> {
        self.validate_claim(&o.claim)?;
        let service = self.inputs.coordinator;
        let gate = service.store.dispatch_guard().map_err(persist)?;
        if self.pending_ack()? {
            return Ok(());
        }
        let saved = ledger::read(service, &self.origin.request)?.ok_or_else(invalid)?;
        if saved.head.observations > o.claim.sequence {
            let old = ledger::read_step(service, &saved.origin, o.claim.sequence, true)?;
            if old.data != json(o)? {
                return Err(invalid());
            }
            return Ok(());
        }
        if let Some(pending) = &self.pending {
            if pending.head.observations != o.claim.sequence + 1
                || pending.head.last_observation.as_deref() != Some(digest(o)?.as_str())
                || pending.head.revision != saved.head.revision + 1
                || pending.head.origin_digest != saved.head.origin_digest
            {
                return Err(invalid());
            }
            // ACK lookup above was definitively absent. Only an observation may
            // rebuild its uncommitted resource CAS after same-core Stop. Bind the
            // identical actual facts and original journal head; never replay its
            // effect or re-admit a claim. observe() rechecks the original core and
            // carries current Stop/unknown state into the replacement companion.
            let rebuilt = ledger::observe(service, &self.inputs.session, &saved, o)?;
            if json(&rebuilt.head)? != json(&pending.head)? {
                return Err(invalid());
            }
            self.pending = Some(rebuilt);
        } else {
            self.pending = Some(ledger::observe(service, &self.inputs.session, &saved, o)?);
        }
        self.commit(&gate)
    }
    fn fence(&mut self) -> Result<()> {
        let service = self.inputs.coordinator;
        let gate = service.store.dispatch_guard().map_err(persist)?;
        if let Some((j, c)) = &self.stop_pending {
            if c.acknowledged(&service.store, j)?.is_some() {
                self.stop_pending = None;
                return Ok(());
            }
            // An absent ACK is not permission to replace the original UUID,
            // companion or optimistic guards after an uncommitted failure.
            return self.commit_stop(&gate);
        }
        if ledger::read(service, &self.origin.request)?.is_none() {
            return Ok(());
        }
        let revision = service
            .store
            .load_projection("application.execution.stop.v1")
            .map_err(persist)?
            .map_or(0, |p| p.revision);
        let command_id = Uuid::new_v4();
        #[cfg(test)]
        hooks::STOP_IDS.with_borrow_mut(|ids| ids.push(command_id));
        let j = execution::application::Journal::stop(
            command_id,
            revision.checked_add(1).ok_or_else(invalid)?,
            json(&("applicationOwnerStopV1", self.origin.request.command_id))?,
        )?;
        if let Some(c) = execution::application::fence_one(
            &service.store,
            &self.inputs.session,
            &j,
            self.origin.request.command_id,
        )? {
            let i = c.inventory_for_journal(None);
            self.stop_pending = Some((j, c.with_inventory(i)?));
            return self.commit_stop(&gate);
        }
        Ok(())
    }
    fn commit_stop(&mut self, gate: &codeswitch_storage::DispatchGuard<'_>) -> Result<()> {
        let (j, c) = self.stop_pending.as_ref().ok_or_else(invalid)?;
        #[cfg(test)]
        if hooks::FAIL_STOP_BEFORE_COMMIT.replace(false) {
            return Err(persist("synthetic before Stop commit"));
        }
        c.commit(&self.inputs.coordinator.store, gate, j)?;
        #[cfg(test)]
        if hooks::LOSE_STOP_ACK.replace(false) {
            return Err(persist("synthetic lost Stop ACK"));
        }
        self.stop_pending = None;
        Ok(())
    }
    fn finish(&self, kind: ApplicationRunOutcome) -> Result<()> {
        let saved =
            ledger::read(self.inputs.coordinator, &self.origin.request)?.ok_or_else(invalid)?;
        // An already persisted terminal outcome is immutable historical evidence.
        // Later Stop cannot relabel that original observed outcome.
        let kind = saved.outcome.as_ref().map_or(kind, |o| o.kind);
        ledger::outcome(self.inputs.coordinator, &self.inputs.session, &saved, kind)
    }
}
impl ApplicationJournal for JournalAdapter<'_, '_> {
    fn with_claim(
        &mut self,
        c: &ApplicationClaim,
        e: &mut ClaimedApplicationEffect<'_>,
    ) -> codeswitch_workspace::Result<()> {
        match self.claim_effect(c, e) {
            Ok(()) => Ok(()),
            Err(error) => {
                self.errors = Some(error);
                Err(codeswitch_workspace::Error::ReconciliationRequired)
            }
        }
    }
    fn record_observation(
        &mut self,
        o: &ApplicationObservation,
    ) -> codeswitch_workspace::Result<()> {
        match self.observation(o) {
            Ok(()) => Ok(()),
            Err(error) => {
                self.errors = Some(error);
                Err(codeswitch_workspace::Error::ReconciliationRequired)
            }
        }
    }
}
#[cfg(test)]
pub(super) mod hooks {
    use super::*;
    use std::cell::{Cell, RefCell};
    pub(in super::super) type EffectHook = Box<dyn FnMut(&ApplicationClaim, bool) -> Result<()>>;
    pub(in super::super) type ClassificationHook = Box<dyn FnMut() -> Result<()>>;
    thread_local! {
    pub(in super::super) static CLASSIFY_FINISH:RefCell<Option<ClassificationHook>>=const{RefCell::new(None)};
    pub(in super::super) static STOP_IDS:RefCell<Vec<Uuid>>=const{RefCell::new(Vec::new())};
    pub(in super::super) static FAIL_STOP_BEFORE_COMMIT:Cell<bool>=const{Cell::new(false)};
    pub(in super::super) static LOSE_STOP_ACK:Cell<bool>=const{Cell::new(false)};
    pub(in super::super) static FAIL_BEFORE_COMMIT:Cell<u64>=const{Cell::new(0)};pub(in super::super) static LOSE_ACK:Cell<u64>=const{Cell::new(0)};pub(in super::super) static EFFECT:RefCell<Option<EffectHook>>=const{RefCell::new(None)};pub(in super::super) static AFTER:RefCell<Option<EffectHook>>=const{RefCell::new(None)};}
    pub(super) fn effect(c: &ApplicationClaim, gate: bool) -> Result<()> {
        EFFECT.with_borrow_mut(|h| if let Some(h) = h { h(c, gate) } else { Ok(()) })
    }
    pub(super) fn after_effect(c: &ApplicationClaim) -> Result<()> {
        AFTER.with_borrow_mut(|h| if let Some(h) = h { h(c, false) } else { Ok(()) })
    }
    pub(super) fn classify_finish() -> Result<()> {
        CLASSIFY_FINISH.with_borrow_mut(|h| if let Some(h) = h { h() } else { Ok(()) })
    }
}
