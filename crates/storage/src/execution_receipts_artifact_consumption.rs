//! Fixed five-step dependency-consumption originals. These are historical
//! records, never a materializer, a current source grant or an unused-ID proof.
use super::*;
const BODY_BYTES: usize = 64 * 1024;
fn name(workspace: Uuid) -> String {
    format!("artifact.consumption.v1.{workspace}")
}
fn command(workspace: Uuid, revision: u64) -> String {
    format!("artifact-consumption:{workspace}:{revision}")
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
fn declared(value: &Value, workspace: Uuid, revision: u64) -> Result<bool> {
    exact_uuid(value.get("nonce"))?;
    let phases = [
        "intent",
        "sourceAuthenticated",
        "preparationEntering",
        "preparedEvidence",
        "prepared",
    ];
    if exact_uuid(value.pointer("/record/workspaceId"))? != workspace
        || value.pointer("/record/revision").and_then(Value::as_u64) != Some(revision)
        || value.pointer("/record/phase").and_then(Value::as_str)
            != Some(phases[(revision - 1) as usize])
        || value
            .pointer("/record/executionAvailable")
            .and_then(Value::as_bool)
            != Some(false)
        || value
            .pointer("/record/coreGeneration")
            .and_then(Value::as_u64)
            .is_none_or(|n| n == 0)
    {
        return Err(Error::IntegrityFailed);
    }
    exact_uuid(value.pointer("/record/coreInstance"))?;
    exact_uuid(value.pointer("/record/jobId"))?;
    match value.get("inventoryVersion") {
        None => Ok(false),
        Some(Value::Number(n)) if n.as_u64() == Some(1) => Ok(true),
        _ => Err(Error::IntegrityFailed),
    }
}
fn inventory(value: &Value, workspace: Uuid, revision: u64) -> Result<CommitInventory> {
    let project = exact_uuid(value.pointer("/record/input/scope/selection/expectedProjectId"))?;
    let artifact = exact_uuid(value.pointer("/record/input/selected/artifact/artifactId"))?;
    let source = exact_uuid(value.pointer("/record/input/artifactSource/workspaceId"))?;
    let volume = exact_uuid(value.pointer("/record/destination/volumeId"))?;
    let mut attribution = InventoryAttribution::project(project.to_string());
    attribution.resources = [
        format!("worker.artifact.journal.v1.{artifact}"),
        repository(source),
        repository(workspace),
        format!("workspace.storage.volume.v1:{volume}"),
    ]
    .into_iter()
    .collect::<BTreeSet<_>>()
    .into_iter()
    .map(|identity| InventoryResource {
        kind: InventoryResourceKind::ManagedResource,
        identity,
        bytes: None,
    })
    .collect();
    Ok(CommitInventory {
        primary: attribution.clone(),
        command: attribution.clone(),
        events: vec![attribution.clone()],
        companions: if revision == 5 {
            [(
                repository(workspace),
                InventoryAttribution {
                    ownership: attribution.ownership,
                    resources: [
                        repository(workspace),
                        format!("workspace.storage.volume.v1:{volume}"),
                    ]
                    .into_iter()
                    .map(|identity| InventoryResource {
                        kind: InventoryResourceKind::ManagedResource,
                        identity,
                        bytes: None,
                    })
                    .collect(),
                },
            )]
            .into()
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
    if event_bytes > BODY_BYTES {
        return Err(Error::InvalidInput);
    }
    charge(event_bytes + 1024)?;
    let original = original_charged(c, &command, charge)?.ok_or(Error::IntegrityFailed)?;
    let value: Value = serde_json::from_str(&original.projection_json)?;
    let owned = declared(&value, workspace, revision)?;
    if original.key != name || original.events.len() != 1 {
        return Err(Error::IntegrityFailed);
    }
    let event = &original.events[0].0;
    if event.project_id != format!("artifact-consumption:{workspace}")
        || event.kind != "artifactConsumed"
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
    // job/dependency/volume guard list was not saved; never reconstruct it from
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
    if footprint.writes.len() != if revision == 5 { 2 } else { 1 }
        || !footprint.writes.iter().any(|w| {
            w.primary
                && w.key == name
                && w.before_revision == revision - 1
                && w.after_revision == revision
        })
    {
        return Err(Error::IntegrityFailed);
    }
    if revision == 5
        && !footprint.writes.iter().any(|w| {
            !w.primary
                && w.key == repository(workspace)
                && w.before_revision == 0
                && w.after_revision == 1
        })
    {
        return Err(Error::IntegrityFailed);
    }
    // The repository projection is mutable. Its protected original footprint
    // is historical evidence even after a later native repository publication.
    // The fixed companion reader below authenticates the exact reconstructed
    // body; this primary-only history never supplies a current repository.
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
        inventory::census_relations::authenticate(
            c,
            InventoryRecordKind::Event,
            &sequence.to_string(),
            &command,
            charge,
        )?;
        // Command/Event attribution authenticates the entire original inventory
        // and original projection-binding map against its Q-bound fingerprint.
        // Do not compare the companion's later mutable row to its old origin.
    }
    charge(0)?;
    Ok(Some(CommandEvidence {
        projection: value,
        result,
        events: original.events.into_iter().map(|(e, _)| e).collect(),
    }))
}
impl Store {
    /// Authenticate only the fixed rev5 repository companion reconstructed by
    /// the domain's typed historical reader. This validates no current state and
    /// grants no writer, materializer, allocation or execution authority.
    pub fn authenticate_native_artifact_consumption_repository_original(
        &self,
        workspace: Uuid,
        expected: &Value,
    ) -> Result<()> {
        if workspace.is_nil() {
            return Err(Error::InvalidInput);
        }
        struct Bound(usize);
        impl std::io::Write for Bound {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                if bytes.len() > self.0 {
                    return Err(std::io::Error::other("Original companion bound"));
                }
                self.0 -= bytes.len();
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut bound = Bound(BODY_BYTES);
        serde_json::to_writer(&mut bound, expected).map_err(|_| Error::InvalidInput)?;
        let mut charge = budget();
        charge(BODY_BYTES - bound.0)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let original =
            read_in(&tx, &self.key, workspace, 5, &mut charge)?.ok_or(Error::IntegrityFailed)?;
        let source = &original.projection;
        if expected.as_object().is_none_or(|v| v.len() != 3)
            || expected.get("snapshot") != source.pointer("/record/repository")
            || expected.get("active_command") != Some(&Value::Null)
            || !expected
                .get("digest")
                .and_then(Value::as_str)
                .is_some_and(hash)
            || exact_uuid(expected.pointer("/snapshot/binding/workspaceId"))? != workspace
            || exact_uuid(expected.pointer("/snapshot/binding/projectId"))?
                != exact_uuid(source.pointer("/record/input/scope/selection/expectedProjectId"))?
            || exact_uuid(expected.pointer("/snapshot/volumeId"))?
                != exact_uuid(source.pointer("/record/destination/volumeId"))?
        {
            return Err(Error::IntegrityFailed);
        }
        original_companion::authenticate(
            &tx,
            &self.key,
            &name(workspace),
            &command(workspace, 5),
            &repository(workspace),
            &Projection {
                revision: 1,
                value: expected.clone(),
            },
            &mut charge,
        )?;
        charge(0)?;
        tx.commit()?;
        Ok(())
    }
    /// One fixed original; None is not permission to create a new materializer.
    pub fn read_native_artifact_consumption_original(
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
    pub fn read_native_artifact_consumption_originals(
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
#[path = "execution_receipts_artifact_consumption_tests.rs"]
mod tests;
