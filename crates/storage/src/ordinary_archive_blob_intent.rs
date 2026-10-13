//! Expected first-append body ownership before any BlobStore publication.
//! This is private project content/reachability, never a request claim or Fresh.
use super::*;
const PREFIX: &str = "ordinary.archive.v1.blob-intent.";
const COMMAND: &str = "ordinary-archive-blob-intent:v1:";
pub(super) const EVENT: &str = "ordinaryArchiveBlobIntentV1";
#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Source {
    key: String,
    revision: u64,
    command: Option<String>,
    projection: Option<Value>,
}
#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::ordinary_archive) struct Record {
    format: u32,
    pub(in crate::ordinary_archive) identity: RequestIdentity,
    pub(in crate::ordinary_archive) epoch: Uuid,
    core_instance: Uuid,
    core_generation: u64,
    source: Vec<Source>,
    changes: Vec<ArchiveRecordChange>,
    guards: Vec<ProjectionGuard>,
}
pub(super) fn key(project: Uuid, request: Uuid) -> String {
    format!("{PREFIX}{project}.{request}")
}
fn command(project: Uuid, request: Uuid) -> String {
    format!("{COMMAND}{project}:{request}")
}
pub(in crate::ordinary_archive) fn family(name: &str) -> bool {
    name.starts_with(PREFIX)
}
fn event(record: &Record, value: &Value) -> NewEvent {
    NewEvent::new(record.identity.project_id.to_string(), EVENT, value.clone())
}
fn inventory(record: &Record) -> Result<CommitInventory> {
    let mut blobs = BTreeMap::new();
    for change in &record.changes {
        if let Some(blob) = change.body() {
            if blobs
                .insert(blob.hash.clone(), blob.clone())
                .is_some_and(|prior| prior != *blob)
            {
                return Err(Error::IntegrityFailed);
            }
        }
    }
    let resources: Vec<_> = blobs.values().map(InventoryResource::blob).collect();
    let mut value = CommitInventory::project(&record.identity.project_id.to_string(), 1);
    value.primary.resources = resources.clone();
    value.command.resources = resources.clone();
    value.events[0].resources = resources;
    Ok(value)
}
fn validate(record: &Record) -> Result<()> {
    record.identity.validate()?;
    if record.format != 1
        || record.epoch.is_nil()
        || record.core_instance.is_nil()
        || record.core_generation == 0
        || record.changes.len() != 3
        || record.source.len() < 3
        || record.source.len() > 4
        || record.guards.len() != record.source.len() + 1
        || serde_json::to_vec(record)?.len() > METADATA_BYTES
    {
        return Err(Error::InvalidInput);
    }
    let original = ProtectedRequestRecord {
        format: 1,
        identity: record.identity.clone(),
        provenance: RequestProvenance::Live,
        publication_digest: None,
    };
    validate_fresh_changes(&original, &record.changes)?;
    let mut kinds = BTreeSet::new();
    let mut bytes = 0u64;
    for change in &record.changes {
        change.validate()?;
        let kind = match change {
            ArchiveRecordChange::Conversation { .. } => 0,
            ArchiveRecordChange::Turn { .. } => 1,
            ArchiveRecordChange::ActiveTurn { .. } => 2,
            ArchiveRecordChange::Domain { .. } => return Err(Error::InvalidInput),
        };
        if !kinds.insert(kind) || change.project_id() != record.identity.project_id {
            return Err(Error::InvalidInput);
        }
        if let Some(blob) = change.body() {
            bytes = bytes.checked_add(blob.size).ok_or(Error::InvalidInput)?;
        }
    }
    if bytes > MAX_COMMIT_BYTES as u64 {
        return Err(Error::InvalidInput);
    }
    let mut keys = BTreeSet::new();
    for (source, guard) in record.source.iter().zip(&record.guards) {
        validate_id(&source.key)?;
        if source.key != guard.key
            || source.revision != guard.expected_revision
            || !keys.insert(source.key.clone())
            || (source.revision == 0) != source.command.is_none()
            || source.command.is_none() != source.projection.is_none()
        {
            return Err(Error::IntegrityFailed);
        }
    }
    // Only the exact changed header/active/new turn plus an optional closed
    // previous turn may be captured. A same-project arbitrary key is not a
    // source baseline and must not be smuggled into this private intent.
    let expected: BTreeMap<_, _> = record
        .changes
        .iter()
        .map(|change| (change.key(), change.expected_revision()))
        .collect();
    let mut seen = BTreeSet::new();
    for source in &record.source {
        if let Some(revision) = expected.get(&source.key) {
            if source.revision != *revision || !seen.insert(source.key.clone()) {
                return Err(Error::IntegrityFailed);
            }
        } else {
            let turn: IndexedTurnRecord =
                serde_json::from_value(source.projection.clone().ok_or(Error::IntegrityFailed)?)?;
            turn.validate()?;
            if source.key != turn.key()
                || source.revision == 0
                || !turn.closed
                || turn.identity.project_id != record.identity.project_id
                || turn.identity.conversation_id != record.identity.conversation_id
                || turn.identity.request_id == record.identity.request_id
                || turn.identity.turn_id == record.identity.turn_id
            {
                return Err(Error::IntegrityFailed);
            }
        }
    }
    if seen.len() != 3 {
        return Err(Error::IntegrityFailed);
    }
    let lifecycle = record.guards.last().ok_or(Error::IntegrityFailed)?;
    if lifecycle.key != format!("project.lifecycle.v1.{}", record.identity.project_id)
        || keys.contains(&lifecycle.key)
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
fn prepared<'a>(
    record: &'a Record,
    name: &'a str,
    original: &'a str,
    value: &'a Value,
    events: &'a [NewEvent],
    inventory: &'a CommitInventory,
) -> Result<commit_engine::PreparedCommit<'a>> {
    commit_engine::PreparedCommit::new(
        name,
        0,
        original,
        value,
        events,
        &[],
        &record.guards,
        Some(inventory),
        0,
    )
}
pub(super) fn read_in(
    c: &Connection,
    material: &[u8; 32],
    name: &str,
    original: &str,
) -> Result<Option<(Record, CommitResult)>> {
    read_in_charged(c, material, name, original, &mut |_| Ok(()))
}
pub(in crate::ordinary_archive) fn read_in_charged(
    c: &Connection,
    material: &[u8; 32],
    name: &str,
    original: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Option<(Record, CommitResult)>> {
    // Preserve an absent intent as absence without interpreting a surviving
    // public row or original receipt as a fresh identity. Charge the fixed
    // selectors before either original/latest decoder allocates a DTO.
    if !crate::commit_engine::execution_receipts::fixed_original_evidence_present(
        c, name, original, charge,
    )? {
        return Ok(None);
    }
    // Two independent public original/latest reads precede DTO construction.
    crate::commit_engine::execution_receipts::charge_inventoried_fixed(c, name, original, charge)?;
    crate::commit_engine::execution_receipts::charge_inventoried_fixed(c, name, original, charge)?;
    let first = inventory::authenticated_command_projection_in(c, name, original)?;
    let current = inventory::authenticated_latest_projection_in(c, name)?;
    match (first, current) {
        (None, None) => Ok(None),
        (Some(first), Some(current))
            if first.result == current.result
                && first.result.revision == 1
                && first.result.first_sequence.is_some()
                && first.result.first_sequence == first.result.last_sequence
                && current.command_id == original
                && first.projection == current.projection
                && first.ownership == current.ownership =>
        {
            let record: Record = serde_json::from_value(first.projection.clone())?;
            validate(&record)?;
            if name != key(record.identity.project_id, record.identity.request_id)
                || original != command(record.identity.project_id, record.identity.request_id)
                || first.ownership
                    != InventoryOwnership::project(record.identity.project_id.to_string())
            {
                return Err(Error::IntegrityFailed);
            }
            let events = [event(&record, &first.projection)];
            let inventory = inventory(&record)?;
            let prepared = prepared(
                &record,
                name,
                original,
                &first.projection,
                &events,
                &inventory,
            )?;
            crate::commit_engine::execution_receipts::authenticate_guarded_witness_charged(
                c, material, &prepared, charge,
            )?;
            Ok(Some((record, first.result)))
        }
        _ => Err(Error::IntegrityFailed),
    }
}
impl Record {
    pub(in crate::ordinary_archive) fn census_expected_blobs(&self) -> Result<Vec<BlobRef>> {
        let mut values = BTreeMap::new();
        for change in &self.changes {
            if let Some(blob) = change.body() {
                if values
                    .insert(blob.hash.clone(), blob.clone())
                    .is_some_and(|old| old != *blob)
                {
                    return Err(Error::IntegrityFailed);
                }
            }
        }
        Ok(values.into_values().collect())
    }
}
impl Store {
    /// Native first-append owner only. The exact request capability remains
    /// unconsumed here: this records expected ownership, never a Fresh claim.
    #[allow(clippy::too_many_arguments)]
    pub fn retain_archive_append_blob_intent(
        &self,
        dispatch: &DispatchGuard<'_>,
        native: &ArchiveNewRequestIntent,
        core_instance: Uuid,
        core_generation: u64,
        original: &ProtectedRequestRecord,
        changes: &[ArchiveRecordChange],
        guards: &[ProjectionGuard],
        lifecycle: &ProjectionGuard,
    ) -> Result<()> {
        self.validate_dispatch_guard(dispatch)?;
        original.validate()?;
        if changes.len() != 3 || !(3..=4).contains(&guards.len()) {
            return Err(Error::InvalidInput);
        }
        for change in changes {
            change.validate()?;
        }
        for guard in guards {
            validate_id(&guard.key)?;
        }
        if original.provenance != RequestProvenance::Live
            || original.publication_digest.is_some()
            || (
                native.request_id(),
                native.project_id(),
                native.conversation_id(),
                native.turn_id(),
            ) != (
                original.identity.request_id,
                original.identity.project_id,
                original.identity.conversation_id,
                original.identity.turn_id,
            )
        {
            return Err(Error::InvalidInput);
        }
        let mut connection = self.lock()?;
        let before = crate::namespace_initialization::stamp(&connection)?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.validate_archive_intent_in(&tx, native)?;
        request_claims::active_lifecycle(&tx, lifecycle)?;
        if self.archive_scope_blocked_in(
            &tx,
            original.identity.project_id,
            original.identity.conversation_id,
        )? || !matches!(request_claims::inspect_request_claim_in(&tx, &self.key, original.identity.project_id, original.identity.request_id)?, RequestClaimInspection::UnusedAtRoot { epoch, .. } if epoch == native.epoch())
        {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        let mut source = Vec::new();
        for guard in guards {
            let current = bound_head_in(
                &tx,
                &self.key,
                &guard.key,
                &InventoryOwnership::project(original.identity.project_id.to_string()),
            )?;
            if current.as_ref().map_or(0, |p| p.result.revision) != guard.expected_revision {
                return Err(Error::IntegrityFailed);
            }
            source.push(Source {
                key: guard.key.clone(),
                revision: guard.expected_revision,
                command: current.as_ref().map(|p| p.command_id.clone()),
                projection: current.map(|p| p.projection),
            });
        }
        let mut all_guards = guards.to_vec();
        all_guards.push(lifecycle.clone());
        let record = Record {
            format: 1,
            identity: original.identity.clone(),
            epoch: native.epoch(),
            core_instance,
            core_generation,
            source,
            changes: changes.to_vec(),
            guards: all_guards,
        };
        validate(&record)?;
        let name = key(record.identity.project_id, record.identity.request_id);
        let original = command(record.identity.project_id, record.identity.request_id);
        let published = if let Some((prior, _)) = read_in(&tx, &self.key, &name, &original)? {
            if prior != record {
                return Err(Error::IdempotencyConflict);
            }
            false
        } else {
            let value = serde_json::to_value(&record)?;
            let events = [event(&record, &value)];
            let inventory = inventory(&record)?;
            let commit = prepared(&record, &name, &original, &value, &events, &inventory)?;
            if commit.apply(&tx, &self.key, &mut |_| Ok(()))?.duplicate {
                return Err(Error::IntegrityFailed);
            }
            true
        };
        if read_in(&tx, &self.key, &name, &original)?.is_none() {
            return Err(Error::IntegrityFailed);
        }
        tx.commit()?;
        if published {
            self.advance_namespace_cache_after_native_commit(&connection, before, &original);
        }
        Ok(())
    }
}
/// Caller has already authenticated the complete first publication binding and
/// child original inventory. Later heads/body availability never replace it.
pub(super) fn matches_publication(
    record: &Record,
    original: &ProtectedRequestRecord,
    binding: &PublicationBinding,
) -> Result<bool> {
    validate(record)?;
    if record.identity != original.identity
        || original.provenance != RequestProvenance::Live
        || original.publication_digest.as_ref() != Some(&binding_digest(binding)?)
        || binding.publication_id != record.identity.request_id
        || binding.originating_request_id != Some(record.identity.request_id)
        || binding.project_id != record.identity.project_id
        || binding.records.len() < record.changes.len()
    {
        return Ok(false);
    }
    for (ordinal, change) in record.changes.iter().enumerate() {
        let actual = &binding.records[ordinal];
        if actual.key != change.key()
            || actual.expected_revision != change.expected_revision()
            || actual.projection != change.value()?
            || actual.attribution != change.attribution()
            || actual.command_id
                != format!("ordinary-record:{}:{ordinal}", record.identity.request_id)
        {
            return Ok(false);
        }
    }
    let extras: BTreeSet<_> = binding.records[record.changes.len()..]
        .iter()
        .map(|r| r.key.as_str())
        .collect();
    let header = record
        .changes
        .iter()
        .find_map(|change| match change {
            ArchiveRecordChange::Conversation { record, .. } => Some(record),
            _ => None,
        })
        .ok_or(Error::IntegrityFailed)?;
    let source = record
        .source
        .iter()
        .find(|source| source.key == header.key())
        .ok_or(Error::IntegrityFailed)?;
    let previous: Option<IndexedConversationRecord> = source
        .projection
        .clone()
        .map(serde_json::from_value)
        .transpose()?;
    // Match the actual index producer: an existing header may append a new
    // ordinal without changing any catalog field. Such a publication has no
    // catalog child; current mutable catalog presence is not consulted.
    let catalog_changed = previous
        .as_ref()
        .is_none_or(|old| old.catalog != header.catalog);
    let catalog = index::catalog_key(record.identity.project_id);
    let active = index::active_key(record.identity.project_id);
    let mut expected = BTreeSet::from([active.as_str()]);
    if catalog_changed {
        expected.insert(catalog.as_str());
    }
    if extras != expected || binding.records.len() != record.changes.len() + expected.len() {
        return Ok(false);
    }
    Ok(true)
}
