//! Fixed integration workspace history, not materialization or release authority.
use super::*;
const BODY_BYTES: usize = 128 * 1024;
fn name(workspace: Uuid) -> String {
    format!("integration.workspace.v1.{workspace}")
}
fn command(workspace: Uuid, revision: u64) -> String {
    format!("integration-workspace:{workspace}:{revision}")
}
fn binding_key(project: Uuid, candidate: Uuid) -> String {
    format!("integration.workspace.candidate.v1.{project}.{candidate}")
}
fn candidate_key(project: Uuid, candidate: Uuid) -> String {
    format!("integration.candidate.v1.{project}.{candidate}")
}
fn repository(workspace: Uuid) -> String {
    format!("workspace.managed.repository.v1:{workspace}")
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
fn binding(value: &Value, workspace: Uuid) -> Result<Value> {
    Ok(
        serde_json::json!({"revision":1,"projectId":exact_uuid(value.pointer("/record/command/selection/expectedProjectId"))?,
        "candidateId":exact_uuid(value.pointer("/record/command/candidateId"))?,
        "commandId":exact_uuid(value.pointer("/record/command/commandId"))?, "workspaceId":workspace}),
    )
}
fn declared(value: &Value, workspace: Uuid, revision: u64) -> Result<bool> {
    exact_uuid(value.get("ownerNonce"))?;
    let project = exact_uuid(value.pointer("/record/command/selection/expectedProjectId"))?;
    let candidate = exact_uuid(value.pointer("/record/command/candidateId"))?;
    let digest = Sha256::digest(format!(
        "CodeSwitchOS/integration-workspace/v1/{project}/{candidate}"
    ));
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest[..16]);
    let phases = [
        "intent",
        "sourceAuthenticated",
        "preparationEntering",
        "preparedEvidence",
        "prepared",
    ];
    if workspace != Uuid::from_bytes(bytes)
        || exact_uuid(value.pointer("/record/workspaceId"))? != workspace
        || value.pointer("/record/revision").and_then(Value::as_u64) != Some(revision)
        || value.pointer("/record/phase").and_then(Value::as_str)
            != Some(phases[(revision - 1) as usize])
        || value
            .pointer("/record/executionAvailable")
            .and_then(Value::as_bool)
            != Some(false)
        || value
            .pointer("/record/requestedBy/coreGeneration")
            .and_then(Value::as_u64)
            .is_none_or(|n| n == 0)
        || !value
            .get("immutableDigest")
            .and_then(Value::as_str)
            .is_some_and(hash)
        || exact_uuid(value.pointer("/record/sourceCandidate/candidateId"))? != candidate
        || exact_uuid(value.pointer("/record/sourceCandidate/request/selection/expectedProjectId"))?
            != project
    {
        return Err(Error::IntegrityFailed);
    }
    exact_uuid(value.pointer("/record/requestedBy/coreInstance"))?;
    match value.get("inventoryVersion") {
        None => Ok(false),
        Some(Value::Number(n)) if n.as_u64() == Some(1) => Ok(true),
        _ => Err(Error::IntegrityFailed),
    }
}
fn inventory(value: &Value, workspace: Uuid, revision: u64) -> Result<CommitInventory> {
    let project = exact_uuid(value.pointer("/record/command/selection/expectedProjectId"))?;
    let candidate = exact_uuid(value.pointer("/record/command/candidateId"))?;
    let volume = exact_uuid(value.pointer("/record/destinationVolume/volumeId"))?;
    let inputs = value
        .pointer("/record/sourceCandidate/inputs/artifacts")
        .and_then(Value::as_array)
        .filter(|v| v.len() == 2)
        .ok_or(Error::IntegrityFailed)?;
    let blob: BlobRef = serde_json::from_value(
        value
            .pointer("/record/sourceCandidate/frozenRecord")
            .cloned()
            .ok_or(Error::IntegrityFailed)?,
    )?;
    if !hash(&blob.hash) || blob.size > 64 * 1024 * 1024 {
        return Err(Error::IntegrityFailed);
    }
    let mut logical = BTreeSet::from([
        candidate_key(project, candidate),
        name(workspace),
        format!("workspace.storage.volume.v1:{volume}"),
    ]);
    for input in inputs {
        logical.insert(repository(exact_uuid(input.get("workspaceId"))?));
    }
    let mut owner = InventoryAttribution::project(project.to_string());
    // This direct BlobRef was frozen in the exact original candidate. Upper
    // publication reauthenticates that source before using its physical bytes.
    owner.resources.push(InventoryResource::blob(&blob));
    owner
        .resources
        .extend(logical.into_iter().map(|identity| InventoryResource {
            kind: InventoryResourceKind::ManagedResource,
            identity,
            bytes: None,
        }));
    let bound = InventoryAttribution {
        ownership: owner.ownership.clone(),
        resources: BTreeSet::from([candidate_key(project, candidate), name(workspace)])
            .into_iter()
            .map(|identity| InventoryResource {
                kind: InventoryResourceKind::ManagedResource,
                identity,
                bytes: None,
            })
            .collect(),
    };
    Ok(CommitInventory {
        primary: owner.clone(),
        command: owner.clone(),
        events: if revision == 1 {
            vec![owner, bound.clone()]
        } else {
            vec![owner]
        },
        companions: if revision == 1 {
            [(binding_key(project, candidate), bound)].into()
        } else {
            Default::default()
        },
    })
}
fn read_in(
    c: &Connection,
    key: &[u8; 32],
    workspace: Uuid,
    revision: u64,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Option<CommandEvidence>> {
    let name = name(workspace);
    let command = command(workspace, revision);
    charge(512)?;
    let lengths: Option<(usize,usize,usize,usize,usize)> = c.query_row(
        "SELECT length(CAST(projection_key AS BLOB)),length(CAST(request_hash AS BLOB)),length(CAST(result_json AS BLOB)),length(CAST(projection_json AS BLOB)),length(CAST(recorded_at AS BLOB)) FROM commands WHERE command_id=?1",
        [&command], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?;
    let Some(s) = lengths else {
        if command_evidence_present(c, &command, charge)? {
            return Err(Error::IntegrityFailed);
        }
        return Ok(None);
    };
    if s.0 > 256 || s.1 > 64 || s.2 > 1024 || s.3 > BODY_BYTES || s.4 > 128 {
        return Err(Error::InvalidInput);
    }
    // Legacy originals have no inventory. Bound their actual public fields
    // before decoding, then authenticate the unchanged protected original.
    charge(s.0 + s.1 + s.2 + s.3 + s.4 + command.len())?;
    let result: CommitResult = serde_json::from_str(&c.query_row(
        "SELECT result_json FROM commands WHERE command_id=?1",
        [&command],
        |r| bounded(r, 0, 1024),
    )?)?;
    let sequence = result.first_sequence.ok_or(Error::IntegrityFailed)?;
    if result.revision != revision
        || result.duplicate
        || sequence == 0
        || result.last_sequence != sequence.checked_add(if revision == 1 { 1 } else { 0 })
    {
        return Err(Error::IntegrityFailed);
    }
    for offset in 0..if revision == 1 { 2 } else { 1 } {
        charge(512)?;
        let event_bytes: usize = c.query_row(
            "SELECT length(CAST(payload_json AS BLOB)) FROM events WHERE sequence=?1",
            [sequence + offset],
            |r| r.get(0),
        )?;
        if event_bytes > BODY_BYTES {
            return Err(Error::InvalidInput);
        }
        charge(event_bytes + 1024)?;
    }
    let original = original_charged(c, &command, charge)?.ok_or(Error::IntegrityFailed)?;
    let value: Value = serde_json::from_str(&original.projection_json)?;
    let owned = declared(&value, workspace, revision)?;
    if original.key != name || original.events.len() != if revision == 1 { 2 } else { 1 } {
        return Err(Error::IntegrityFailed);
    }
    let event = &original.events[0].0;
    if event.project_id != format!("integration-workspace:{workspace}")
        || event.kind != "integrationWorkspaceProgress"
        || event.payload != value
    {
        return Err(Error::IntegrityFailed);
    }
    original_companion::authenticate_primary(
        c,
        key,
        &name,
        &command,
        &Projection {
            revision,
            value: value.clone(),
        },
        charge,
    )?;
    // This joins the exact saved fingerprint to protected Q. The variable old
    // candidate/project/team/volume guard list was not saved; never reconstruct it from
    // today's heads or claim this historical read authorizes another commit.
    let receipt_name = receipt_command(&command);
    archive_exclusion::charge_private(c, HEAD, &receipt_name, false, charge)?;
    let receipt = original_receipt(c, key, &receipt_name)?.ok_or(Error::IntegrityFailed)?;
    if receipt.before != receipt.after || receipt.before.revision == 0 {
        return Err(Error::IntegrityFailed);
    }
    archive_exclusion::charge_private(
        c,
        &receipt.footprint.key,
        &receipt.footprint.command,
        true,
        charge,
    )?;
    let footprint = footprint::read(c, &receipt)?.ok_or(Error::IntegrityFailed)?;
    if footprint.writes.len() != if revision == 1 { 2 } else { 1 }
        || !footprint.writes.iter().any(|w| {
            w.primary
                && w.key == name
                && w.before_revision == revision - 1
                && w.after_revision == revision
        })
    {
        return Err(Error::IntegrityFailed);
    }
    let project = exact_uuid(value.pointer("/record/command/selection/expectedProjectId"))?;
    let candidate = exact_uuid(value.pointer("/record/command/candidateId"))?;
    let companion = binding_key(project, candidate);
    if revision == 1 {
        let expected = binding(&value, workspace)?;
        let event = &original.events[1].0;
        if event.project_id != format!("integration-workspace-candidate:{project}:{candidate}")
            || event.kind != "integrationWorkspaceBound"
            || event.payload != expected
            || !footprint.writes.iter().any(|w| {
                !w.primary && w.key == companion && w.before_revision == 0 && w.after_revision == 1
            })
        {
            return Err(Error::IntegrityFailed);
        }
        original_companion::authenticate(
            c,
            key,
            &name,
            &command,
            &companion,
            &Projection {
                revision: 1,
                value: expected,
            },
            charge,
        )?;
    }
    charge(512)?;
    let has_inventory:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM data_inventory_commits WHERE command_id=?1) OR EXISTS(SELECT 1 FROM data_inventory_records WHERE origin_command_id=?1)",[&command],|r|r.get(0))?;
    // The version is protected original content. Erasing all public inventory
    // or the public marker cannot turn a new original into a legacy original.
    if owned != has_inventory {
        return Err(Error::IntegrityFailed);
    }
    if owned {
        charge(8192)?;
        let saved: CommitInventory = serde_json::from_str(&c.query_row(
            "SELECT inventory_json FROM data_inventory_commits WHERE command_id=?1",
            [&command],
            |r| bounded(r, 0, 8192),
        )?)?;
        if saved != inventory(&value, workspace, revision)? {
            return Err(Error::IntegrityFailed);
        }
        inventory::census_relations::authenticate(
            c,
            InventoryRecordKind::Command,
            &command,
            &command,
            charge,
        )?;
        for (event, _) in &original.events {
            inventory::census_relations::authenticate(
                c,
                InventoryRecordKind::Event,
                &event.sequence.to_string(),
                &command,
                charge,
            )?;
        }
        if revision == 1 {
            inventory::census_relations::authenticate(
                c,
                InventoryRecordKind::Projection,
                &companion,
                &command,
                charge,
            )?;
        }
    }
    charge(0)?;
    Ok(Some(CommandEvidence {
        projection: value,
        result,
        events: original.events.into_iter().map(|(e, _)| e).collect(),
    }))
}
impl Store {
    /// One fixed original; None is not permission to create a new materializer.
    pub fn read_native_integration_workspace_original(
        &self,
        workspace: Uuid,
        revision: u64,
    ) -> Result<Option<CommandEvidence>> {
        if workspace.is_nil() || !(1..=5).contains(&revision) {
            return Err(Error::InvalidInput);
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let result = read_in(&tx, &self.key, workspace, revision, &mut budget())?;
        tx.commit()?;
        Ok(result)
    }
    /// The finite original chain in one read snapshot and one aggregate budget.
    /// Missing known witnesses refuse; this is not a general namespace census.
    pub fn read_native_integration_workspace_originals(
        &self,
        workspace: Uuid,
    ) -> Result<[Option<CommandEvidence>; 5]> {
        if workspace.is_nil() {
            return Err(Error::InvalidInput);
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut charge = budget();
        let mut result = std::array::from_fn(|_| None);
        for (offset, entry) in result.iter_mut().enumerate() {
            *entry = read_in(&tx, &self.key, workspace, offset as u64 + 1, &mut charge)?;
        }
        charge(0)?;
        tx.commit()?;
        Ok(result)
    }
}
fn budget() -> impl FnMut(usize) -> Result<()> {
    let started = std::time::Instant::now();
    let mut bytes = 0usize;
    move |n| {
        bytes = bytes.checked_add(n).ok_or(Error::InvalidInput)?;
        if bytes > 32 * 1024 * 1024 || started.elapsed() > Duration::from_secs(5) {
            return Err(Error::InvalidInput);
        }
        evidence_read_budget::charge(n).map_err(Into::into)
    }
}
#[cfg(test)]
#[path = "execution_receipts_integration_workspace_tests.rs"]
mod tests;
