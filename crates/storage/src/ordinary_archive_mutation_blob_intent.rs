//! Expected references for the two existing native update producers. This
//! private project content cannot create a domain, request or execution owner.
use super::*;
const PREFIX: &str = "ordinary.archive.v1.mutation-blob-intent.";
const COMMAND: &str = "ordinary-archive-mutation-blob-intent:v1:";
pub(super) const EVENT: &str = "ordinaryArchiveMutationBlobIntentV1";
#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Source {
    key: String,
    revision: u64,
    command: String,
    projection: Value,
}
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
enum Kind {
    Content,
    ExistingRequestDomain,
}
#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::ordinary_archive) struct Record {
    format: u32,
    pub(in crate::ordinary_archive) publication: Uuid,
    pub(in crate::ordinary_archive) original: ProtectedRequestRecord,
    pub(in crate::ordinary_archive) epoch: Uuid,
    core_instance: Uuid,
    core_generation: u64,
    kind: Kind,
    source: Vec<Source>,
    changes: Vec<ArchiveRecordChange>,
    guards: Vec<ProjectionGuard>,
    input_digest: String,
}
pub(super) fn key(project: Uuid, publication: Uuid) -> String {
    format!("{PREFIX}{project}.{publication}")
}
fn command(project: Uuid, publication: Uuid) -> String {
    format!("{COMMAND}{project}:{publication}")
}
pub(in crate::ordinary_archive) fn family(name: &str) -> bool {
    name.starts_with(PREFIX)
}
fn classify(original: &ProtectedRequestRecord, changes: &[ArchiveRecordChange]) -> Result<Kind> {
    original.validate()?;
    if matches!(original.provenance, RequestProvenance::RetainedInput { .. })
        || changes.is_empty()
        || changes.len() > 3
    {
        return Err(Error::InvalidInput);
    }
    if let [ArchiveRecordChange::Domain {
        expected_revision,
        record,
    }] = changes
    {
        if original.provenance != RequestProvenance::Live
            || original.publication_digest.is_none()
            || *expected_revision == 0
            || record.legacy_source.is_some()
            || record.project_id != original.identity.project_id
            || !matches!(
                record.kind,
                ArchiveDomainKind::SourceSettlement | ArchiveDomainKind::ParallelProposal
            )
            || (record.kind == ArchiveDomainKind::SourceSettlement
                && record.id != original.identity.turn_id)
        {
            return Err(Error::InvalidInput);
        }
        record.validate()?;
        return Ok(Kind::ExistingRequestDomain);
    }
    let mut kinds = BTreeSet::new();
    for change in changes {
        change.validate()?;
        if change.expected_revision() == 0 || change.project_id() != original.identity.project_id {
            return Err(Error::InvalidInput);
        }
        let kind = match change {
            ArchiveRecordChange::Conversation { record, .. }
                if record.conversation_id == original.identity.conversation_id =>
            {
                0
            }
            ArchiveRecordChange::Turn { record, .. } if record.identity == original.identity => 1,
            ArchiveRecordChange::ActiveTurn { record, .. }
                if record.conversation_id == original.identity.conversation_id
                    && record
                        .identity
                        .as_ref()
                        .is_none_or(|id| id == &original.identity) =>
            {
                2
            }
            _ => return Err(Error::InvalidInput),
        };
        if !kinds.insert(kind) {
            return Err(Error::InvalidInput);
        }
    }
    if !kinds.contains(&0) {
        return Err(Error::InvalidInput);
    }
    Ok(Kind::Content)
}
fn event(record: &Record, value: &Value) -> NewEvent {
    NewEvent::new(
        record.original.identity.project_id.to_string(),
        EVENT,
        value.clone(),
    )
}
fn inventory(record: &Record) -> Result<CommitInventory> {
    let mut refs = BTreeMap::new();
    for change in &record.changes {
        if let Some(body) = change.body() {
            if refs
                .insert(body.hash.clone(), body.clone())
                .is_some_and(|prior| prior != *body)
            {
                return Err(Error::IntegrityFailed);
            }
        }
    }
    let resources: Vec<_> = refs.values().map(InventoryResource::blob).collect();
    let mut inventory =
        CommitInventory::project(&record.original.identity.project_id.to_string(), 1);
    inventory.primary.resources = resources.clone();
    inventory.command.resources = resources.clone();
    inventory.events[0].resources = resources;
    Ok(inventory)
}
fn validate(record: &Record) -> Result<()> {
    if record.format != 1
        || record.publication.is_nil()
        || record.epoch.is_nil()
        || record.core_instance.is_nil()
        || record.core_generation == 0
        || classify(&record.original, &record.changes)? != record.kind
        || record.source.len()
            != match record.kind {
                Kind::Content => 3,
                Kind::ExistingRequestDomain => 2,
            }
        || record.guards.len() != record.source.len() + 1
        || serde_json::to_vec(record)?.len() > METADATA_BYTES
    {
        return Err(Error::InvalidInput);
    }
    let id = &record.original.identity;
    let mut expected: BTreeSet<String> = record
        .changes
        .iter()
        .map(ArchiveRecordChange::key)
        .collect();
    expected.insert(id.turn_key());
    if record.kind == Kind::Content {
        expected.insert(conversation_key(id.project_id, id.conversation_id));
        expected.insert(
            ActiveTurnRecord {
                format: INDEXED_RECORD_FORMAT,
                project_id: id.project_id,
                conversation_id: id.conversation_id,
                identity: None,
            }
            .key(),
        );
    }
    let mut keys = BTreeSet::new();
    for (source, guard) in record.source.iter().zip(&record.guards) {
        validate_id(&source.key)?;
        validate_id(&source.command)?;
        if source.revision == 0
            || source.key != guard.key
            || source.revision != guard.expected_revision
            || !keys.insert(source.key.clone())
        {
            return Err(Error::IntegrityFailed);
        }
    }
    if keys != expected {
        return Err(Error::IntegrityFailed);
    }
    for change in &record.changes {
        let source = record
            .source
            .iter()
            .find(|s| s.key == change.key())
            .ok_or(Error::IntegrityFailed)?;
        if source.revision != change.expected_revision() {
            return Err(Error::IntegrityFailed);
        }
    }
    let lifecycle = record.guards.last().ok_or(Error::IntegrityFailed)?;
    if lifecycle.key != format!("project.lifecycle.v1.{}", id.project_id)
        || keys.contains(&lifecycle.key)
        || inputs_digest(
            id.project_id,
            record.publication,
            id.request_id,
            &record.changes,
            &record.guards[..record.source.len()],
        )? != record.input_digest
    {
        return Err(Error::IntegrityFailed);
    }
    let bytes = record
        .changes
        .iter()
        .filter_map(ArchiveRecordChange::body)
        .try_fold(0u64, |n, b| {
            n.checked_add(b.size).ok_or(Error::InvalidInput)
        })?;
    if bytes > MAX_COMMIT_BYTES as u64 {
        return Err(Error::InvalidInput);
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
            let project = record.original.identity.project_id;
            if name != key(project, record.publication)
                || original != command(project, record.publication)
                || first.ownership != InventoryOwnership::project(project.to_string())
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
    /// Exact native retained recipe only. Expected ownership cannot supply a
    /// new mutation owner, first-domain scope, request claim or Fresh.
    #[allow(clippy::too_many_arguments)]
    pub fn retain_archive_mutation_blob_intent(
        &self,
        dispatch: &DispatchGuard<'_>,
        publication: Uuid,
        original: &ProtectedRequestRecord,
        epoch: Uuid,
        core_instance: Uuid,
        core_generation: u64,
        changes: &[ArchiveRecordChange],
        guards: &[ProjectionGuard],
        lifecycle: &ProjectionGuard,
    ) -> Result<()> {
        self.validate_dispatch_guard(dispatch)?;
        let kind = classify(original, changes)?;
        if guards.len()
            != match kind {
                Kind::Content => 3,
                Kind::ExistingRequestDomain => 2,
            }
        {
            return Err(Error::InvalidInput);
        }
        let id = &original.identity;
        let digest = inputs_digest(id.project_id, publication, id.request_id, changes, guards)?;
        let mut c = self.lock()?;
        let before = crate::namespace_initialization::stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if activation(&tx)?.epoch != epoch
            || metadata_in(&tx, &self.key, id.project_id, id.request_id)?.as_ref() != Some(original)
        {
            return Err(Error::IntegrityFailed);
        }
        validate_update_origin(&tx, &self.key, original)?;
        domain_origins::validate_update_format_in(&tx, &self.key, original, changes)?;
        request_claims::active_lifecycle(&tx, lifecycle)?;
        if self.archive_scope_blocked_in(&tx, id.project_id, id.conversation_id)?
            || update_receipt_in(&tx, publication, id.request_id, id.project_id, &digest)?.is_some()
        {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        let mut source = Vec::new();
        for guard in guards {
            let current = bound_head_in(
                &tx,
                &self.key,
                &guard.key,
                &InventoryOwnership::project(id.project_id.to_string()),
            )?
            .ok_or(Error::IntegrityFailed)?;
            if current.result.revision != guard.expected_revision {
                return Err(Error::IntegrityFailed);
            }
            source.push(Source {
                key: guard.key.clone(),
                revision: guard.expected_revision,
                command: current.command_id,
                projection: current.projection,
            });
        }
        validate_update_changes(&tx, &self.key, original, changes)?;
        index::validate_transitions(&tx, &self.key, changes)?;
        let batch = Batch::new(
            &tx,
            &self.key,
            id.project_id,
            publication,
            Some(id.request_id),
            changes,
        )?;
        batch.validate_heads(&tx, &self.key)?;
        let mut all = guards.to_vec();
        all.push(lifecycle.clone());
        let record = Record {
            format: 1,
            publication,
            original: original.clone(),
            epoch,
            core_instance,
            core_generation,
            kind,
            source,
            changes: changes.to_vec(),
            guards: all,
            input_digest: digest,
        };
        validate(&record)?;
        let name = key(id.project_id, publication);
        let original_command = command(id.project_id, publication);
        let published = if let Some((prior, _)) = read_in(&tx, &self.key, &name, &original_command)?
        {
            if prior != record {
                return Err(Error::IdempotencyConflict);
            }
            false
        } else {
            let value = serde_json::to_value(&record)?;
            let events = [event(&record, &value)];
            let inventory = inventory(&record)?;
            let commit = prepared(
                &record,
                &name,
                &original_command,
                &value,
                &events,
                &inventory,
            )?;
            if commit.apply(&tx, &self.key, &mut |_| Ok(()))?.duplicate {
                return Err(Error::IntegrityFailed);
            }
            true
        };
        if read_in(&tx, &self.key, &name, &original_command)?.is_none() {
            return Err(Error::IntegrityFailed);
        }
        tx.commit()?;
        if published {
            self.advance_namespace_cache_after_native_commit(&c, before, &original_command);
        }
        Ok(())
    }
}
/// Whole first update binding is independently authenticated by census before
/// its immutable recipe is compared. Never consult a replacement current head.
pub(super) fn matches_publication(
    record: &Record,
    original: &ProtectedRequestRecord,
    update: &UpdateRecord,
    binding: &PublicationBinding,
) -> Result<bool> {
    validate(record)?;
    let id = &record.original.identity;
    if &record.original != original
        || update.native_settlement.is_some()
        || update.publication_id != record.publication
        || update.originating_request_id != id.request_id
        || update.project_id != id.project_id
        || update.inputs_digest != record.input_digest
        || update.binding_digest != binding_digest(binding)?
        || binding.publication_id != record.publication
        || binding.project_id != id.project_id
        || binding.originating_request_id != Some(id.request_id)
        || binding.records.len() < record.changes.len()
    {
        return Ok(false);
    }
    for (ordinal, change) in record.changes.iter().enumerate() {
        let child = &binding.records[ordinal];
        if child.key != change.key()
            || child.expected_revision != change.expected_revision()
            || child.projection != change.value()?
            || child.attribution != change.attribution()
            || child.command_id != format!("ordinary-record:{}:{ordinal}", record.publication)
        {
            return Ok(false);
        }
    }
    let mut expected = BTreeSet::new();
    let catalog = index::catalog_key(id.project_id);
    if let Some(header) = record.changes.iter().find_map(|change| match change {
        ArchiveRecordChange::Conversation { record, .. } => Some(record),
        _ => None,
    }) {
        let source = record
            .source
            .iter()
            .find(|s| s.key == header.key())
            .ok_or(Error::IntegrityFailed)?;
        let old: IndexedConversationRecord = serde_json::from_value(source.projection.clone())?;
        if old.catalog != header.catalog {
            expected.insert(catalog.as_str());
        }
    }
    let extras: BTreeSet<_> = binding.records[record.changes.len()..]
        .iter()
        .map(|r| r.key.as_str())
        .collect();
    Ok(extras == expected && binding.records.len() == record.changes.len() + expected.len())
}
