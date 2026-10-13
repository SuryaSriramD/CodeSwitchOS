//! Fixed first lifecycle originals. The protected original marker distinguishes
//! unchanged legacy shared history from declared ownership that must remain intact.
use super::*;

pub struct WorkspaceLifecycleOriginal {
    pub evidence: CommandEvidence,
    /// None is only an authenticated unmarked legacy original. It does not prove project scope.
    pub inventory: Option<CommitInventory>,
}

impl Store {
    /// Authenticate one exact first lifecycle P/Q/private original and
    /// its one native event. No mutable head, new write or dispatch guard is
    /// acquired: callers may already own the actual Store dispatch gate.
    pub fn read_workspace_lifecycle_original_inventory(
        &self,
        operation: Uuid,
        command: &str,
    ) -> Result<Option<WorkspaceLifecycleOriginal>> {
        validate_id(command)?;
        if operation.is_nil() {
            return Err(Error::InvalidInput);
        }
        let name = format!("workspace.lifecycle-operation.v1.{operation}");
        let at = std::time::Instant::now();
        let mut spent = 0usize;
        let mut charge = |n: usize| {
            spent = spent.checked_add(n).ok_or(Error::InvalidInput)?;
            if spent > 8 * 1024 * 1024 || at.elapsed() > Duration::from_secs(5) {
                return Err(Error::InvalidInput);
            }
            evidence_read_budget::charge(n).map_err(Into::into)
        };
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        charge(512)?;
        let lengths: Option<(usize, usize, usize, usize, usize)> = tx.query_row(
            "SELECT length(CAST(projection_key AS BLOB)),length(CAST(request_hash AS BLOB)),length(CAST(result_json AS BLOB)),length(CAST(projection_json AS BLOB)),length(CAST(recorded_at AS BLOB)) FROM commands WHERE command_id=?1",
            [command], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)),
        ).optional()?;
        let Some(lengths) = lengths else {
            if command_evidence_present(&tx, command, &mut charge)? {
                return Err(Error::IntegrityFailed);
            }
            tx.commit()?;
            return Ok(None);
        };
        if lengths.0 > 256
            || lengths.1 > 64
            || lengths.2 > 1024
            || lengths.3 > 256 * 1024
            || lengths.4 > 128
        {
            return Err(Error::InvalidInput);
        }
        charge(lengths.0 + lengths.1 + lengths.2 + lengths.3 + lengths.4 + command.len())?;
        // Public legacy originals have no inventory. Precharge bounded bytes,
        // then authenticate their unchanged protected fingerprint and content.
        let result: CommitResult = serde_json::from_str(&tx.query_row(
            "SELECT result_json FROM commands WHERE command_id=?1",
            [command],
            |r| bounded(r, 0, 1024),
        )?)?;
        let sequence = result.first_sequence.ok_or(Error::IntegrityFailed)?;
        if result.revision == 0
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
        if event_bytes > 256 * 1024 {
            return Err(Error::InvalidInput);
        }
        charge(event_bytes + 1024)?;
        let original =
            original_charged(&tx, command, &mut charge)?.ok_or(Error::IntegrityFailed)?;
        if original.key != name || original.events.len() != 1 {
            return Err(Error::IntegrityFailed);
        }
        let projection = Projection {
            revision: result.revision,
            value: serde_json::from_str(&original.projection_json)?,
        };
        let expected_id = operation.to_string();
        let event = &original.events[0].0;
        let value = &projection.value;
        // Internally tagged legacy struct variants did not rename their fields;
        // Mutation wraps a separately camelCase struct. Preserve exact bytes.
        let (origin_id, origin_command) =
            match value.pointer("/origin/status").and_then(Value::as_str) {
                Some("mutation") => ("/origin/operationId", "/origin/commandId"),
                Some("observationOnly" | "legacyQuarantined") => {
                    ("/origin/operation_id", "/origin/command_id")
                }
                _ => return Err(Error::IntegrityFailed),
            };
        if value.get("operationId").and_then(Value::as_str) != Some(expected_id.as_str())
            || value.get("revision").and_then(Value::as_u64) != Some(result.revision)
            || value.get("phase").and_then(Value::as_str) != Some("intent")
            || value.pointer(origin_id).and_then(Value::as_str) != Some(expected_id.as_str())
            || value.pointer(origin_command).and_then(Value::as_str) != Some(command)
            || value.pointer("/origin/target") != value.get("target")
            || event.project_id != "application:workspace"
            || event.kind != "lifecycleIntent"
            || event.payload != projection.value
        {
            return Err(Error::IntegrityFailed);
        }
        let declared = match value.get("inventoryVersion") {
            None => false,
            Some(version) if version.as_u64() == Some(1) => true,
            _ => return Err(Error::IntegrityFailed),
        };
        original_companion::authenticate_primary(
            &tx,
            &self.key,
            &name,
            command,
            &projection,
            &mut charge,
        )?;
        let inventoried: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM data_inventory_commits WHERE command_id=?1) OR EXISTS(SELECT 1 FROM data_inventory_records WHERE origin_command_id=?1)",
            [command], |r| r.get(0),
        )?;
        if inventoried != declared {
            return Err(Error::IntegrityFailed);
        }
        let inventory = if declared {
            charge(256 * 1024)?;
            let saved: CommitInventory = serde_json::from_str(&tx.query_row(
                "SELECT inventory_json FROM data_inventory_commits WHERE command_id=?1",
                [command],
                |r| bounded(r, 0, 256 * 1024),
            )?)?;
            if saved.events.len() != 1
                || saved.command != saved.primary
                || saved.events[0] != saved.primary
            {
                return Err(Error::IntegrityFailed);
            }
            // This authenticates the complete original inventory/fingerprint,
            // including historical companion bindings, and command/event refs.
            inventory::census_relations::authenticate(
                &tx,
                InventoryRecordKind::Command,
                command,
                command,
                &mut charge,
            )?;
            inventory::census_relations::authenticate(
                &tx,
                InventoryRecordKind::Event,
                &sequence.to_string(),
                command,
                &mut charge,
            )?;
            Some(saved)
        } else {
            None
        };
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
        Ok(Some(WorkspaceLifecycleOriginal {
            evidence,
            inventory,
        }))
    }
}

impl Store {
    /// Fixed historical repository source for lifecycle attribution. This reads
    /// the selected original only; it never supplies current/writer authority.
    pub fn read_workspace_lifecycle_repository_origin(
        &self,
        workspace: Uuid,
        command: &str,
        revision: u64,
        expected_digest: &str,
    ) -> Result<InventoryOwnership> {
        validate_id(command)?;
        if workspace.is_nil() || revision == 0 || !hash(expected_digest) {
            return Err(Error::InvalidInput);
        }
        let name = format!("workspace.managed.repository.v1:{workspace}");
        let started = std::time::Instant::now();
        let mut spent = 0usize;
        let mut charge = |n: usize| {
            spent = spent.checked_add(n).ok_or(Error::InvalidInput)?;
            if spent > 8 * 1024 * 1024 || started.elapsed() > Duration::from_secs(5) {
                return Err(Error::InvalidInput);
            }
            evidence_read_budget::charge(n).map_err(Into::into)
        };
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        original_companion::charge_original(&tx, &name, command, &mut charge)?;
        let proof = inventory::authenticated_command_projection_in(&tx, &name, command)?
            .ok_or(Error::IntegrityFailed)?;
        let project = proof
            .projection
            .pointer("/snapshot/binding/projectId")
            .and_then(Value::as_str)
            .ok_or(Error::IntegrityFailed)?;
        let project_id = Uuid::parse_str(project).map_err(|_| Error::IntegrityFailed)?;
        if proof.result.revision != revision
            || project_id.is_nil()
            || project_id.to_string() != project
            || proof.ownership != InventoryOwnership::project(project)
            || proof
                .projection
                .pointer("/snapshot/binding/workspaceId")
                .and_then(Value::as_str)
                != Some(workspace.to_string().as_str())
            || proof
                .projection
                .pointer("/snapshot/revision")
                .and_then(Value::as_u64)
                != Some(revision)
            || format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(&proof.projection)?)
            ) != expected_digest
        {
            return Err(Error::IntegrityFailed);
        }
        let projection = Projection {
            revision,
            value: proof.projection,
        };
        original_companion::authenticate_primary(
            &tx,
            &self.key,
            &name,
            command,
            &projection,
            &mut charge,
        )?;
        let original =
            original_charged(&tx, command, &mut charge)?.ok_or(Error::IntegrityFailed)?;
        if original.events.len() != 1 {
            return Err(Error::IntegrityFailed);
        }
        let event = &original.events[0].0;
        if event.project_id != "application:managed-workspaces"
            || !matches!(
                event.kind.as_str(),
                "workspace.repository.intent" | "workspace.repository.observed"
            )
            || event.payload
                != serde_json::json!({"workspaceRecord":name,"revision":revision,"executionEligible":false})
        {
            return Err(Error::IntegrityFailed);
        }
        inventory::census_relations::authenticate(
            &tx,
            InventoryRecordKind::Command,
            command,
            command,
            &mut charge,
        )?;
        inventory::census_relations::authenticate(
            &tx,
            InventoryRecordKind::Event,
            &event.sequence.to_string(),
            command,
            &mut charge,
        )?;
        charge(0)?;
        tx.commit()?;
        Ok(proof.ownership)
    }
}

#[cfg(test)]
#[path = "execution_receipts_lifecycle_tests.rs"]
mod tests;
