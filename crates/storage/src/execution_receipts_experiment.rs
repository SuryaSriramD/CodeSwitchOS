//! Closed experiment workspace originals. These reads authenticate historical
//! provenance and never supply a current namespace, native owner or effect right.
use super::*;
const WORKSPACE_EVENTS: &str = "application:qualification-experiment-workspace";
const WORKSPACE_BYTES: usize = 64 * 1024;
const CONFIGURATION_BYTES: usize = 192 * 1024;

impl Store {
    /// One exact bounded original; no arbitrary key/command, dispatch lock or
    /// caller predicate. None is only absence of this fixed receipt's witnesses,
    /// never proof that an experiment/identity may be recreated.
    pub fn read_native_experiment_workspace_original(
        &self,
        experiment: Uuid,
        revision: u64,
    ) -> Result<Option<CommandEvidence>> {
        if experiment.is_nil() || !(1..=8).contains(&revision) {
            return Err(Error::InvalidInput);
        }
        let name = format!("qualification.experiment.workspace.v1.{experiment}");
        let command = format!("experiment-workspace:{experiment}:{revision}");
        let at = std::time::Instant::now();
        let mut spent = 0usize;
        let mut charge = |n: usize| {
            spent = spent.checked_add(n).ok_or(Error::InvalidInput)?;
            if spent > 16 * 1024 * 1024 || at.elapsed() > Duration::from_secs(5) {
                return Err(Error::InvalidInput);
            }
            evidence_read_budget::charge(n).map_err(Into::into)
        };
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        charge(512)?;
        let lengths: Option<(usize, usize, usize, usize, usize)> = tx.query_row(
            "SELECT length(CAST(projection_key AS BLOB)),length(CAST(request_hash AS BLOB)),length(CAST(result_json AS BLOB)),length(CAST(projection_json AS BLOB)),length(CAST(recorded_at AS BLOB)) FROM commands WHERE command_id=?1",
            [&command], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)),
        ).optional()?;
        let Some(lengths) = lengths else {
            if command_evidence_present(&tx, &command, &mut charge)? {
                return Err(Error::IntegrityFailed);
            }
            tx.commit()?;
            return Ok(None);
        };
        if lengths.0 > 256
            || lengths.1 > 64
            || lengths.2 > 1024
            || lengths.3 > WORKSPACE_BYTES
            || lengths.4 > 128
        {
            return Err(Error::InvalidInput);
        }
        // Historical legacy originals have no inventory. Account before decode
        // without interpreting that absence as ownership or initialization.
        charge(lengths.0 + lengths.1 + lengths.2 + lengths.3 + lengths.4 + command.len())?;
        let result: CommitResult = serde_json::from_str(&tx.query_row(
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
        let event_bytes: usize = tx.query_row(
            "SELECT length(CAST(payload_json AS BLOB)) FROM events WHERE sequence=?1",
            [sequence],
            |r| r.get(0),
        )?;
        if event_bytes > WORKSPACE_BYTES {
            return Err(Error::InvalidInput);
        }
        charge(event_bytes + 1024)?;
        let original =
            original_charged(&tx, &command, &mut charge)?.ok_or(Error::IntegrityFailed)?;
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
            || exact_uuid(value.pointer("/identity/experimentId"))? != experiment
            || exact_uuid(value.pointer("/identity/coreInstance"))?.is_nil()
            || value
                .pointer("/identity/coreGeneration")
                .and_then(Value::as_u64)
                .is_none_or(|n| n == 0)
        {
            return Err(Error::IntegrityFailed);
        }
        let workspace = exact_uuid(value.pointer("/identity/workspaceId"))?;
        let volume = exact_uuid(value.pointer("/identity/volumeId"))?;
        let event = &original.events[0].0;
        if event.project_id != WORKSPACE_EVENTS
            || event.kind != "experimentWorkspaceObserved"
            || event.payload != *value
        {
            return Err(Error::IntegrityFailed);
        }
        original_companion::authenticate_primary(
            &tx,
            &self.key,
            &name,
            &command,
            &projection,
            &mut charge,
        )?;

        // Workspace's only original dependency was the exact execution head.
        // Derive its revision from the authenticated original Q, never today's
        // head and never a caller-supplied revision; use it solely as recipe data.
        let receipt_command = receipt_command(&command);
        archive_exclusion::charge_private(&tx, HEAD, &receipt_command, false, &mut charge)?;
        let receipt =
            original_receipt(&tx, &self.key, &receipt_command)?.ok_or(Error::IntegrityFailed)?;
        if receipt.original.command_id != command
            || receipt.before.revision == 0
            || receipt.before != receipt.after
        {
            return Err(Error::IntegrityFailed);
        }
        let guards = [ProjectionGuard {
            key: EXECUTION.into(),
            expected_revision: receipt.before.revision,
        }];
        let expected = workspace_inventory(experiment, workspace, volume);
        charge(512)?;
        let inventoried: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM data_inventory_commits WHERE command_id=?1) OR EXISTS(SELECT 1 FROM data_inventory_records WHERE origin_command_id=?1)",
            [&command], |r|r.get(0),
        )?;
        let events = [NewEvent::new(
            WORKSPACE_EVENTS,
            "experimentWorkspaceObserved",
            value.clone(),
        )];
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
            &[],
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
            let saved: CommitInventory = serde_json::from_str(&tx.query_row(
                "SELECT inventory_json FROM data_inventory_commits WHERE command_id=?1",
                [&command],
                |r| bounded(r, 0, 8192),
            )?)?;
            if saved != expected {
                return Err(Error::IntegrityFailed);
            }
            inventory::census_relations::authenticate(
                &tx,
                InventoryRecordKind::Command,
                &command,
                &command,
                &mut charge,
            )?;
            inventory::census_relations::authenticate(
                &tx,
                InventoryRecordKind::Event,
                &sequence.to_string(),
                &command,
                &mut charge,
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
        tx.commit()?;
        Ok(Some(evidence))
    }

    /// One exact bounded original; no arbitrary key/command, dispatch lock or
    /// caller predicate. None is only absence of this fixed receipt's witnesses,
    /// never proof that an experiment/identity may be recreated.
    pub fn read_native_experiment_configuration_original(
        &self,
        experiment: Uuid,
        revision: u64,
    ) -> Result<Option<CommandEvidence>> {
        if experiment.is_nil() || !(1..=4).contains(&revision) {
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
        let result =
            read_configuration_original(&tx, &self.key, experiment, revision, &mut charge)?;
        tx.commit()?;
        Ok(result)
    }
}
fn read_configuration_original(
    c: &Connection,
    key: &[u8; 32],
    experiment: Uuid,
    revision: u64,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Option<CommandEvidence>> {
    let name = format!("qualification.experiment.configuration.v1.{experiment}");
    let command = format!("experiment-configuration:{experiment}:{revision}");
    let domain = format!("application:qualification-experiment-configuration:{experiment}");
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
        || lengths.3 > CONFIGURATION_BYTES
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
    if event_bytes > CONFIGURATION_BYTES {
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
        || exact_uuid(value.pointer("/identity/experimentId"))? != experiment
        || exact_uuid(value.pointer("/identity/coreInstance"))?.is_nil()
        || value
            .pointer("/identity/coreGeneration")
            .and_then(Value::as_u64)
            .is_none_or(|n| n == 0)
    {
        return Err(Error::IntegrityFailed);
    }
    let workspace = exact_uuid(value.pointer("/identity/workspaceId"))?;
    let volume = exact_uuid(value.pointer("/identity/volumeId"))?;
    let event = &original.events[0].0;
    if event.project_id != domain
        || event.kind != "experimentConfigurationObserved"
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
        .pointer("/preparationSource/revision")
        .and_then(Value::as_u64)
        .filter(|r| (1..=8).contains(r))
        .ok_or(Error::IntegrityFailed)?;
    let source_command = format!("experiment-workspace:{experiment}:{source_revision}");
    if value
        .pointer("/preparationSource/commandId")
        .and_then(Value::as_str)
        != Some(source_command.as_str())
        || value
            .pointer("/preparationSource/eventId")
            .and_then(Value::as_str)
            .is_none_or(|s| s.is_empty() || s.len() > 128)
        || value
            .pointer("/preparationSource/eventSequence")
            .and_then(Value::as_u64)
            .is_none_or(|n| n == 0)
        || !value
            .pointer("/preparationSource/preparationDigest")
            .and_then(Value::as_str)
            .is_some_and(hash)
    {
        return Err(Error::IntegrityFailed);
    }
    let expected = configuration_inventory(experiment, workspace, volume);
    charge(512)?;
    let inventoried: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM data_inventory_commits WHERE command_id=?1) OR EXISTS(SELECT 1 FROM data_inventory_records WHERE origin_command_id=?1)",
        [&command], |r|r.get(0),
    )?;
    let events = [NewEvent::new(
        &domain,
        "experimentConfigurationObserved",
        value.clone(),
    )];
    // An old record retains its prepared source revision, but a later
    // workspace Stop could have advanced the actual commit guard. Reproduce
    // only this finite original legal guard domain and require one match.
    // Nothing is inferred from today's mutable workspace head.
    let mut matches = 0usize;
    for workspace_revision in source_revision..=8 {
        let guards = [
            ProjectionGuard {
                key: EXECUTION.into(),
                expected_revision: receipt.before.revision,
            },
            ProjectionGuard {
                key: format!("qualification.experiment.workspace.v1.{experiment}"),
                expected_revision: workspace_revision,
            },
        ];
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
            &[],
            &guards,
            inventoried.then_some(&expected),
            0,
        )?;
        if prepared.namespace_fingerprint() == original.fingerprint {
            matches += 1;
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

fn exact_uuid(value: Option<&Value>) -> Result<Uuid> {
    let text = value
        .and_then(Value::as_str)
        .ok_or(Error::IntegrityFailed)?;
    let id = Uuid::parse_str(text).map_err(|_| Error::IntegrityFailed)?;
    if id.is_nil() || id.to_string() != text {
        return Err(Error::IntegrityFailed);
    }
    Ok(id)
}
fn workspace_inventory(experiment: Uuid, workspace: Uuid, volume: Uuid) -> CommitInventory {
    let attribution = InventoryAttribution {
        ownership: application(),
        resources: [
            format!("qualification.experiment.v1.{experiment}"),
            format!("workspace.managed.repository.v1:{workspace}"),
            format!("workspace.storage.volume.v1:{volume}"),
        ]
        .into_iter()
        .map(|identity| InventoryResource {
            kind: InventoryResourceKind::ManagedResource,
            identity,
            bytes: None,
        })
        .collect(),
    };
    CommitInventory {
        primary: attribution.clone(),
        command: attribution.clone(),
        events: vec![attribution],
        companions: Default::default(),
    }
}
fn configuration_inventory(experiment: Uuid, workspace: Uuid, volume: Uuid) -> CommitInventory {
    let mut inventory = workspace_inventory(experiment, workspace, volume);
    let source = InventoryResource {
        kind: InventoryResourceKind::ManagedResource,
        identity: format!("qualification.experiment.workspace.v1.{experiment}"),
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
    inventory
}
#[cfg(test)]
#[path = "execution_receipts_experiment_configuration_tests.rs"]
mod configuration_tests;
#[path = "execution_receipts_experiment_intent.rs"]
mod intent;
#[path = "execution_receipts_experiment_metadata.rs"]
mod metadata;
#[path = "execution_receipts_experiment_positive.rs"]
mod positive;
#[path = "execution_receipts_experiment_restricted.rs"]
mod restricted;
#[cfg(test)]
#[path = "execution_receipts_experiment_tests.rs"]
mod tests;
