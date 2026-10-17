use super::*;
use codeswitch_storage::{NewEvent, Store};
pub(super) const MAX_RECORD: usize = 1024 * 1024;
// Each raw control byte can expand to six JSON bytes. The empty compact
// envelope with `false` is longest (the `true` spelling is one byte shorter).
pub(super) const MAX_OUTPUT: usize = 6 * codeswitch_runner::MAX_CAPTURE_BYTES
    + b"{\"stdout\":\"\",\"stderr\":\"\",\"lossyUtf8\":false}".len();
const MAX_REVISION: u64 = 68;
pub(super) fn key(id: Uuid) -> String {
    format!("integration.check.batch.v1.{id}")
}
pub(super) fn binding_key(id: Uuid) -> String {
    format!("integration.check.workspace.v1.{id}")
}
pub(super) fn prefix(id: Uuid) -> String {
    format!("integration-check:{id}:")
}
pub(super) fn command(id: Uuid, revision: u64) -> String {
    format!("{}{revision:03}", prefix(id))
}
pub(super) fn domain(id: Uuid) -> String {
    format!("integration-check:{id}")
}
pub(super) fn validate_request(r: &BeginIntegrationChecks) -> Result<()> {
    if r.command_id.is_nil()
        || r.expected_preparation_revision != 5
        || r.expected_candidate_revision != 1
        || !valid_hash(&r.expected_merge_digest)
        || r.expected_resource_policy_revision == 0
        || r.checks.is_empty()
        || r.checks.len() > 32
    {
        return Err(invalid());
    }
    let mut ids = std::collections::BTreeSet::new();
    for p in &r.checks {
        if p.check_id.is_nil()
            || !ids.insert(p.check_id)
            || p.catalog_revision == 0
            || p.definition_revision == 0
            || p.definition_revision > 64
            || p.authorization_generation == 0
            || !valid_hash(&p.definition_hash)
            || p.catalog_revision != r.checks[0].catalog_revision
        {
            return Err(invalid());
        }
    }
    bounded(r)?;
    Ok(())
}
pub(super) fn immutable(r: &IntegrationCheckRecord) -> Result<String> {
    let legacy = (
        &r.request,
        &r.preparation,
        &r.prepared_source,
        &r.requested_by,
        &r.definitions,
        &r.policy,
        r.runtime_id,
        &r.runtime_digest,
        r.synthetic_runtime,
        r.execution_budget_ms,
        &r.scope,
    );
    match &r.required_selection {
        None => digest(&legacy),
        Some(binding) => digest(&("integrationChecksRequiredSelectionV1", legacy, binding)),
    }
}
pub(super) fn validate(r: &IntegrationCheckRecord) -> Result<()> {
    validate_request(&r.request)?;
    if r.revision == 0
        || r.revision > MAX_REVISION
        || r.execution_available
        || r.runtime_id.is_nil()
        || !valid_hash(&r.runtime_digest)
        || r.definitions.len() != r.request.checks.len()
        || r.results.len() > r.definitions.len()
        || r.execution_budget_ms == 0
        || r.execution_budget_ms > 3_630_000
        || r.policy.max_batch_runtime_ms > 3_630_000
        || !(1..=30_000).contains(&r.policy.admission_timeout_ms)
        || r.execution_budget_ms > r.policy.max_batch_runtime_ms
        || r.policy.revision != r.request.expected_resource_policy_revision
        || r.policy.max_active_batches != 1
        || r.policy.max_capture_bytes == 0
        || r.policy.max_capture_bytes > codeswitch_runner::MAX_CAPTURE_BYTES
        || r.lease.generation == 0
        || r.scope != r.lease.scope
        || r.preparation.revision != 5
        || r.preparation.phase != IntegrationPreparationPhase::Prepared
        || r.preparation.source_candidate.merge_digest != r.request.expected_merge_digest
        || r.requested_by.core_instance != r.preparation.requested_by.core_instance
        || r.requested_by.core_generation != r.preparation.requested_by.core_generation
    {
        return Err(invalid());
    }
    for (i, definition) in r.definitions.iter().enumerate() {
        if definition.pin != r.request.checks[i]
            || !valid_hash(&definition.command_digest)
            || !valid_hash(&definition.program_digest)
            || !valid_hash(&definition.environment_digest)
        {
            return Err(invalid());
        }
    }
    let runtime = r
        .definitions
        .iter()
        .try_fold(0u64, |n, d| n.checked_add(d.approved.definition.timeout_ms))
        .ok_or_else(invalid)?;
    if runtime > 3_600_000
        || runtime.checked_add(r.policy.admission_timeout_ms) != Some(r.execution_budget_ms)
    {
        return Err(invalid());
    }
    if let Some(claim) = &r.claim {
        if claim.index != 0
            || !valid_hash(&claim.launch_digest)
            || claim.authority_digest != immutable(r)?
            || claim.max_runtime_ms == 0
            || claim.max_runtime_ms != r.definitions[0].approved.definition.timeout_ms
        {
            return Err(invalid());
        }
    }
    for (i, result) in r.results.iter().enumerate() {
        let (action, dispatch, runner) = ids(r.request.command_id, i);
        if result.index != i
            || (result.action_id, result.dispatch_id, result.runner_instance)
                != (action, dispatch, runner)
            || r.claim
                .as_ref()
                .is_none_or(|c| result.launch_digest != c.launch_digest || c.index != i)
            || result.candidate_validated
            || result.descendant_quiescence_verified
            || result.workspace_reconciled
            || result
                .raw_output_digest
                .as_ref()
                .is_some_and(|h| !valid_hash(h))
            || result
                .output
                .as_ref()
                .is_some_and(|b| !valid_hash(&b.hash) || b.size > MAX_OUTPUT as u64)
        {
            return Err(invalid());
        }
    }
    let valid = match r.phase {
        IntegrationCheckPhase::Reserved => {
            r.revision == 1 && r.results.is_empty() && r.active_index.is_none() && r.claim.is_none()
        }
        IntegrationCheckPhase::LaunchClaimed => {
            r.active_index == Some(r.results.len())
                && r.results.len() < r.definitions.len()
                && r.claim.is_some()
        }
        IntegrationCheckPhase::Observed => !r.results.is_empty() && r.active_index.is_none(),
        IntegrationCheckPhase::Finished => r.active_index.is_none(),
    };
    if !valid {
        return Err(invalid());
    }
    bounded(r)?;
    Ok(())
}
pub(super) fn read(store: &Store, id: Uuid) -> Result<Option<IntegrationCheckReceipt>> {
    Ok(read_with_observation(store, id, None, None)?.0)
}
// Consumed only by current()'s synchronous read-only composition. The guard
// also allows writes, so this proof must never cross a mutation or be retained
// for a later poll. All standalone history reads keep full authentication.
pub(super) fn read_with_prepared(
    store: &Store,
    id: Uuid,
    gate: &codeswitch_storage::DispatchGuard<'_>,
    prepared: BindingReadPass<'_, '_>,
) -> Result<Option<IntegrationCheckReceipt>> {
    prepared.validate_guard(store, gate)?;
    Ok(read_with_observation(store, id, None, Some(prepared))?.0)
}
pub(super) fn observation(
    store: &Store,
    id: Uuid,
    index: usize,
) -> Result<Option<AuthenticatedCheckObservation>> {
    let (receipt, observation) = read_with_observation(store, id, Some(index), None)?;
    if receipt.is_none() {
        return Err(invalid());
    }
    Ok(observation)
}
// Exactly the existing full ledger validation. The optional observation is
// selected during that same authenticated traversal; no unchecked reread and
// no mutation, current-selection requirement or new positive result is added.
fn read_with_observation(
    store: &Store,
    id: Uuid,
    index: Option<usize>,
    mut prepared_pass: Option<BindingReadPass<'_, '_>>,
) -> Result<(
    Option<IntegrationCheckReceipt>,
    Option<AuthenticatedCheckObservation>,
)> {
    if id.is_nil() {
        return Err(invalid());
    }
    let p = store.load_projection(&key(id)).map_err(persistence)?;
    let commands = store
        .command_ids_with_prefix(&prefix(id), MAX_REVISION as usize + 1)
        .map_err(persistence)?;
    let events = store
        .replay(&domain(id), 0, 2 * MAX_REVISION as usize + 1)
        .map_err(persistence)?;
    let Some(p) = p else {
        return if commands.is_empty() && events.is_empty() {
            Ok((None, None))
        } else {
            Err(invalid())
        };
    };
    if p.revision == 0
        || p.revision > MAX_REVISION
        || events.len() != 2 * p.revision as usize
        || commands != (1..=p.revision).map(|r| command(id, r)).collect::<Vec<_>>()
    {
        return Err(invalid());
    }
    let mut prior: Option<IntegrationCheckRecord> = None;
    let mut latest = None;
    let mut observation = None;
    for revision in 1..=p.revision {
        let e = store
            .load_command_evidence(&key(id), &command(id, revision))
            .map_err(persistence)?
            .ok_or_else(invalid)?;
        bounded(&e.projection)?;
        let r: IntegrationCheckRecord =
            serde_json::from_value(e.projection.clone()).map_err(persistence)?;
        validate(&r)?;
        if r.request.command_id != id
            || r.revision != revision
            || e.result.revision != revision
            || e.events.len() != if revision == 1 { 3 } else { 2 }
            || e.events[0] != events[2 * (revision as usize - 1)]
            || e.events[1] != events[2 * (revision as usize - 1) + 1]
            || e.events[0].project_id != domain(id)
            || e.events[0].kind != "integrationCheckProgress"
            || e.events[0].payload != e.projection
            || e.events[1].kind != "integrationCheckReservation"
        {
            return Err(invalid());
        }
        let run: crate::execution::CheckExecutionRun =
            serde_json::from_value(e.events[1].payload.clone()).map_err(persistence)?;
        if run.id != id
            || run.project_id != r.preparation.command.selection.expected_project_id
            || run.workspace_id != r.preparation.workspace_id
            || run.candidate_id != r.preparation.command.candidate_id
            || run.immutable_digest != immutable(&r)?
            || run.lease != r.lease
            || run.result_count as usize != r.results.len()
            || run.claim_count as usize != r.results.len() + usize::from(r.active_index.is_some())
            || run.unknown != matches!(r.lease.state, LeaseState::ReconciliationRequired)
            || e.events[1].project_id != domain(id)
        {
            return Err(invalid());
        }
        if let Some(old) = &prior {
            if immutable(old)? != immutable(&r)?
                || r.results.len() < old.results.len()
                || value(&r.results[..old.results.len()])? != value(&old.results)?
                || old
                    .claim
                    .as_ref()
                    .is_some_and(|c| r.claim.as_ref() != Some(c))
                || old.lease.generation != r.lease.generation
                || (old.stop_requested && !r.stop_requested)
            {
                return Err(invalid());
            }
            let allowed = match (old.phase, r.phase) {
                (IntegrationCheckPhase::Reserved, IntegrationCheckPhase::LaunchClaimed) => {
                    r.results.is_empty()
                }
                (IntegrationCheckPhase::LaunchClaimed, IntegrationCheckPhase::Observed) => {
                    r.results.len() == old.results.len() + 1
                }
                (IntegrationCheckPhase::Observed, IntegrationCheckPhase::Finished) => {
                    r.results.len() == old.results.len()
                }
                (IntegrationCheckPhase::Reserved, IntegrationCheckPhase::Finished) => {
                    r.results.is_empty()
                }
                _ => false,
            };
            if !allowed {
                return Err(invalid());
            }
        } else {
            let (prepared, source) = match prepared_pass.take() {
                Some(pass) => pass.into_history(
                    r.preparation.command.selection.expected_project_id,
                    r.preparation.command.candidate_id,
                    r.preparation.workspace_id,
                )?,
                None => super::super::read_journal(store, r.preparation.workspace_id)?
                    .ok_or_else(invalid)?,
            };
            if value(&prepared.record)? != value(&r.preparation)?
                || source != r.prepared_source
                || source.event_sequence >= e.events[0].sequence
            {
                return Err(invalid());
            }
            let project = r.preparation.command.selection.expected_project_id;
            for d in &r.definitions {
                crate::project_checks::integration_check_definition_history(
                    store,
                    project,
                    &d.pin,
                    &d.approved,
                )?;
            }
            if let Some(binding) = &r.required_selection {
                crate::integration_candidate::check_selection::authenticate_batch(
                    store,
                    binding,
                    &r.preparation.source_candidate,
                    &r.request.checks,
                    &r.definitions
                        .iter()
                        .map(|d| d.approved.clone())
                        .collect::<Vec<_>>(),
                )?;
            }
        }
        if revision == p.revision {
            if p.value != e.projection {
                return Err(invalid());
            }
            let binding = store
                .load_projection(&binding_key(r.preparation.workspace_id))
                .map_err(persistence)?
                .ok_or_else(invalid)?;
            if binding.revision != 1 || binding.value != serde_json::json!({"commandId":id}) {
                return Err(invalid());
            }
            latest = Some(IntegrationCheckReceipt {
                record: r.clone(),
                source: CheckSource {
                    command_id: command(id, revision),
                    event_id: e.events[0].id.clone(),
                    event_sequence: e.events[0].sequence,
                    revision,
                },
                history_only: true,
                duplicate: false,
                execution_available: false,
            });
        }
        if observation.is_none()
            && r.phase == IntegrationCheckPhase::Observed
            && index.is_some_and(|i| {
                r.results.get(i).is_some()
                    && prior.as_ref().is_some_and(|old| old.results.len() == i)
            })
        {
            // Full source/prepared/definition/claim/reservation validation above
            // must finish before this data is returned to an inbox adapter.
            observation = Some(AuthenticatedCheckObservation {
                record: r.clone(),
                proof: e,
            });
        }
        prior = Some(r);
    }
    Ok((latest, observation))
}
pub(super) fn event(
    record: &IntegrationCheckRecord,
    run: &crate::execution::CheckExecutionRun,
) -> Result<Vec<NewEvent>> {
    let mut events = vec![
        NewEvent::new(
            domain(record.request.command_id),
            "integrationCheckProgress",
            value(record)?,
        ),
        NewEvent::new(
            domain(record.request.command_id),
            "integrationCheckReservation",
            value(run)?,
        ),
    ];
    if record.revision == 1 {
        events.push(crate::execution::checks::reservation_event(run)?);
    }
    Ok(events)
}
pub(super) fn ids(batch: Uuid, index: usize) -> (Uuid, Uuid, Uuid) {
    crate::execution::checks::ids(batch, index)
}
pub(super) fn bounded(value: &(impl Serialize + ?Sized)) -> Result<()> {
    struct Limit(usize);
    impl std::io::Write for Limit {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_add(b.len())
                .filter(|n| *n <= MAX_RECORD)
                .ok_or_else(|| std::io::Error::other("check record limit"))?;
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Limit(0), value).map_err(|_| invalid())
}
pub(super) fn value(v: &(impl Serialize + ?Sized)) -> Result<serde_json::Value> {
    bounded(v)?;
    serde_json::to_value(v).map_err(persistence)
}
pub(super) fn digest(v: &(impl Serialize + ?Sized)) -> Result<String> {
    bounded(v)?;
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(v).map_err(persistence)?)
    ))
}
fn valid_hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(super) fn invalid() -> Error {
    Error::Permission("Exact integration check evidence or original owner is unavailable".into())
}
