//! Fixed qualification originals. This is historical evidence, not protected
//! latestness or execution authority. A missing inventory never invents scope.
use super::*;

pub struct NativeQualificationOriginal {
    pub evidence: CommandEvidence,
    /// True only when the exact project inventory is independently authenticated.
    /// An unchanged pre-inventory original remains historical and ineligible.
    pub project_owned: bool,
}

impl Store {
    /// Authenticate one exact measurement/revocation P/Q/private original and
    /// its one native event. No mutable head, new write or dispatch guard is
    /// acquired: callers may already own the actual Store dispatch gate.
    pub fn read_native_qualification_original(
        &self,
        project: Uuid,
        qualification: Uuid,
        command: &str,
        revision: u64,
    ) -> Result<Option<NativeQualificationOriginal>> {
        validate_id(command)?;
        if project.is_nil() || qualification.is_nil() || !(1..=2).contains(&revision) {
            return Err(Error::InvalidInput);
        }
        let name = format!("native.qualification.v1.{qualification}");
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
            revision,
            value: serde_json::from_str(&original.projection_json)?,
        };
        let expected_id = qualification.to_string();
        let expected_project = project.to_string();
        let event = &original.events[0].0;
        let kind = if revision == 1 {
            "nativeLaunchFilesMeasured"
        } else {
            "nativeQualificationRevoked"
        };
        if projection.value.get("id").and_then(Value::as_str) != Some(expected_id.as_str())
            || projection.value.get("revision").and_then(Value::as_u64) != Some(revision)
            || projection
                .value
                .pointer("/binding/projectId")
                .and_then(Value::as_str)
                != Some(expected_project.as_str())
            || event.project_id != "application:native-qualification"
            || event.kind != kind
            || event.payload != projection.value
        {
            return Err(Error::IntegrityFailed);
        }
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
        if inventoried {
            charge(4096)?;
            let saved: CommitInventory = serde_json::from_str(&tx.query_row(
                "SELECT inventory_json FROM data_inventory_commits WHERE command_id=?1",
                [command],
                |r| bounded(r, 0, 4096),
            )?)?;
            let attribution = InventoryAttribution {
                ownership: InventoryOwnership::project(expected_project),
                resources: vec![],
            };
            let expected = CommitInventory {
                primary: attribution.clone(),
                command: attribution.clone(),
                events: vec![attribution],
                companions: Default::default(),
            };
            if saved != expected {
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
                &sequence.to_string(),
                command,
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
        Ok(Some(NativeQualificationOriginal {
            evidence,
            project_owned: inventoried,
        }))
    }
}

#[cfg(test)]
#[path = "execution_receipts_qualification_tests.rs"]
mod tests;
