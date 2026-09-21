//! Fresh check history/reference attribution. Expected bytes are not a result,
//! a physical-file guarantee, a reconstructed owner or execution authority.
use super::*;
use codeswitch_storage::{
    CommitInventory, DispatchGuard, InventoryAttribution, InventoryOwnership, InventoryResource,
};
use std::collections::BTreeMap;

const STAGE_LIMIT: usize = ledger::MAX_RECORD + 4096;
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExpectedOutput {
    schema: u32,
    predecessor: CheckSource,
    record: IntegrationCheckRecord,
}
fn stage_key(record: &IntegrationCheckRecord) -> String {
    format!(
        "integration.check.output-publication.v1.{}.{:03}",
        record.request.command_id, record.revision
    )
}
fn stage_command(record: &IntegrationCheckRecord) -> String {
    format!(
        "integration-check-output-publication:{}:{:03}",
        record.request.command_id, record.revision
    )
}
fn stage_value(expected: &ExpectedOutput) -> Result<serde_json::Value> {
    struct Limit(usize);
    impl std::io::Write for Limit {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_add(bytes.len())
                .filter(|n| *n <= STAGE_LIMIT)
                .ok_or_else(|| std::io::Error::other("check publication limit"))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Limit(0), expected).map_err(|_| invalid())?;
    serde_json::to_value(expected).map_err(persistence)
}
fn application() -> InventoryAttribution {
    InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    }
}
fn attribution(record: &IntegrationCheckRecord) -> Result<InventoryAttribution> {
    let mut attribution = InventoryAttribution::project(
        record
            .preparation
            .command
            .selection
            .expected_project_id
            .to_string(),
    );
    let mut refs = BTreeMap::new();
    for reference in std::iter::once(&record.preparation.source_candidate.frozen_record)
        .chain(record.results.iter().filter_map(|r| r.output.as_ref()))
    {
        if let Some(size) = refs.insert(reference.hash.clone(), reference.size) {
            if size != reference.size {
                return Err(invalid());
            }
        }
    }
    attribution.resources = refs
        .into_iter()
        .map(|(hash, size)| InventoryResource::blob(&BlobRef { hash, size }))
        .collect();
    Ok(attribution)
}

/// Existing full ledger authentication is also the historical ACK path. Do not
/// add stage/inventory/current eligibility conditions to an already saved ACK.
pub(super) fn acknowledged(store: &Store, pending: &Pending) -> Result<bool> {
    let saved = ledger::read(store, pending.record.request.command_id)?;
    if let Some(saved) = saved.filter(|s| s.record.revision >= pending.record.revision) {
        if value(&saved.record)? != value(&pending.record)? {
            return Err(invalid());
        }
        return Ok(true);
    }
    Ok(false)
}

/// Same-gate original proof and exact predecessor, independent of current UI
/// selection or continued eligibility. Historical observations after Stop stay
/// attributable. Fresh reservation/launch current checks remain in the owner.
fn authenticate(store: &Store, pending: &Pending) -> Result<Option<CheckSource>> {
    let r = &pending.record;
    ledger::validate(r)?;
    let run = &pending.run;
    if run.id != r.request.command_id
        || run.project_id != r.preparation.command.selection.expected_project_id
        || run.workspace_id != r.preparation.workspace_id
        || run.candidate_id != r.preparation.command.candidate_id
        || run.immutable_digest != ledger::immutable(r)?
        || run.lease != r.lease
        || run.result_count as usize != r.results.len()
        || run.claim_count as usize != r.results.len() + usize::from(r.active_index.is_some())
        || run.unknown != matches!(r.lease.state, LeaseState::ReconciliationRequired)
    {
        return Err(invalid());
    }
    let prior = ledger::read(store, r.request.command_id)?;
    match prior {
        Some(prior) => {
            let old = &prior.record;
            if old.revision.checked_add(1) != Some(r.revision)
                || ledger::immutable(old)? != ledger::immutable(r)?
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
            let transition = match (old.phase, r.phase) {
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
            if !transition {
                return Err(invalid());
            }
            Ok(Some(prior.source))
        }
        None => {
            if r.revision != 1 || r.phase != IntegrationCheckPhase::Reserved {
                return Err(invalid());
            }
            let (prepared, source) = super::super::read_journal(store, r.preparation.workspace_id)?
                .ok_or_else(invalid)?;
            if value(&prepared.record)? != value(&r.preparation)? || source != r.prepared_source {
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
            Ok(None)
        }
    }
}
fn expected(store: &Store, pending: &Pending) -> Result<ExpectedOutput> {
    let predecessor = authenticate(store, pending)?.ok_or_else(invalid)?;
    let r = &pending.record;
    let reference = r
        .results
        .last()
        .and_then(|r| r.output.as_ref())
        .ok_or_else(invalid)?;
    let bytes = pending.blob.as_ref().ok_or_else(invalid)?;
    if r.phase != IntegrationCheckPhase::Observed
        || bytes.len() > ledger::MAX_OUTPUT
        || reference.size != bytes.len() as u64
        || reference.hash != format!("{:x}", Sha256::digest(bytes))
    {
        return Err(invalid());
    }
    Ok(ExpectedOutput {
        schema: 1,
        predecessor,
        record: r.clone(),
    })
}
fn read_exact(store: &Store, expected: &ExpectedOutput) -> Result<Option<ProjectionGuard>> {
    let record = &expected.record;
    let key = stage_key(record);
    let command = stage_command(record);
    let head = store.load_projection(&key).map_err(persistence)?;
    let latest = store.latest_command_id(&key).map_err(persistence)?;
    let events = store.replay(&command, 0, 2).map_err(persistence)?;
    let Some(head) = head else {
        return if latest.is_none() && events.is_empty() {
            Ok(None)
        } else {
            Err(invalid())
        };
    };
    let proof = store
        .load_command_evidence(&key, &command)
        .map_err(persistence)?
        .ok_or_else(invalid)?;
    let value = stage_value(expected)?;
    if head.revision != 1
        || latest.as_deref() != Some(command.as_str())
        || head.value != value
        || proof.projection != value
        || proof.result.revision != 1
        || proof.events.len() != 1
        || events != proof.events
        || events[0].project_id != command
        || events[0].kind != "integrationCheckOutputExpected"
        || events[0].payload != value
        || events[0].sequence <= expected.predecessor.event_sequence
    {
        return Err(invalid());
    }
    Ok(Some(ProjectionGuard {
        key,
        expected_revision: 1,
    }))
}
/// Returns true only for an original final ACK that arrived before this gate.
/// No blob IO is performed under the gate; only bounded original metadata.
pub(super) fn stage(store: &Store, gate: &DispatchGuard<'_>, pending: &Pending) -> Result<bool> {
    if acknowledged(store, pending)? {
        return Ok(true);
    }
    let expected = expected(store, pending)?;
    if read_exact(store, &expected)?.is_some() {
        return Ok(false);
    }
    let attribution = attribution(&pending.record)?;
    let inventory = CommitInventory {
        primary: attribution.clone(),
        command: attribution.clone(),
        companions: BTreeMap::new(),
        events: vec![attribution],
    };
    let guards = vec![ProjectionGuard {
        key: ledger::key(pending.record.request.command_id),
        expected_revision: pending.record.revision - 1,
    }];
    // A test-only stale CAS exercises rollback of both stage and attribution.
    #[cfg(test)]
    let guards = {
        let mut guards = guards;
        if let Some(guard) = hooks::INVENTORY_GUARD.take() {
            guards.push(guard);
        }
        guards
    };
    let value = stage_value(&expected)?;
    let command = stage_command(&pending.record);
    store
        .commit_with_inventory_with_dispatch(
            gate,
            &stage_key(&pending.record),
            0,
            &command,
            &value,
            &[codeswitch_storage::NewEvent::new(
                &command,
                "integrationCheckOutputExpected",
                value.clone(),
            )],
            &[],
            &guards,
            &inventory,
        )
        .map_err(persistence)?;
    #[cfg(test)]
    hooks::inventory_fail(1)?;
    read_exact(store, &expected)?.ok_or_else(invalid)?;
    Ok(false)
}
pub(super) fn for_commit(
    store: &Store,
    pending: &Pending,
    updates: &[ProjectionUpdate],
) -> Result<(CommitInventory, Option<ProjectionGuard>)> {
    let guard = if pending.blob.is_some() {
        let expected = expected(store, pending)?;
        Some(read_exact(store, &expected)?.ok_or_else(invalid)?)
    } else {
        authenticate(store, pending)?;
        None
    };
    let retained = attribution(&pending.record)?;
    let project = InventoryAttribution::project(pending.run.project_id.to_string());
    let mut companions = BTreeMap::new();
    for update in updates {
        let attribution = if update.key == execution::KEY {
            application()
        } else if pending.record.revision == 1
            && update.key == ledger::binding_key(pending.record.preparation.workspace_id)
        {
            project.clone()
        } else {
            return Err(invalid());
        };
        companions.insert(update.key.clone(), attribution);
    }
    let mut events = vec![retained.clone(), project];
    if pending.record.revision == 1 {
        events.push(application());
    }
    Ok((
        CommitInventory {
            primary: retained.clone(),
            command: retained,
            companions,
            events,
        },
        guard,
    ))
}
