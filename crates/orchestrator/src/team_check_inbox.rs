//! Original check-command observations for the exact supervisor generation.
//! No result here proves complete checks, descendant quiescence or Apply consent.
use super::*;
use crate::integration_checks::{
    self, AuthenticatedCheckObservation, CheckCommandOutcome, IntegrationCheckResult,
};
use crate::project_checks::artifact_requests::ApprovedCheckPin;

pub(crate) const BATCH_PREFIX: &str = "integration.check.batch.v1.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckInboxDisposition {
    PendingObservation,
    Routed,
    AlreadyRouted,
    HistoricalPlan,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Detail {
    version: u8,
    batch_id: Uuid,
    candidate_id: Uuid,
    candidate_revision: u64,
    merge_digest: String,
    check: ApprovedCheckPin,
    required_check_count: usize,
    result: IntegrationCheckResult,
    synthetic_runtime: bool,
    team_source: InboxSourceReference,
    execution_available: bool,
}
// The original plan record is authenticated data, never restored current authority.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PlanRecord {
    snapshot: TeamPlanSnapshot,
    command_digest: String,
}

impl TeamInboxService<'_> {
    /// One discovered immutable key. Historical ACK lookup precedes current plan
    /// eligibility; an old route never grants fresh admission or a new recipient.
    pub(crate) fn reconcile_check(
        &self,
        session: &CoreSession,
        batch: Uuid,
    ) -> Result<CheckInboxDisposition> {
        core(self.store, session)?;
        let Some(observation) =
            integration_checks::authenticated_observation(self.store, batch, 0)?
        else {
            return Ok(CheckInboxDisposition::PendingObservation);
        };
        let record = observation.record();
        let candidate = &record.preparation.source_candidate;
        let source = source_reference(batch, &observation)?;
        let id = digest(&(
            1u8,
            candidate.request.selection.expected_team_id,
            candidate.request.approved_plan_revision,
            &candidate.request.approved_plan_hash,
            &source,
        ))?;
        if self.route_record(&id)?.is_some() {
            core(self.store, session)?;
            return Ok(CheckInboxDisposition::AlreadyRouted);
        }
        // Snapshot authentication and its latest immutable source must describe
        // the same current plan. The existing route writer commits with the exact
        // plan/core revisions after this short gate is released.
        let gate = self.store.dispatch_guard().map_err(storage_error)?;
        let execution = core(self.store, session)?;
        let team_id = candidate.request.selection.expected_team_id;
        let Some(team) = PlanRegistry::new(self.store).authenticated_snapshot(team_id)? else {
            return Err(invalid());
        };
        if !matches_team(&observation, &team) {
            return Ok(CheckInboxDisposition::HistoricalPlan);
        }
        let plan_key = plans::projection_key(team_id);
        let plan_command = self
            .store
            .latest_command_id(&plan_key)
            .map_err(storage_error)?
            .ok_or_else(invalid)?;
        let proof = self
            .store
            .load_command_evidence(&plan_key, &plan_command)
            .map_err(storage_error)?
            .ok_or_else(invalid)?;
        let team_source = reference(&plan_key, &plan_command, &proof)?;
        let targets = recipients(&team)?
            .into_iter()
            .filter(|r| r.role == InboxRole::Supervisor)
            .collect::<Vec<_>>();
        let update = make_update(&observation, &team, team_source)?;
        if targets.len() != 1 || update.update_id != id {
            return Err(invalid());
        }
        drop(gate);
        let routed = self.route_prepared(session, &team, &execution, update, targets)?;
        Ok(if routed.duplicate {
            CheckInboxDisposition::AlreadyRouted
        } else {
            CheckInboxDisposition::Routed
        })
    }
}

fn matches_team(observation: &AuthenticatedCheckObservation, team: &TeamPlanSnapshot) -> bool {
    let request = &observation.record().preparation.source_candidate.request;
    team.team_id == request.selection.expected_team_id
        && team.project_id == request.selection.expected_project_id
        && team.revision == request.expected_team_revision
        && team.status == TeamPlanStatus::Approved
        && team.approved.as_ref().is_some_and(|approved| {
            approved.revision == request.approved_plan_revision
                && approved.content_hash == request.approved_plan_hash
                && approved.assignments.len() == request.artifacts.len()
                && request.artifacts.iter().all(|pin| {
                    approved.assignments.iter().any(|a| {
                        a.id == pin.assignment_id && a.generation == pin.assignment_generation
                    })
                })
        })
}
fn reference(key: &str, command: &str, proof: &CommandEvidence) -> Result<InboxSourceReference> {
    let event = proof.events.first().ok_or_else(invalid)?;
    Ok(InboxSourceReference {
        projection_key: key.into(),
        command_id: command.into(),
        revision: proof.result.revision,
        event_id: event.id.parse().map_err(|_| invalid())?,
        event_sequence: event.sequence,
        event_kind: event.kind.clone(),
        recorded_at: event.recorded_at.clone(),
        event_digest: digest(event)?,
        projection_digest: digest(&proof.projection)?,
    })
}
fn source_reference(
    batch: Uuid,
    observation: &AuthenticatedCheckObservation,
) -> Result<InboxSourceReference> {
    let record = observation.record();
    reference(
        &format!("{BATCH_PREFIX}{batch}"),
        &format!("integration-check:{batch}:{:03}", record.revision),
        observation.proof(),
    )
}
fn title(outcome: CheckCommandOutcome) -> &'static str {
    match outcome {
        CheckCommandOutcome::ExitZero => "Check command exited zero; candidate unvalidated",
        CheckCommandOutcome::ExitNonzero => "Check command failed; candidate unvalidated",
        CheckCommandOutcome::Interrupted => "Check command interrupted; candidate unvalidated",
        CheckCommandOutcome::Unknown => "Check command outcome unknown; candidate unvalidated",
    }
}
fn make_update(
    observation: &AuthenticatedCheckObservation,
    team: &TeamPlanSnapshot,
    team_source: InboxSourceReference,
) -> Result<TeamInboxUpdate> {
    if !matches_team(observation, team) {
        return Err(invalid());
    }
    let record = observation.record();
    let result = record.results.first().ok_or_else(invalid)?;
    let candidate = &record.preparation.source_candidate;
    let detail = Detail {
        version: 1,
        batch_id: record.request.command_id,
        candidate_id: candidate.candidate_id,
        candidate_revision: candidate.revision,
        merge_digest: candidate.merge_digest.clone(),
        check: record.request.checks[0].clone(),
        required_check_count: record.request.checks.len(),
        result: result.clone(),
        synthetic_runtime: record.synthetic_runtime,
        team_source,
        execution_available: false,
    };
    let text = serde_json::to_string(&detail).map_err(persist)?;
    if text.len() > MAX_DETAIL {
        return Err(invalid());
    }
    let mut update = TeamInboxUpdate {
        update_id: String::new(),
        project_id: team.project_id,
        conversation_id: team.conversation_id,
        team_id: team.team_id,
        approved_plan_revision: candidate.request.approved_plan_revision,
        approved_plan_hash: candidate.request.approved_plan_hash.clone(),
        author: InboxAuthor::Core,
        source: source_reference(record.request.command_id, observation)?,
        source_detail_scope: InboxSourceDetailScope::IntegrationCheck,
        evidence_kind: EvidenceKind::Observed,
        title: title(result.outcome).into(),
        detail: text,
        detail_truncated: false,
        // Actual command observation. Synthetic qualification is explicit in the
        // typed detail, not represented as native qualification or validated work.
        simulation: false,
        instruction: false,
    };
    update.update_id = update_id(&update)?;
    Ok(update)
}
fn historical_team(store: &Store, source: &InboxSourceReference) -> Result<TeamPlanSnapshot> {
    // Preserve the old one-event source authentication for this plan companion.
    verify_source(store, source)?;
    let proof = store
        .load_command_evidence(&source.projection_key, &source.command_id)
        .map_err(storage_error)?
        .ok_or_else(invalid)?;
    let stored: PlanRecord =
        serde_json::from_value(proof.projection.clone()).map_err(|_| invalid())?;
    let team = stored.snapshot;
    let e = &proof.events[0];
    let operation = e
        .payload
        .get("operation")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(invalid)?;
    let expected = serde_json::json!({
        "teamId":team.team_id,"conversationId":team.conversation_id,"revision":team.revision,
        "commandId":source.command_id,"operation":operation,"status":team.status,
        "supervisorId":team.supervisor_id,"supervisorGeneration":team.supervisor_generation,
        "objectiveRevision":team.objective_revision,"draftRevision":team.draft_revision,
        "draftHash":team.draft.as_ref().map(|p|&p.content_hash),
        "approvedPlanRevision":team.approved.as_ref().map(|p|p.revision),
        "assignmentGenerations":team.draft.as_ref().map(|p|p.assignments.iter().map(|a|(a.id,a.generation)).collect::<Vec<_>>()),
        "provenance":team.last_change,"evidenceKind":"observed","assignmentEvidenceKind":"declared",
        "simulation":false,"executionEligible":false
    });
    if source.projection_key != plans::projection_key(team.team_id)
        || source.revision != team.revision
        || !is_digest(&stored.command_digest)
        || !matches!(
            operation,
            "register" | "propose" | "approve" | "updateObjective" | "replaceSupervisor" | "stop"
        )
        || e.kind != "teamPlanChanged"
        || e.project_id != team.project_id.to_string()
        || e.payload != expected
        || e.recorded_at != source.recorded_at
    {
        return Err(invalid());
    }
    Ok(team)
}
/// Exact-cardinality branch: the original Observed command has the progress and
/// reservation events. Its full ledger, claim and source history authenticate
/// both; merely shaped JSON or another two-event command cannot enter here.
pub(super) fn verify_route(store: &Store, route: &RouteRecord) -> Result<()> {
    let update = &route.update;
    if update.source_detail_scope != InboxSourceDetailScope::IntegrationCheck {
        return Err(invalid());
    }
    let d: Detail = serde_json::from_str(&update.detail).map_err(|_| invalid())?;
    let observation =
        integration_checks::authenticated_observation(store, d.batch_id, d.result.index)?
            .ok_or_else(invalid)?;
    let team = historical_team(store, &d.team_source)?;
    let expected = make_update(&observation, &team, d.team_source)?;
    let targets = recipients(&team)?
        .into_iter()
        .filter(|r| r.role == InboxRole::Supervisor)
        .collect::<Vec<_>>();
    if observation.proof().events.len() != 2
        || route.team_revision != team.revision
        || update != &expected
        || targets.len() != 1
        || route.heads.len() != 1
        || route.heads[0].recipient != targets[0]
    {
        return Err(invalid());
    }
    Ok(())
}
pub(crate) fn authenticated_outcome(
    store: &Store,
    entry: &RecipientInboxEntry,
) -> Result<Option<CheckCommandOutcome>> {
    if entry.update.source_detail_scope != InboxSourceDetailScope::IntegrationCheck {
        return Ok(None);
    }
    let original = TeamInboxService::new(store).context_entry(&entry.recipient, entry.sequence)?;
    if original != *entry
        || entry.recipient.role != InboxRole::Supervisor
        || entry.update.author != InboxAuthor::Core
        || entry.update.evidence_kind != EvidenceKind::Observed
    {
        return Err(invalid());
    }
    let detail: Detail = serde_json::from_str(&original.update.detail).map_err(|_| invalid())?;
    Ok(Some(detail.result.outcome))
}

#[cfg(test)]
pub(crate) fn with_route_fault<T>(stage: &'static str, f: impl FnOnce() -> T) -> T {
    struct Reset(Option<&'static str>);
    impl Drop for Reset {
        fn drop(&mut self) {
            FIXTURE_FAULT.with_borrow_mut(|v| *v = self.0);
        }
    }
    let _reset = Reset(FIXTURE_FAULT.with_borrow_mut(|v| v.replace(stage)));
    f()
}
