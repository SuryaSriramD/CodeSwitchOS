//! User-selected complete integration-check requirements. Saved records are
//! provenance, never runtime qualification, validation or final Apply consent.
use super::*;
use crate::project_checks::artifact_requests::{ApprovedCheckPin, RequestedCheckDefinition};
use codeswitch_storage::{CommitInventory, DispatchGuard};

const MAX_SELECTION_BYTES: usize = 1024 * 1024;
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SelectIntegrationChecks {
    pub command_id: Uuid,
    pub selection: ProductionSelectionRequest,
    pub expected_project_revision: u64,
    pub expected_team_revision: u64,
    pub candidate_id: Uuid,
    pub expected_candidate_revision: u64,
    pub expected_merge_digest: String,
    pub expected_selection_revision: u64,
    pub checks: Vec<ApprovedCheckPin>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IntegrationCheckSelectionRecord {
    pub revision: u64,
    pub request: SelectIntegrationChecks,
    pub requested_by: CheckProvenance,
    pub candidate_source: CheckSource,
    pub candidate_digest: String,
    pub definitions: Vec<RequestedCheckDefinition>,
    pub execution_available: bool,
}
/// Inert source identity. Every use reopens original commands and the current
/// per-candidate head; deserialization supplies no live authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IntegrationCheckSelectionBinding {
    pub project_id: Uuid,
    pub candidate_id: Uuid,
    pub command_id: Uuid,
    pub revision: u64,
    pub digest: String,
    pub source: CheckSource,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationCheckSelectionReceipt {
    pub record: IntegrationCheckSelectionRecord,
    pub binding: IntegrationCheckSelectionBinding,
    pub duplicate: bool,
}
fn key(project: Uuid, candidate: Uuid) -> String {
    format!("integration.required-checks.v1.{project}.{candidate}")
}
fn command(id: Uuid) -> String {
    format!("integration-required-checks:{id}")
}
fn invalid_selection() -> Error {
    Error::InvalidState("Exact required integration-check selection is unavailable".into())
}
fn bounded(v: &impl Serialize) -> Result<()> {
    if !bounded_metadata(v, MAX_SELECTION_BYTES)? {
        return Err(invalid_selection());
    }
    Ok(())
}
fn validate(r: &SelectIntegrationChecks) -> Result<()> {
    // Bound variable fields before cloning or looking up any source.
    if r.checks.is_empty()
        || r.checks.len() > 32
        || !bounded_metadata(r, 32 * 1024)?
        || r.command_id.is_nil()
        || r.candidate_id.is_nil()
        || r.selection.expected_project_id.is_nil()
        || r.selection.expected_team_id.is_nil()
        || r.selection.expected_selection_revision == 0
        || r.expected_project_revision == 0
        || r.expected_team_revision == 0
        || r.expected_candidate_revision != 1
        || !hash(&r.expected_merge_digest)
        || r.expected_selection_revision == u64::MAX
    {
        return Err(invalid_selection());
    }
    let mut seen = BTreeSet::new();
    for p in &r.checks {
        if p.check_id.is_nil()
            || !seen.insert(p.check_id)
            || p.catalog_revision == 0
            || p.catalog_revision != r.checks[0].catalog_revision
            || p.definition_revision == 0
            || p.definition_revision > 64
            || p.authorization_generation == 0
            || !hash(&p.definition_hash)
        {
            return Err(invalid_selection());
        }
    }
    Ok(())
}
pub(crate) fn validate_binding(b: &IntegrationCheckSelectionBinding) -> Result<()> {
    if b.project_id.is_nil()
        || b.candidate_id.is_nil()
        || b.command_id.is_nil()
        || b.revision == 0
        || !hash(&b.digest)
        || b.source.command_id.len() > 80
        || b.source.command_id != command(b.command_id)
        || b.source.event_id.len() != 36
        || Uuid::parse_str(&b.source.event_id)
            .ok()
            .is_none_or(|id| id.is_nil() || id.to_string() != b.source.event_id)
        || b.source.event_sequence == 0
        || b.source.revision != b.revision
    {
        return Err(invalid_selection());
    }
    Ok(())
}
fn source(
    store: &Store,
    r: &IntegrationCheckSelectionRecord,
) -> Result<IntegrationCandidateReceipt> {
    #[cfg(test)]
    crate::integration_checks::hooks::timing::count(
        crate::integration_checks::hooks::timing::Call::SelectionSource,
    );
    let candidate = authenticated_preparation_source(
        store,
        r.request.selection.expected_project_id,
        r.request.candidate_id,
    )?;
    if candidate.record.revision != r.request.expected_candidate_revision
        || candidate.record.merge_digest != r.request.expected_merge_digest
        || candidate.source != r.candidate_source
        || digest(&candidate.record)? != r.candidate_digest
        || json(&candidate.record.request.selection)? != json(&r.request.selection)?
    {
        return Err(invalid_selection());
    }
    Ok(candidate)
}
// Private authenticated history, never current eligibility or a restorable
// owner. Keep the candidate result already checked by source() instead of
// discarding it and reopening that same immutable history within one gate.
struct AuthenticatedSelectionHistory {
    receipt: IntegrationCheckSelectionReceipt,
    candidate: IntegrationCandidateReceipt,
}
// This pass cannot outlive its caller's held gate. It is created and consumed
// locally by current_batch; only inert projection guards leave that function.
struct SelectionReadPass<'gate, 'store> {
    _gate: &'gate DispatchGuard<'store>,
    history: AuthenticatedSelectionHistory,
}
fn original(
    store: &Store,
    project: Uuid,
    candidate: Uuid,
    id: Uuid,
) -> Result<Option<IntegrationCheckSelectionReceipt>> {
    Ok(authenticated_original(store, project, candidate, id)?.map(|h| h.receipt))
}
fn authenticated_original(
    store: &Store,
    project: Uuid,
    candidate: Uuid,
    id: Uuid,
) -> Result<Option<AuthenticatedSelectionHistory>> {
    #[cfg(test)]
    crate::integration_checks::hooks::timing::count(
        crate::integration_checks::hooks::timing::Call::SelectionOriginal,
    );
    if project.is_nil() || candidate.is_nil() || id.is_nil() {
        return Err(invalid_selection());
    }
    let Some(proof) = store
        .load_command_evidence(&key(project, candidate), &command(id))
        .map_err(persist)?
    else {
        return Ok(None);
    };
    bounded(&proof.projection)?;
    let r: IntegrationCheckSelectionRecord =
        serde_json::from_value(proof.projection.clone()).map_err(persist)?;
    validate(&r.request)?;
    if r.revision
        != r.request
            .expected_selection_revision
            .checked_add(1)
            .ok_or_else(invalid_selection)?
        || r.revision != proof.result.revision
        || r.request.command_id != id
        || r.request.candidate_id != candidate
        || r.request.selection.expected_project_id != project
        || r.requested_by.core_instance.is_nil()
        || r.requested_by.core_generation == 0
        || r.definitions.len() != r.request.checks.len()
        || r.execution_available
        || proof.events.len() != 1
        || proof.events[0].kind != "integrationRequiredChecksSelected"
        || proof.events[0].project_id != project.to_string()
        || proof.events[0].payload != proof.projection
    {
        return Err(invalid_selection());
    }
    let source_candidate = source(store, &r)?;
    for (p, d) in r.request.checks.iter().zip(&r.definitions) {
        crate::project_checks::integration_check_definition_history(store, project, p, d)?;
    }
    let binding = IntegrationCheckSelectionBinding {
        project_id: project,
        candidate_id: candidate,
        command_id: id,
        revision: r.revision,
        digest: digest(&r)?,
        source: CheckSource {
            command_id: command(id),
            event_id: proof.events[0].id.clone(),
            event_sequence: proof.events[0].sequence,
            revision: r.revision,
        },
    };
    Ok(Some(AuthenticatedSelectionHistory {
        receipt: IntegrationCheckSelectionReceipt {
            record: r,
            binding,
            duplicate: false,
        },
        candidate: source_candidate,
    }))
}
/// Authentic latest primary command, not a pointer inferred from shaped history.
fn head(
    store: &Store,
    project: Uuid,
    candidate: Uuid,
) -> Result<Option<IntegrationCheckSelectionReceipt>> {
    Ok(authenticated_head(store, project, candidate)?.map(|h| h.receipt))
}
fn authenticated_head(
    store: &Store,
    project: Uuid,
    candidate: Uuid,
) -> Result<Option<AuthenticatedSelectionHistory>> {
    let k = key(project, candidate);
    let saved = store.load_projection(&k).map_err(persist)?;
    // Scoped fixture substitution leaves actual immutable later receipts intact.
    #[cfg(test)]
    let saved = hooks::HEAD.with_borrow(|v| v.clone()).unwrap_or(saved);
    let latest = store.latest_command_id(&k).map_err(persist)?;
    let (saved, latest) = match (saved, latest) {
        (None, None) => return Ok(None),
        (Some(saved), Some(latest)) => (saved, latest),
        _ => return Err(invalid_selection()),
    };
    let id = latest
        .strip_prefix("integration-required-checks:")
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(invalid_selection)?;
    let r = authenticated_original(store, project, candidate, id)?.ok_or_else(invalid_selection)?;
    if saved.revision != r.receipt.record.revision || saved.value != json(&r.receipt.record)? {
        return Err(invalid_selection());
    }
    Ok(Some(r))
}
/// The older selected-plan loader validates shape, so fresh selection must also
/// authenticate the active project and the complete original selection receipt.
fn current_selection(
    service: &CoordinatorService,
    request: &ProductionSelectionRequest,
) -> Result<Vec<ProjectionGuard>> {
    let (_, project) = crate::service::projects::authenticated_current_project(
        &service.store,
        request.expected_project_id,
    )?;
    let (selection, guards) = service.selected_plan_bounded(request)?;
    if guards.first() != Some(&project) {
        return Err(invalid_selection());
    }
    let guard = guards.get(1).ok_or_else(invalid_selection)?;
    let (authenticated_selection, authenticated_guard, source) = service
        .authenticated_plan_selection(selection.project_id)?
        .ok_or_else(invalid_selection)?;
    if json(&authenticated_selection)? != json(&selection)? || &authenticated_guard != guard {
        return Err(invalid_selection());
    }
    if source == crate::conversations::PlanSelectionSource::LegacyPrimary {
        let saved = service
            .store
            .load_projection(&guard.key)
            .map_err(persist)?
            .ok_or_else(invalid_selection)?;
        let latest = service
            .store
            .latest_command_id(&guard.key)
            .map_err(persist)?
            .ok_or_else(invalid_selection)?;
        let evidence = service
            .store
            .load_command_evidence(&guard.key, &latest)
            .map_err(persist)?
            .ok_or_else(invalid_selection)?;
        #[cfg(test)]
        let evidence = hooks::SELECTION_PROOF
            .with_borrow(|v| v.clone())
            .unwrap_or(evidence);
        let event = evidence.events.first().ok_or_else(invalid_selection)?;
        if saved.revision != guard.expected_revision
            || saved.value != json(&selection)?
            || evidence.projection != saved.value
            || evidence.result.revision != selection.revision
            || evidence.events.len() != 1
            || event.kind != "productionPlanSelectionReserved"
            || event.project_id != selection.project_id.to_string()
            || event.sequence == 0
            || Uuid::parse_str(&event.id).ok().is_none_or(|id| id.is_nil())
            || event.payload
                != serde_json::json!({"teamId":selection.team_id,"conversationId":selection.conversation_id,"actor":"user"})
        {
            return Err(invalid_selection());
        }
    }
    Ok(guards)
}
/// Caller holds original Store dispatch gate. The historical record is separate
/// from fresh project/plan/dependency/catalog eligibility.
fn fresh(
    service: &CoordinatorService,
    session: &CoreSession,
    r: &IntegrationCheckSelectionRecord,
    exact_request_revisions: bool,
) -> Result<Vec<ProjectionGuard>> {
    let candidate = source(&service.store, r)?;
    fresh_with_source(service, session, r, &candidate, exact_request_revisions)
}
// Only callers in this module supply a source() result from this same gate.
// Current project/plan/dependency/catalog checks below are never memoized.
fn fresh_with_source(
    service: &CoordinatorService,
    session: &CoreSession,
    r: &IntegrationCheckSelectionRecord,
    candidate: &IntegrationCandidateReceipt,
    exact_request_revisions: bool,
) -> Result<Vec<ProjectionGuard>> {
    let mut authenticated_guards = current_selection(service, &r.request.selection)?;
    let project_revision = authenticated_guards
        .first()
        .ok_or_else(invalid_selection)?
        .expected_revision;
    let team = PlanRegistry::new(&service.store)
        .authenticated_snapshot(r.request.selection.expected_team_id)?
        .ok_or_else(invalid_selection)?;
    if exact_request_revisions
        && (project_revision != r.request.expected_project_revision
            || team.revision != r.request.expected_team_revision)
    {
        return Err(invalid_selection());
    }
    let mut request = candidate.record.request.clone();
    request.expected_project_revision = project_revision;
    request.expected_team_revision = team.revision;
    let current = service.integration_candidates().preparation_binding(
        session,
        r.request.candidate_id,
        &request,
    )?;
    let mut guards = current.guards;
    guards.append(&mut authenticated_guards);
    for (p, d) in r.request.checks.iter().zip(&r.definitions) {
        #[cfg(test)]
        crate::integration_checks::hooks::timing::count(
            crate::integration_checks::hooks::timing::Call::SelectionCurrentDefinition,
        );
        let (actual, more) = crate::project_checks::integration_check_definition(
            &service.store,
            r.request.selection.expected_project_id,
            p,
        )?;
        if json(&actual)? != json(d)? {
            return Err(invalid_selection());
        }
        guards.extend(more);
    }
    crate::worker_repository_input::unique_guards(guards)
}
impl IntegrationCandidates<'_> {
    /// Trusted explicit User operation. No process, blob IO, filesystem sampling,
    /// writer, final approval or inferred check result is created.
    pub fn select_required_checks_user(
        &self,
        session: &CoreSession,
        request: &SelectIntegrationChecks,
    ) -> Result<IntegrationCheckSelectionReceipt> {
        validate(request)?;
        let store = &self.coordinator.store;
        let gate = store.dispatch_guard().map_err(persist)?;
        let project = request.selection.expected_project_id;
        registered(self.coordinator, session, project)?;
        if let Some(mut saved) = original(store, project, request.candidate_id, request.command_id)?
        {
            if json(&saved.record.request)? != json(request)? {
                return Err(invalid_selection());
            }
            saved.duplicate = true;
            return Ok(saved);
        }
        let old = head(store, project, request.candidate_id)?;
        let actual = old.as_ref().map_or(0, |r| r.record.revision);
        if actual != request.expected_selection_revision {
            return Err(Error::StaleRevision {
                expected: request.expected_selection_revision,
                actual,
            });
        }
        let candidate = authenticated_preparation_source(store, project, request.candidate_id)?;
        let mut definitions = Vec::with_capacity(request.checks.len());
        for p in &request.checks {
            definitions
                .push(crate::project_checks::integration_check_definition(store, project, p)?.0);
        }
        let record = IntegrationCheckSelectionRecord {
            revision: actual.checked_add(1).ok_or_else(invalid_selection)?,
            request: request.clone(),
            requested_by: CheckProvenance {
                actor: CheckProvenanceActor::User,
                core_instance: session.instance(),
                core_generation: session.generation(),
            },
            candidate_source: candidate.source,
            candidate_digest: digest(&candidate.record)?,
            definitions,
            execution_available: false,
        };
        bounded(&record)?;
        let guards = fresh(self.coordinator, session, &record, true)?;
        let value = json(&record)?;
        #[cfg(test)]
        hooks::before()?;
        store
            .commit_with_inventory_with_dispatch(
                &gate,
                &key(project, request.candidate_id),
                actual,
                &command(request.command_id),
                &value,
                &[NewEvent::new(
                    project.to_string(),
                    "integrationRequiredChecksSelected",
                    value.clone(),
                )],
                &[],
                &guards,
                &CommitInventory::project(&project.to_string(), 1),
            )
            .map_err(persist)?;
        #[cfg(test)]
        hooks::after()?;
        original(store, project, request.candidate_id, request.command_id)?
            .ok_or_else(invalid_selection)
    }
    pub fn required_check_selection_receipt(
        &self,
        session: &CoreSession,
        project: Uuid,
        candidate: Uuid,
        command_id: Uuid,
    ) -> Result<Option<IntegrationCheckSelectionReceipt>> {
        let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
        registered(self.coordinator, session, project)?;
        let mut result = original(&self.coordinator.store, project, candidate, command_id)?;
        if let Some(r) = &mut result {
            r.duplicate = true;
        }
        Ok(result)
    }
    /// Observe current logical eligibility without qualifying a runtime, creating
    /// a writer or approving Apply. The returned receipt remains inert history;
    /// an original owner must repeat these checks at every dispatch boundary.
    pub fn inspect_required_check_selection(
        &self,
        session: &CoreSession,
        binding: &IntegrationCheckSelectionBinding,
    ) -> Result<IntegrationCheckSelectionReceipt> {
        validate_binding(binding)?;
        let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
        registered(self.coordinator, session, binding.project_id)?;
        let current = head(
            &self.coordinator.store,
            binding.project_id,
            binding.candidate_id,
        )?
        .ok_or_else(|| {
            Error::InvalidState("No required integration-check selection is saved".into())
        })?;
        if current.record.revision != binding.revision {
            return Err(Error::StaleRevision {
                expected: binding.revision,
                actual: current.record.revision,
            });
        }
        if current.binding != *binding {
            return Err(invalid_selection());
        }
        fresh(self.coordinator, session, &current.record, false)?;
        Ok(current)
    }

    pub fn current_required_check_selection(
        &self,
        session: &CoreSession,
        project: Uuid,
        candidate: Uuid,
    ) -> Result<Option<IntegrationCheckSelectionReceipt>> {
        let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
        registered(self.coordinator, session, project)?;
        head(&self.coordinator.store, project, candidate)
    }
}
/// History authentication for the batch's immutable optional association. Legacy
/// batches with no association never inherit any later selection.
pub(crate) fn authenticate_batch(
    store: &Store,
    b: &IntegrationCheckSelectionBinding,
    candidate: &IntegrationCandidateRecord,
    checks: &[ApprovedCheckPin],
    definitions: &[RequestedCheckDefinition],
) -> Result<()> {
    validate_binding(b)?;
    let saved = original(store, b.project_id, b.candidate_id, b.command_id)?
        .ok_or_else(invalid_selection)?;
    match_batch(&saved, b, candidate, checks, definitions)
}
fn match_batch(
    saved: &IntegrationCheckSelectionReceipt,
    b: &IntegrationCheckSelectionBinding,
    candidate: &IntegrationCandidateRecord,
    checks: &[ApprovedCheckPin],
    definitions: &[RequestedCheckDefinition],
) -> Result<()> {
    validate_binding(b)?;
    if saved.binding != *b
        || b.project_id != candidate.request.selection.expected_project_id
        || b.candidate_id != candidate.candidate_id
        || saved.record.candidate_digest != digest(candidate)?
        || saved.record.request.checks != checks
        || json(&saved.record.definitions)? != json(&definitions)?
    {
        return Err(invalid_selection());
    }
    Ok(())
}
/// Adds the exact current head guard at reservation, queued-claim commit and
/// each original launch/current-authority boundary. Caller holds dispatch gate.
pub(crate) fn current_batch(
    service: &CoordinatorService,
    session: &CoreSession,
    gate: &DispatchGuard<'_>,
    binding: Option<&IntegrationCheckSelectionBinding>,
    candidate: &IntegrationCandidateRecord,
    checks: &[ApprovedCheckPin],
    definitions: &[RequestedCheckDefinition],
) -> Result<Vec<ProjectionGuard>> {
    let current = authenticated_head(
        &service.store,
        candidate.request.selection.expected_project_id,
        candidate.candidate_id,
    )?;
    match (binding, current) {
        (None, None) => Ok(vec![ProjectionGuard {
            key: key(
                candidate.request.selection.expected_project_id,
                candidate.candidate_id,
            ),
            expected_revision: 0,
        }]),
        (Some(b), Some(history)) if history.receipt.binding == *b => {
            let pass = SelectionReadPass {
                _gate: gate,
                history,
            };
            match_batch(&pass.history.receipt, b, candidate, checks, definitions)?;
            let mut guards = fresh_with_source(
                service,
                session,
                &pass.history.receipt.record,
                &pass.history.candidate,
                false,
            )?;
            guards.push(ProjectionGuard {
                key: key(b.project_id, b.candidate_id),
                expected_revision: b.revision,
            });
            Ok(guards)
        }
        _ => Err(invalid_selection()),
    }
}
#[cfg(test)]
pub(crate) mod hooks {
    use super::*;
    thread_local! {pub(crate) static FAIL_BEFORE:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};pub(crate) static LOSE_ACK:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};}
    thread_local! {
        pub(crate) static SELECTION_PROOF: std::cell::RefCell<Option<CommandEvidence>> = const { std::cell::RefCell::new(None) };
        pub(crate) static HEAD: std::cell::RefCell<Option<Option<codeswitch_storage::Projection>>> = const { std::cell::RefCell::new(None) };
    }
    /// Exact pre-reuse current_batch composition from frozen baseline V1.
    /// It independently reauthenticates real Store records as the guard oracle.
    pub(crate) fn unreused_current_batch(
        service: &CoordinatorService,
        session: &CoreSession,
        binding: Option<&IntegrationCheckSelectionBinding>,
        candidate: &IntegrationCandidateRecord,
        checks: &[ApprovedCheckPin],
        definitions: &[RequestedCheckDefinition],
    ) -> Result<Vec<ProjectionGuard>> {
        let current = head(
            &service.store,
            candidate.request.selection.expected_project_id,
            candidate.candidate_id,
        )?;
        match (binding, current) {
            (None, None) => Ok(vec![ProjectionGuard {
                key: key(
                    candidate.request.selection.expected_project_id,
                    candidate.candidate_id,
                ),
                expected_revision: 0,
            }]),
            (Some(b), Some(r)) if r.binding == *b => {
                authenticate_batch(&service.store, b, candidate, checks, definitions)?;
                let mut guards = fresh(service, session, &r.record, false)?;
                guards.push(ProjectionGuard {
                    key: key(b.project_id, b.candidate_id),
                    expected_revision: b.revision,
                });
                Ok(guards)
            }
            _ => Err(invalid_selection()),
        }
    }
    pub(super) fn before() -> Result<()> {
        if FAIL_BEFORE.replace(false) {
            Err(persist("injected selection pre-commit failure"))
        } else {
            Ok(())
        }
    }
    pub(super) fn after() -> Result<()> {
        if LOSE_ACK.replace(false) {
            Err(persist("injected selection committed ACK loss"))
        } else {
            Ok(())
        }
    }
}
