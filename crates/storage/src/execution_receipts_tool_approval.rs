//! Historical originals for the two fixed native tool-approval families. These
//! reads authenticate provenance; they never establish protected latestness,
//! policy qualification, a live callback, or permission to send a response.
use super::*;

#[derive(Clone, Copy)]
enum Selection {
    Policies,
    Requests(Uuid),
}
impl Selection {
    fn key(&self) -> String {
        match self {
            Self::Policies => "native.tool.policies.v1".into(),
            Self::Requests(dispatch) => format!("native.tool.requests.v1:{dispatch}"),
        }
    }
}

impl Store {
    pub fn read_native_tool_policy_original(
        &self,
        command: &str,
    ) -> Result<Option<CommandEvidence>> {
        self.read_tool_approval_original(Selection::Policies, command)
    }

    pub fn read_native_tool_request_original(
        &self,
        dispatch: Uuid,
        command: &str,
    ) -> Result<Option<CommandEvidence>> {
        if dispatch.is_nil() {
            return Err(Error::InvalidInput);
        }
        self.read_tool_approval_original(Selection::Requests(dispatch), command)
    }

    fn read_tool_approval_original(
        &self,
        selection: Selection,
        command: &str,
    ) -> Result<Option<CommandEvidence>> {
        validate_id(command)?;
        let name = selection.key();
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
            || lengths.3 > MAX_COMMIT_BYTES
            || lengths.4 > 128
        {
            return Err(Error::InvalidInput);
        }
        // Precharge public legacy bytes without demanding an inventory they did
        // not originally possess. The protected original is still mandatory.
        charge(lengths.0 + lengths.1 + lengths.2 + lengths.3 + lengths.4 + command.len())?;
        let result: CommitResult = serde_json::from_str(&tx.query_row(
            "SELECT result_json FROM commands WHERE command_id=?1",
            [command],
            |r| bounded(r, 0, 1024),
        )?)?;
        let sequence = result.first_sequence.ok_or(Error::IntegrityFailed)?;
        if result.revision == 0
            || result.revision > i64::MAX as u64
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
        if event_bytes > 1024 {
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
        if projection.value.get("revision").and_then(Value::as_u64) != Some(result.revision) {
            return Err(Error::IntegrityFailed);
        }
        let event = &original.events[0].0;
        let project = Uuid::parse_str(&event.project_id).map_err(|_| Error::IntegrityFailed)?;
        if project.is_nil() || project.to_string() != event.project_id {
            return Err(Error::IntegrityFailed);
        }
        let guards = match selection {
            Selection::Policies => policy_guards(&projection.value, event)?,
            Selection::Requests(dispatch) => {
                let payload = if event.kind == "toolApprovalsInterrupted" {
                    serde_json::json!({"dispatchId":dispatch})
                } else if matches!(
                    event.kind.as_str(),
                    "toolApprovalRequested"
                        | "toolDecisionCommitted"
                        | "toolResponseClaimed"
                        | "toolResponseWritten"
                        | "toolRequestInterrupted"
                        | "toolRequestInvalidated"
                ) {
                    serde_json::json!({"dispatchId":dispatch,"revision":result.revision})
                } else {
                    return Err(Error::IntegrityFailed);
                };
                if projection
                    .value
                    .pointer("/attempt/dispatchId")
                    .and_then(Value::as_str)
                    != Some(dispatch.to_string().as_str())
                    || projection
                        .value
                        .pointer("/attempt/projectId")
                        .and_then(Value::as_str)
                        != Some(event.project_id.as_str())
                    || event.payload != payload
                {
                    return Err(Error::IntegrityFailed);
                }
                Vec::new()
            }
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
        let mut expected = CommitInventory::project(&event.project_id, 1);
        if matches!(selection, Selection::Policies) {
            let app = InventoryAttribution {
                ownership: application(),
                resources: vec![],
            };
            expected.primary = app.clone();
            expected.command = app;
        }
        // Presence alone cannot distinguish a legacy unowned original from
        // erased new inventory. Reconstruct the complete fixed recipe and bind
        // its fingerprint to the protected original in either case.
        let events = [NewEvent::new(
            &event.project_id,
            &event.kind,
            event.payload.clone(),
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
            result.revision - 1,
            command,
            &projection.value,
            &events,
            &[],
            &guards,
            inventoried.then_some(&expected),
            0,
        )?;
        if prepared.namespace_fingerprint() != original.fingerprint {
            return Err(Error::IntegrityFailed);
        }
        if inventoried {
            charge(4096)?;
            let saved: CommitInventory = serde_json::from_str(&tx.query_row(
                "SELECT inventory_json FROM data_inventory_commits WHERE command_id=?1",
                [command],
                |r| bounded(r, 0, 4096),
            )?)?;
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
        Ok(Some(evidence))
    }
}

/// Only the ceiling named by this original event supplied commit guards.
/// Historical guard revisions are recipe bytes, never current authorization.
fn policy_guards(projection: &Value, event: &EventRecord) -> Result<Vec<ProjectionGuard>> {
    let profile = event
        .payload
        .get("profileId")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
        .filter(|u| !u.is_nil())
        .ok_or(Error::IntegrityFailed)?;
    let revision = event
        .payload
        .get("revision")
        .and_then(Value::as_u64)
        .filter(|r| *r > 0)
        .ok_or(Error::IntegrityFailed)?;
    if event.kind != "toolPolicyQualified"
        || event.payload != serde_json::json!({"profileId":profile,"revision":revision})
    {
        return Err(Error::IntegrityFailed);
    }
    let ceiling = projection
        .get("entries")
        .and_then(|entries| entries.get(format!("{}:{profile}", event.project_id)))
        .ok_or(Error::IntegrityFailed)?;
    if ceiling.get("projectId").and_then(Value::as_str) != Some(event.project_id.as_str())
        || ceiling.get("profileId").and_then(Value::as_str) != Some(profile.to_string().as_str())
        || ceiling.get("revision").and_then(Value::as_u64) != Some(revision)
    {
        return Err(Error::IntegrityFailed);
    }
    match ceiling.get("workspaceCapabilities") {
        None | Some(Value::Null) => Ok(vec![]),
        Some(capabilities) => {
            let guards = capabilities
                .pointer("/workspace/guards")
                .ok_or(Error::IntegrityFailed)?;
            // The native managed-workspace producer has exactly three guards.
            let guards: [ProjectionGuard; 3] = serde_json::from_value(guards.clone())?;
            Ok(guards.to_vec())
        }
    }
}

#[cfg(test)]
#[path = "execution_receipts_tool_approval_tests.rs"]
mod tests;
