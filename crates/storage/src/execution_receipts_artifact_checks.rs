//! Fixed artifact-check originals. History authenticates retained bytes only;
//! neither absence of one command nor an old index is current/unused authority.
use super::*;
pub(crate) const INTENT_BYTES: usize = 32 * 1024;
pub(crate) const INDEX_BYTES: usize = 8192;
pub(crate) const MAX_REQUESTS: usize = 64;
pub(crate) fn intent_key(id: Uuid) -> String {
    format!("artifact.check.request.v1.{id}")
}
pub(crate) fn index_key(project: Uuid) -> String {
    format!("artifact.check.index.v1.{project}")
}
pub(crate) fn command(project: Uuid, id: Uuid) -> String {
    format!("artifact-check:{project}:{id}")
}
pub(crate) fn request_domain(id: Uuid) -> String {
    format!("artifact-check-request:{id}")
}
pub(crate) fn index_domain(project: Uuid) -> String {
    format!("artifact-check-index:{project}")
}
fn uuid(value: Option<&Value>) -> Result<Uuid> {
    let text = value
        .and_then(Value::as_str)
        .ok_or(Error::IntegrityFailed)?;
    let id = Uuid::parse_str(text).map_err(|_| Error::IntegrityFailed)?;
    if id.is_nil() || id.to_string() != text {
        return Err(Error::IntegrityFailed);
    }
    Ok(id)
}
pub(crate) fn index_ids(value: &Value, revision: u64) -> Result<Vec<Uuid>> {
    let object = value.as_object().ok_or(Error::IntegrityFailed)?;
    let ids = value
        .get("requests")
        .and_then(Value::as_array)
        .ok_or(Error::IntegrityFailed)?;
    if object.len() != 2
        || ids.is_empty()
        || ids.len() > MAX_REQUESTS
        || revision != ids.len() as u64
        || value.get("revision").and_then(Value::as_u64) != Some(revision)
        || serde_json::to_vec(value)?.len() > INDEX_BYTES
    {
        return Err(Error::IntegrityFailed);
    }
    let ids = ids
        .iter()
        .map(|v| uuid(Some(v)))
        .collect::<Result<Vec<_>>>()?;
    if ids.iter().collect::<BTreeSet<_>>().len() != ids.len() {
        return Err(Error::IntegrityFailed);
    }
    Ok(ids)
}
pub(crate) fn inventory(project: Uuid, value: &Value) -> Result<CommitInventory> {
    let artifact = uuid(value.pointer("/record/request/artifact/artifactId"))?;
    let workspace = uuid(value.pointer("/record/sourceWorkspaceId"))?;
    let mut selected = InventoryAttribution::project(project.to_string());
    // Logical source links only. The authenticated artifact publisher owns its
    // actual BlobRefs; these digest-only pins invent no chunk sizes/reachability.
    selected.resources = [
        format!("worker.artifact.journal.v1.{artifact}"),
        format!("workspace.managed.repository.v1:{workspace}"),
    ]
    .into_iter()
    .map(|identity| InventoryResource {
        kind: InventoryResourceKind::ManagedResource,
        identity,
        bytes: None,
    })
    .collect();
    Ok(CommitInventory {
        primary: selected.clone(),
        command: selected.clone(),
        events: vec![selected, InventoryAttribution::project(project.to_string())],
        companions: [(
            index_key(project),
            InventoryAttribution::project(project.to_string()),
        )]
        .into(),
    })
}
pub(crate) fn validate_value(project: Uuid, id: Uuid, value: &Value) -> Result<bool> {
    if project.is_nil()
        || id.is_nil()
        || serde_json::to_vec(value)?.len() > INTENT_BYTES
        || uuid(value.pointer("/record/requestId"))? != id
        || uuid(value.pointer("/record/request/commandId"))? != id
        || uuid(value.pointer("/record/request/selection/expectedProjectId"))? != project
        || value.pointer("/record/revision").and_then(Value::as_u64) != Some(1)
        || value
            .pointer("/record/executionAvailable")
            .and_then(Value::as_bool)
            != Some(false)
        || value.pointer("/record/state").and_then(Value::as_str) != Some("pendingPrerequisites")
        || value
            .pointer("/record/workspaceRequirement")
            .and_then(Value::as_str)
            != Some("separateValidationAllocation")
    {
        return Err(Error::IntegrityFailed);
    }
    let request = value
        .pointer("/record/request")
        .ok_or(Error::IntegrityFailed)?;
    if value.get("requestDigest").and_then(Value::as_str)
        != Some(hex::encode(Sha256::digest(serde_json::to_vec(request)?)).as_str())
    {
        return Err(Error::IntegrityFailed);
    }
    match value.get("inventoryVersion") {
        None => Ok(false),
        Some(Value::Number(n)) if n.as_u64() == Some(1) => Ok(true),
        _ => Err(Error::IntegrityFailed),
    }
}
fn precharge(
    c: &Connection,
    command: &str,
    max: usize,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<bool> {
    charge(512)?;
    let sizes:Option<(usize,usize,usize,usize,usize)>=c.query_row("SELECT length(CAST(projection_key AS BLOB)),length(CAST(request_hash AS BLOB)),length(CAST(result_json AS BLOB)),length(CAST(projection_json AS BLOB)),length(CAST(recorded_at AS BLOB)) FROM commands WHERE command_id=?1",[command],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?;
    let Some(s) = sizes else {
        if command_evidence_present(c, command, charge)? {
            return Err(Error::IntegrityFailed);
        }
        return Ok(false);
    };
    if s.0 > 256 || s.1 > 64 || s.2 > 1024 || s.3 > max || s.4 > 128 {
        return Err(Error::InvalidInput);
    }
    charge(s.0 + s.1 + s.2 + s.3 + s.4 + command.len())?;
    let result: CommitResult = serde_json::from_str(&c.query_row(
        "SELECT result_json FROM commands WHERE command_id=?1",
        [command],
        |r| bounded(r, 0, 1024),
    )?)?;
    let first = result.first_sequence.ok_or(Error::IntegrityFailed)?;
    let last = result.last_sequence.ok_or(Error::IntegrityFailed)?;
    if first == 0 || last != first.checked_add(1).ok_or(Error::InvalidInput)? {
        return Err(Error::IntegrityFailed);
    }
    for sequence in first..=last {
        charge(512)?;
        let size: usize = c.query_row(
            "SELECT length(CAST(payload_json AS BLOB)) FROM events WHERE sequence=?1",
            [sequence],
            |r| r.get(0),
        )?;
        if size > max {
            return Err(Error::InvalidInput);
        }
        charge(size + 1024)?;
    }
    Ok(true)
}
pub(crate) fn read_original_in(
    c: &Connection,
    key: &[u8; 32],
    project: Uuid,
    id: Uuid,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Option<CommandEvidence>> {
    if project.is_nil() || id.is_nil() {
        return Err(Error::InvalidInput);
    }
    let name = intent_key(id);
    let command = command(project, id);
    if !precharge(c, &command, INTENT_BYTES, charge)? {
        return Ok(None);
    }
    let original = original_charged(c, &command, charge)?.ok_or(Error::IntegrityFailed)?;
    let result: CommitResult = serde_json::from_str(&original.result_json)?;
    let value: Value = serde_json::from_str(&original.projection_json)?;
    let owned = validate_value(project, id, &value)?;
    if original.key != name
        || result.revision != 1
        || result.duplicate
        || original.events.len() != 2
    {
        return Err(Error::IntegrityFailed);
    }
    let first = &original.events[0].0;
    let second = &original.events[1].0;
    if first.project_id != request_domain(id)
        || first.kind != "artifactCheckRequested"
        || first.payload != value
        || second.project_id != index_domain(project)
        || second.kind != "artifactCheckIndexChanged"
    {
        return Err(Error::IntegrityFailed);
    }
    let revision = second
        .payload
        .get("revision")
        .and_then(Value::as_u64)
        .ok_or(Error::IntegrityFailed)?;
    let ids = index_ids(&second.payload, revision)?;
    if ids.last() != Some(&id) {
        return Err(Error::IntegrityFailed);
    }
    original_companion::authenticate_primary(
        c,
        key,
        &name,
        &command,
        &Projection {
            revision: 1,
            value: value.clone(),
        },
        charge,
    )?;
    original_companion::authenticate(
        c,
        key,
        &name,
        &command,
        &index_key(project),
        &Projection {
            revision,
            value: second.payload.clone(),
        },
        charge,
    )?;
    let receipt_name = receipt_command(&command);
    archive_exclusion::charge_private(c, HEAD, &receipt_name, false, charge)?;
    let receipt = original_receipt(c, key, &receipt_name)?.ok_or(Error::IntegrityFailed)?;
    archive_exclusion::charge_private(
        c,
        &receipt.footprint.key,
        &receipt.footprint.command,
        true,
        charge,
    )?;
    let footprint = footprint::read(c, &receipt)?.ok_or(Error::IntegrityFailed)?;
    if footprint.writes.len() != 2
        || !footprint
            .writes
            .iter()
            .any(|w| w.primary && w.key == name && w.before_revision == 0 && w.after_revision == 1)
        || !footprint.writes.iter().any(|w| {
            !w.primary
                && w.key == index_key(project)
                && w.before_revision == revision - 1
                && w.after_revision == revision
        })
    {
        return Err(Error::IntegrityFailed);
    }
    charge(512)?;
    let has_inventory:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM data_inventory_commits WHERE command_id=?1) OR EXISTS(SELECT 1 FROM data_inventory_records WHERE origin_command_id=?1)",[&command],|r|r.get(0))?;
    // The marker is in the authenticated original content/fingerprint. Deleting
    // it from public JSON fails P/Q/private auth; deleting inventory cannot turn
    // that same original into a pre-inventory recipe.
    if has_inventory != owned {
        return Err(Error::IntegrityFailed);
    }
    if owned {
        charge(8192)?;
        let actual: CommitInventory = serde_json::from_str(&c.query_row(
            "SELECT inventory_json FROM data_inventory_commits WHERE command_id=?1",
            [&command],
            |r| bounded(r, 0, 8192),
        )?)?;
        if actual != inventory(project, &value)? {
            return Err(Error::IntegrityFailed);
        }
        for (kind, id) in [
            (InventoryRecordKind::Command, command.clone()),
            (InventoryRecordKind::Event, first.sequence.to_string()),
            (InventoryRecordKind::Event, second.sequence.to_string()),
        ] {
            inventory::census_relations::authenticate(c, kind, &id, &command, charge)?;
        }
        // The immutable primary must still belong to this original. The index
        // may have a later origin; its historical companion is proven above.
        inventory::census_relations::authenticate(
            c,
            InventoryRecordKind::Projection,
            &name,
            &command,
            charge,
        )?;
    }
    charge(0)?;
    Ok(Some(CommandEvidence {
        projection: value,
        result,
        events: original.events.into_iter().map(|(e, _)| e).collect(),
    }))
}
pub(crate) fn authenticate_index_in(
    c: &Connection,
    key: &[u8; 32],
    project: Uuid,
    projection: &Projection,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    let ids = index_ids(&projection.value, projection.revision)?;
    for (offset, id) in ids.iter().enumerate() {
        let original =
            read_original_in(c, key, project, *id, charge)?.ok_or(Error::IntegrityFailed)?;
        if original.events[1].payload
            != serde_json::json!({"revision":offset+1,"requests":&ids[..=offset]})
        {
            return Err(Error::IntegrityFailed);
        }
    }
    charge(0)
}
impl Store {
    pub fn read_native_artifact_check_original(
        &self,
        project: Uuid,
        id: Uuid,
    ) -> Result<Option<CommandEvidence>> {
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let at = std::time::Instant::now();
        let mut bytes = 0usize;
        let result = read_original_in(&tx, &self.key, project, id, &mut |n| {
            bytes = bytes.checked_add(n).ok_or(Error::InvalidInput)?;
            if bytes > 32 * 1024 * 1024 || at.elapsed() > Duration::from_secs(5) {
                return Err(Error::InvalidInput);
            }
            evidence_read_budget::charge(n).map_err(Into::into)
        })?;
        tx.commit()?;
        Ok(result)
    }
    /// Authenticated retained index snapshot, not protected latestness. Missing
    /// public head is unavailable, including on a truly new project; only a
    /// completed native census can authorize its first fixed publication.
    pub fn read_native_artifact_check_index(&self, project: Uuid) -> Result<Projection> {
        if project.is_nil() {
            return Err(Error::InvalidInput);
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let at = std::time::Instant::now();
        let mut bytes = 0usize;
        let mut charge = |n| {
            bytes = bytes.checked_add(n).ok_or(Error::InvalidInput)?;
            if bytes > 32 * 1024 * 1024 || at.elapsed() > Duration::from_secs(5) {
                return Err(Error::InvalidInput);
            }
            evidence_read_budget::charge(n).map_err(Into::into)
        };
        charge(INDEX_BYTES + 512)?;
        let p: Option<(u64, String)> = tx
            .query_row(
                "SELECT revision,value_json FROM projections WHERE projection_key=?1",
                [index_key(project)],
                |r| Ok((r.get(0)?, bounded(r, 1, INDEX_BYTES)?)),
            )
            .optional()?;
        let (revision, json) = p.ok_or(Error::RequestClaimArchiveUnavailable)?;
        let projection = Projection {
            revision,
            value: serde_json::from_str(&json)?,
        };
        authenticate_index_in(&tx, &self.key, project, &projection, &mut charge)?;
        tx.commit()?;
        Ok(projection)
    }
}
/// Authenticate the fixed worker-artifact publication before deriving logical
/// resource links. This reader does not reconstruct its retained filesystem owner.
pub(crate) fn authenticate_artifact_source_in(
    c: &Connection,
    key: &[u8; 32],
    project: Uuid,
    saved: &Value,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    let artifact = uuid(saved.pointer("/record/request/artifact/artifactId"))?;
    let workspace = uuid(saved.pointer("/record/sourceWorkspaceId"))?;
    let job = uuid(saved.pointer("/record/sourceJobId"))?;
    let name = format!("worker.artifact.journal.v1.{artifact}");
    let command = format!("artifact:{artifact}:4");
    if !precharge(c, &command, 64 * 1024, charge)? {
        return Err(Error::IntegrityFailed);
    }
    let source = original_charged(c, &command, charge)?.ok_or(Error::IntegrityFailed)?;
    let body: Value = serde_json::from_str(&source.projection_json)?;
    let result: CommitResult = serde_json::from_str(&source.result_json)?;
    if source.key != name
        || result.revision != 4
        || result.duplicate
        || source.events.len() != 2
        || body.get("revision").and_then(Value::as_u64) != Some(4)
        || body.get("phase").and_then(Value::as_str) != Some("committed")
        || uuid(body.get("artifactId"))? != artifact
        || uuid(body.pointer("/artifact/artifactId"))? != artifact
        || uuid(body.pointer("/source/job/projectId"))? != project
        || uuid(body.pointer("/source/job/workspaceId"))? != workspace
        || uuid(body.pointer("/source/job/jobId"))? != job
        || body.get("source") != body.pointer("/artifact/source")
    {
        return Err(Error::IntegrityFailed);
    }
    let pin = saved
        .pointer("/record/request/artifact")
        .ok_or(Error::IntegrityFailed)?;
    for (from, to) in [
        ("revision", "/artifact/revision"),
        ("snapshotId", "/artifact/archive/snapshotId"),
        ("captureDigest", "/artifact/archive/captureDigest"),
        ("archiveDigest", "/artifact/archive/archiveDigest"),
        ("workingTreeDigest", "/artifact/workingTreeDigest"),
    ] {
        if pin.get(from).is_none() || pin.get(from) != body.pointer(to) {
            return Err(Error::IntegrityFailed);
        }
    }
    let event = &source.events[0].0;
    if event.project_id != format!("worker-artifact:{artifact}")
        || event.kind != "workerArtifactProgress"
        || event.payload != body
        || saved.pointer("/record/artifactPublication/commandId")
            != Some(&Value::from(command.clone()))
        || saved.pointer("/record/artifactPublication/eventId")
            != Some(&Value::from(event.id.clone()))
        || saved
            .pointer("/record/artifactPublication/eventSequence")
            .and_then(Value::as_u64)
            != Some(event.sequence)
        || saved
            .pointer("/record/artifactPublication/revision")
            .and_then(Value::as_u64)
            != Some(4)
    {
        return Err(Error::IntegrityFailed);
    }
    original_companion::authenticate_primary(
        c,
        key,
        &name,
        &command,
        &Projection {
            revision: 4,
            value: body,
        },
        charge,
    )
}
