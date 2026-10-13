//! Fixed historical execution-intent originals, including the original immutable
//! index. Requested data does not supply a live native owner or execution right.
use super::*;
const INTENT_BYTES: usize = 256 * 1024;
impl Store {
    /// Exact fixed historical receipt only. None is not namespace absence or
    /// permission to recreate an original experiment/attempt.
    pub fn read_native_experiment_execution_intent_original(
        &self,
        experiment: Uuid,
        revision: u64,
    ) -> Result<Option<CommandEvidence>> {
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
        let evidence = read_original(&tx, &self.key, experiment, revision, &mut charge)?;
        tx.commit()?;
        Ok(evidence)
    }
}
// Fixed source reuse for later native experiment journals. No Store reentry,
// independent budget reset, caller keys, or authority is introduced.
pub(super) fn read_original(
    c: &Connection,
    key: &[u8; 32],
    experiment: Uuid,
    revision: u64,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Option<CommandEvidence>> {
    if experiment.is_nil() || !(1..=2).contains(&revision) {
        return Err(Error::InvalidInput);
    }
    let name = format!("qualification.experiment.execution-intent.v1.{experiment}");
    let command = format!("experiment-execution-intent:{experiment}:{revision}");
    let domain = format!("application:qualification-experiment-execution-intent:{experiment}");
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
        || lengths.3 > INTENT_BYTES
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
    if event_bytes > INTENT_BYTES {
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
    if value.get("revision").and_then(Value::as_u64) != Some(revision)
        || value.get("executionAvailable").and_then(Value::as_bool) != Some(false)
        || value.get("nativeEffectsStarted").and_then(Value::as_bool) != Some(false)
        || value.get("userApprovalVerified").and_then(Value::as_bool) != Some(false)
        || value
            .pointer("/binding/requestedDataOnly")
            .and_then(Value::as_bool)
            != Some(true)
        || value
            .pointer("/binding/nativeEffectsAuthorized")
            .and_then(Value::as_bool)
            != Some(false)
        || value.get("phase").and_then(Value::as_str)
            != Some(if revision == 1 {
                "intent"
            } else {
                "stoppedBeforeLaunch"
            })
        || value.get("stopRequested").and_then(Value::as_bool) != Some(revision == 2)
        || exact_uuid(value.pointer("/binding/context/identity/experimentId"))? != experiment
        || exact_uuid(value.pointer("/binding/context/identity/coreInstance"))?.is_nil()
        || value
            .pointer("/binding/context/identity/coreGeneration")
            .and_then(Value::as_u64)
            .is_none_or(|n| n == 0)
    {
        return Err(Error::IntegrityFailed);
    }
    let workspace = exact_uuid(value.pointer("/binding/context/identity/workspaceId"))?;
    let volume = exact_uuid(value.pointer("/binding/context/identity/volumeId"))?;
    let event = &original.events[0].0;
    if event.project_id != domain
        || event.kind != "experimentExecutionIntentObserved"
        || event.payload != *value
    {
        return Err(Error::IntegrityFailed);
    }
    original_companion::authenticate_primary(c, key, &name, &command, &projection, charge)?;

    // The execution dependency is recovered from the protected original.
    // Derive its revision from the authenticated original Q, never today's
    // head and never a caller-supplied revision; use it solely as recipe data.
    let receipt_command = receipt_command(&command);
    archive_exclusion::charge_private(c, HEAD, &receipt_command, false, charge)?;
    let receipt = original_receipt(c, key, &receipt_command)?.ok_or(Error::IntegrityFailed)?;
    if receipt.original.command_id != command
        || receipt.before.revision == 0
        || receipt.before != receipt.after
    {
        return Err(Error::IntegrityFailed);
    }
    let source_revision = value
        .pointer("/binding/context/preparationSource/revision")
        .and_then(Value::as_u64)
        .filter(|r| (1..=8).contains(r))
        .ok_or(Error::IntegrityFailed)?;
    let source_command = format!("experiment-workspace:{experiment}:{source_revision}");
    if value
        .pointer("/binding/context/preparationSource/commandId")
        .and_then(Value::as_str)
        != Some(source_command.as_str())
        || value
            .pointer("/binding/context/preparationSource/eventId")
            .and_then(Value::as_str)
            .is_none_or(|s| s.is_empty() || s.len() > 128)
        || value
            .pointer("/binding/context/preparationSource/eventSequence")
            .and_then(Value::as_u64)
            .is_none_or(|n| n == 0)
        || !value
            .pointer("/binding/context/preparationSource/preparationDigest")
            .and_then(Value::as_str)
            .is_some_and(hash)
    {
        return Err(Error::IntegrityFailed);
    }
    let request = value
        .pointer("/binding/context/request")
        .ok_or(Error::IntegrityFailed)?;
    let request_command = exact_uuid(request.get("commandId"))?;
    let attempt = exact_uuid(request.get("attemptId"))?;
    let binding_digest = value
        .pointer("/binding/bindingDigest")
        .and_then(Value::as_str)
        .filter(|s| hash(s))
        .ok_or(Error::IntegrityFailed)?;
    let config_command = format!("experiment-configuration:{experiment}:3");
    if request_command == attempt
        || request
            .get("expectedConfigurationRevision")
            .and_then(Value::as_u64)
            != Some(3)
        || !request
            .get("expectedBindingDigest")
            .and_then(Value::as_str)
            .is_some_and(hash)
        || value
            .pointer("/binding/context/configurationSource/revision")
            .and_then(Value::as_u64)
            != Some(3)
        || value
            .pointer("/binding/context/configurationSource/commandId")
            .and_then(Value::as_str)
            != Some(config_command.as_str())
        || value
            .pointer("/binding/context/configurationSource/eventSequence")
            .and_then(Value::as_u64)
            .is_none_or(|n| n == 0)
        || !value
            .pointer("/binding/context/configurationSource/recordDigest")
            .and_then(Value::as_str)
            .is_some_and(hash)
    {
        return Err(Error::IntegrityFailed);
    }
    exact_uuid(value.pointer("/binding/context/configurationSource/eventId"))?;
    let index_key = format!("qualification.experiment.execution-intent-index.v1.{experiment}");
    let index = serde_json::json!({"commandId":request_command,"attemptId":attempt,"bindingDigest":binding_digest});
    let updates = if revision == 1 {
        vec![ProjectionUpdate {
            key: index_key.clone(),
            expected_revision: 0,
            value: index.clone(),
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
                value: index,
            },
            charge,
        )?;
    }
    let expected = intent_inventory(experiment, workspace, volume, revision);
    charge(512)?;
    let inventoried: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM data_inventory_commits WHERE command_id=?1) OR EXISTS(SELECT 1 FROM data_inventory_records WHERE origin_command_id=?1)",
        [&command], |r|r.get(0),
    )?;
    let events = [NewEvent::new(
        &domain,
        "experimentExecutionIntentObserved",
        value.clone(),
    )];
    // Revision one froze the exact prepared workspace/configuration. A
    // stopped successor may have observed only these finite later legal
    // revisions. The protected fingerprint must match exactly one recipe;
    // current mutable heads cannot supply historical guard revisions.
    let workspace_end = if revision == 1 { source_revision } else { 8 };
    let config_end = if revision == 1 { 3 } else { 4 };
    let mut matches = 0usize;
    for workspace_revision in source_revision..=workspace_end {
        for configuration_revision in 3..=config_end {
            let mut guards = vec![
                ProjectionGuard {
                    key: EXECUTION.into(),
                    expected_revision: receipt.before.revision,
                },
                ProjectionGuard {
                    key: format!("qualification.experiment.workspace.v1.{experiment}"),
                    expected_revision: workspace_revision,
                },
                ProjectionGuard {
                    key: format!("qualification.experiment.configuration.v1.{experiment}"),
                    expected_revision: configuration_revision,
                },
            ];
            if revision == 2 {
                guards.push(ProjectionGuard {
                    key: index_key.clone(),
                    expected_revision: 1,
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
            if prepared.namespace_fingerprint() == original.fingerprint {
                matches += 1;
            }
        }
    }
    if matches != 1 {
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
    Ok(Some(evidence))
}
fn intent_inventory(
    experiment: Uuid,
    workspace: Uuid,
    volume: Uuid,
    revision: u64,
) -> CommitInventory {
    let mut inventory = configuration_inventory(experiment, workspace, volume);
    let source = InventoryResource {
        kind: InventoryResourceKind::ManagedResource,
        identity: format!("qualification.experiment.configuration.v1.{experiment}"),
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
            format!("qualification.experiment.execution-intent-index.v1.{experiment}"),
            InventoryAttribution {
                ownership: application(),
                resources: vec![],
            },
        );
    }
    inventory
}
#[cfg(test)]
#[path = "execution_receipts_experiment_intent_tests.rs"]
mod tests;
