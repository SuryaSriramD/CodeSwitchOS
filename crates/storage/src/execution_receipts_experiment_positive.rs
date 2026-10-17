//! Fixed historical positive-control journals. A saved observation is not a
//! native runner, qualification, resource release, or restored execution right.
use super::*;
const POSITIVE_BYTES: usize = 32 * 1024;
impl Store {
    /// Exact original metadata plus its fixed intent1 provenance only.
    pub fn read_native_experiment_positive_control_original(
        &self,
        experiment: Uuid,
        revision: u64,
    ) -> Result<Option<CommandEvidence>> {
        if experiment.is_nil() || !(1..=2).contains(&revision) {
            return Err(Error::InvalidInput);
        }
        let at = std::time::Instant::now();
        let mut spent = 0usize;
        let mut charge = |n: usize| {
            spent = spent.checked_add(n).ok_or(Error::InvalidInput)?;
            if spent > 64 * 1024 * 1024 || at.elapsed() > Duration::from_secs(5) {
                return Err(Error::InvalidInput);
            }
            evidence_read_budget::charge(n).map_err(Into::into)
        };
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let result = read_original(&tx, &self.key, experiment, revision, &mut charge)?;
        tx.commit()?;
        Ok(result)
    }
}
pub(super) fn read_original(
    c: &rusqlite::Transaction<'_>,
    key: &[u8; 32],
    experiment: Uuid,
    revision: u64,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Option<CommandEvidence>> {
    Ok(
        read_original_with_intent(c, key, experiment, revision, charge)?
            .map(|(_, positive)| positive),
    )
}

/// Closed dependency read for a restricted original. Both values are freshly
/// authenticated by this invocation inside the caller's actual transaction
/// and aggregate budget. No caller evidence or retained proof is accepted.
pub(super) fn read_restricted_dependencies(
    tx: &rusqlite::Transaction<'_>,
    key: &[u8; 32],
    experiment: Uuid,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<(CommandEvidence, CommandEvidence)> {
    read_original_with_intent(tx, key, experiment, 2, charge)?.ok_or(Error::IntegrityFailed)
}

// Standalone positive reads authenticate their own intent through this same
// full reader, then discard it. The pair never represents current authority.
fn read_original_with_intent(
    c: &rusqlite::Transaction<'_>,
    key: &[u8; 32],
    experiment: Uuid,
    revision: u64,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Option<(CommandEvidence, CommandEvidence)>> {
    let name = format!("qualification.experiment.positive-control.v1.{experiment}");
    let command = format!("experiment-positive-control:{experiment}:{revision}");
    let domain = format!("application:qualification-experiment-positive-control:{experiment}");
    charge(512)?;
    let lengths: Option<(usize, usize, usize, usize, usize)> = c.query_row(
        "SELECT length(CAST(projection_key AS BLOB)),length(CAST(request_hash AS BLOB)),length(CAST(result_json AS BLOB)),length(CAST(projection_json AS BLOB)),length(CAST(recorded_at AS BLOB)) FROM commands WHERE command_id=?1",
        [&command], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)),
    ).optional()?;
    let Some(lengths) = lengths else {
        if command_evidence_present(c, &command, charge)? {
            return Err(Error::IntegrityFailed);
        }
        return Ok(None);
    };
    if lengths.0 > 256
        || lengths.1 > 64
        || lengths.2 > 1024
        || lengths.3 > POSITIVE_BYTES
        || lengths.4 > 128
    {
        return Err(Error::InvalidInput);
    }
    // Historical legacy originals have no inventory. Account before decode
    // without interpreting that absence as ownership or initialization.
    charge(lengths.0 + lengths.1 + lengths.2 + lengths.3 + lengths.4 + command.len())?;
    let result: CommitResult = serde_json::from_str(&c.query_row(
        "SELECT result_json FROM commands WHERE command_id=?1",
        [&command],
        |r| bounded(r, 0, 1024),
    )?)?;
    let sequence = result.first_sequence.ok_or(Error::IntegrityFailed)?;
    if result.revision != revision
        || result.duplicate
        || sequence == 0
        || result.last_sequence != Some(sequence)
    {
        return Err(Error::IntegrityFailed);
    }
    charge(512)?;
    let event_bytes: usize = c.query_row(
        "SELECT length(CAST(payload_json AS BLOB)) FROM events WHERE sequence=?1",
        [sequence],
        |r| r.get(0),
    )?;
    if event_bytes > POSITIVE_BYTES {
        return Err(Error::InvalidInput);
    }
    charge(event_bytes + 1024)?;
    let original = original_charged(c, &command, charge)?.ok_or(Error::IntegrityFailed)?;
    if original.key != name || original.events.len() != 1 {
        return Err(Error::IntegrityFailed);
    }
    let projection = Projection {
        revision,
        value: serde_json::from_str(&original.projection_json)?,
    };
    let value = &projection.value;
    let binding = value.get("binding").ok_or(Error::IntegrityFailed)?;
    let phase = value
        .get("phase")
        .and_then(Value::as_str)
        .ok_or(Error::IntegrityFailed)?;
    let claim = revision == 1 && phase == "launchClaimed";
    let observed = revision == 2 && phase == "observed";
    let stopped = revision == 2 && phase == "stoppedBeforeLaunch";
    let reconciliation = revision == 2 && phase == "reconciliationRequired";
    let observation = value.get("observation").ok_or(Error::IntegrityFailed)?;
    let failure = value.get("failure").ok_or(Error::IntegrityFailed)?;
    if value.get("revision").and_then(Value::as_u64) != Some(revision)
        || ![claim, observed, stopped, reconciliation]
            .into_iter()
            .any(|v| v)
        || value
            .get("nativeEffectsMayHaveStarted")
            .and_then(Value::as_bool)
            != Some(true)
        || value.get("executionAvailable").and_then(Value::as_bool) != Some(false)
        || value.get("qualificationAdvanced").and_then(Value::as_bool) != Some(false)
        || value.get("resourcesReleased").and_then(Value::as_bool) != Some(false)
        || value.get("stopRequested").and_then(Value::as_bool) != Some(stopped || reconciliation)
        || (claim && value.get("spawnAttempted") != Some(&Value::Null))
        || (!claim && value.get("spawnAttempted").and_then(Value::as_bool) != Some(!stopped))
        || ((claim || observed) && !failure.is_null())
        || ((stopped || reconciliation) && !failure.is_string())
        || ((claim || stopped) && !observation.is_null())
        || ((observed || reconciliation) && !observation.is_object())
        || exact_uuid(binding.pointer("/identity/experimentId"))? != experiment
        || binding
            .pointer("/identity/coreGeneration")
            .and_then(Value::as_u64)
            .is_none_or(|n| n == 0)
        || !binding
            .get("bindingDigest")
            .and_then(Value::as_str)
            .is_some_and(hash)
        || !binding
            .get("observerSourceSha256")
            .and_then(Value::as_str)
            .is_some_and(hash)
        || binding
            .get("measurementObservedAtMs")
            .and_then(Value::as_u64)
            .is_none_or(|n| n == 0)
    {
        return Err(Error::IntegrityFailed);
    }
    exact_uuid(binding.pointer("/identity/coreInstance"))?;
    exact_uuid(binding.pointer("/request/commandId"))?;
    let workspace = exact_uuid(binding.pointer("/identity/workspaceId"))?;
    let volume = exact_uuid(binding.pointer("/identity/volumeId"))?;
    let event = &original.events[0].0;
    if event.project_id != domain
        || event.kind != "experimentPositiveControlObserved"
        || event.payload != *value
    {
        return Err(Error::IntegrityFailed);
    }
    // The execution dependency is recovered from the protected original.
    // Reuse the primary helper's authenticated Q in this same transaction,
    // solely as recipe data, never as today's head or execution authority.
    let receipt = original_companion::authenticate_primary_receipt(
        c,
        key,
        &name,
        &command,
        &projection,
        charge,
    )?;
    if receipt.original.command_id != command
        || receipt.before.revision == 0
        || receipt.before != receipt.after
    {
        return Err(Error::IntegrityFailed);
    }
    // The later journal freezes original intent1. Reuse its fixed protected
    // reader under this same connection and aggregate budget; never consult
    // today's workspace/configuration to reconstruct an old guard recipe.
    let intent = super::intent::read_original(c, key, experiment, 1, charge)?
        .ok_or(Error::IntegrityFailed)?;
    let source = binding.get("intentSource").ok_or(Error::IntegrityFailed)?;
    let source_command = format!("experiment-execution-intent:{experiment}:1");
    let source_event = intent.events.first().ok_or(Error::IntegrityFailed)?;
    if intent.result.revision != 1
        || intent.events.len() != 1
        || source.get("revision").and_then(Value::as_u64) != Some(1)
        || source.get("commandId").and_then(Value::as_str) != Some(source_command.as_str())
        || source.get("eventId").and_then(Value::as_str) != Some(source_event.id.as_str())
        || source.get("eventSequence").and_then(Value::as_u64) != Some(source_event.sequence)
        || !source
            .get("recordDigest")
            .and_then(Value::as_str)
            .is_some_and(hash)
        || binding
            .pointer("/request/expectedIntentRevision")
            .and_then(Value::as_u64)
            != Some(1)
        || binding.pointer("/request/expectedIntentDigest") != source.get("recordDigest")
        || binding.get("identity") != intent.projection.pointer("/binding/context/identity")
        || binding.get("positiveLaunchSha256")
            != intent.projection.pointer("/binding/positiveLaunchSha256")
        || binding.get("authorityDigest") != intent.projection.pointer("/binding/authorityDigest")
    {
        return Err(Error::IntegrityFailed);
    }
    let workspace_revision = intent
        .projection
        .pointer("/binding/context/preparationSource/revision")
        .and_then(Value::as_u64)
        .filter(|n| (1..=8).contains(n))
        .ok_or(Error::IntegrityFailed)?;
    let index_key = format!("qualification.experiment.positive-control-index.v1.{experiment}");
    let updates = if revision == 1 {
        vec![ProjectionUpdate {
            key: index_key.clone(),
            expected_revision: 0,
            value: binding.clone(),
        }]
    } else {
        vec![]
    };
    if revision == 1 {
        original_companion::authenticate(
            c,
            key,
            &name,
            &command,
            &index_key,
            &Projection {
                revision: 1,
                value: binding.clone(),
            },
            charge,
        )?;
    }
    let expected = positive_inventory(experiment, workspace, volume, revision);
    charge(512)?;
    let inventoried: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM data_inventory_commits WHERE command_id=?1) OR EXISTS(SELECT 1 FROM data_inventory_records WHERE origin_command_id=?1)",
        [&command], |r|r.get(0),
    )?;
    let events = [NewEvent::new(
        &domain,
        "experimentPositiveControlObserved",
        value.clone(),
    )];
    let mut guards = vec![
        ProjectionGuard {
            key: EXECUTION.into(),
            expected_revision: receipt.before.revision,
        },
        ProjectionGuard {
            key: format!("qualification.experiment.execution-intent.v1.{experiment}"),
            expected_revision: 1,
        },
    ];
    if revision == 2 {
        guards.push(ProjectionGuard {
            key: index_key.clone(),
            expected_revision: 1,
        });
    }
    if claim || observed {
        guards.push(ProjectionGuard {
            key: format!("qualification.experiment.workspace.v1.{experiment}"),
            expected_revision: workspace_revision,
        });
        guards.push(ProjectionGuard {
            key: format!("qualification.experiment.configuration.v1.{experiment}"),
            expected_revision: 3,
        });
    }
    charge(
        original
            .projection_json
            .len()
            .checked_mul(4)
            .ok_or(Error::InvalidInput)?,
    )?;
    let prepared = PreparedCommit::new(
        &name,
        revision - 1,
        &command,
        value,
        &events,
        &updates,
        &guards,
        inventoried.then_some(&expected),
        0,
    )?;
    if prepared.namespace_fingerprint() != original.fingerprint {
        return Err(Error::IntegrityFailed);
    }
    // Both recipes are fixed. Erasing every new inventory row does not turn
    // the new fingerprint into the different unchanged legacy fingerprint.
    if inventoried {
        charge(8192)?;
        let saved: CommitInventory = serde_json::from_str(&c.query_row(
            "SELECT inventory_json FROM data_inventory_commits WHERE command_id=?1",
            [&command],
            |r| bounded(r, 0, 8192),
        )?)?;
        if saved != expected {
            return Err(Error::IntegrityFailed);
        }
        inventory::census_relations::authenticate(
            c,
            InventoryRecordKind::Command,
            &command,
            &command,
            charge,
        )?;
        inventory::census_relations::authenticate(
            c,
            InventoryRecordKind::Event,
            &sequence.to_string(),
            &command,
            charge,
        )?;
    }
    if inventoried && revision == 1 {
        inventory::census_relations::authenticate(
            c,
            InventoryRecordKind::Projection,
            &index_key,
            &command,
            charge,
        )?;
    }
    charge(0)?;
    let evidence = CommandEvidence {
        projection: projection.value,
        result,
        events: original
            .events
            .into_iter()
            .map(|(event, _)| event)
            .collect(),
    };
    Ok(Some((intent, evidence)))
}

fn positive_inventory(
    experiment: Uuid,
    workspace: Uuid,
    volume: Uuid,
    revision: u64,
) -> CommitInventory {
    let mut inventory = workspace_inventory(experiment, workspace, volume);
    let source = InventoryResource {
        kind: InventoryResourceKind::ManagedResource,
        identity: format!("qualification.experiment.execution-intent.v1.{experiment}"),
        bytes: None,
    };
    for attribution in [&mut inventory.primary, &mut inventory.command]
        .into_iter()
        .chain(inventory.events.iter_mut())
    {
        attribution.resources.push(source.clone());
        attribution
            .resources
            .sort_by(|a, b| a.identity.cmp(&b.identity));
    }
    if revision == 1 {
        inventory.companions.insert(
            format!("qualification.experiment.positive-control-index.v1.{experiment}"),
            inventory.primary.clone(),
        );
    }
    inventory
}
#[cfg(test)]
#[path = "execution_receipts_experiment_positive_tests.rs"]
mod tests;
