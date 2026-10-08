//! A process-local, bounded source cache used only during frozen migration.
//! Mutable legacy bytes are rechecked at source completion; neither this cache
//! nor its item views survive restart as authority or serve live history reads.
use super::*;
use std::collections::BTreeMap;
const MAX_LOCATORS: usize = MAX_LEGACY_JOURNAL_SOURCE_BYTES as usize / 32 + 1;
const MAX_INDEX_BYTES: usize = 64 * 1024 * 1024;
pub struct ArchiveMigrationSourceOwner {
    manifest_digest: String,
    proof: ArchiveSourceProof,
    value: Value,
    locators: Vec<ArchiveMigrationItemLocator>,
    turn_owners: BTreeMap<Uuid, Option<Uuid>>,
    index_digest: String,
    seal: Vec<u8>,
}
impl ArchiveMigrationSourceOwner {
    pub fn source(&self) -> &ArchiveSourceReceipt {
        self.proof.receipt()
    }
    pub fn total_items(&self) -> u64 {
        self.locators.len() as u64
    }
    fn mac(&self, key: &[u8; 32]) -> Result<Hmac<Sha256>> {
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
        mac.update(b"CodeSwitchOS/ordinary-archive/source-owner/v1\0");
        mac.update(&serde_json::to_vec(&(
            &self.manifest_digest,
            self.source(),
            self.total_items(),
            &self.index_digest,
        ))?);
        Ok(mac)
    }
    pub(super) fn item(
        &self,
        c: &Connection,
        key: &[u8; 32],
        ordinal: u64,
    ) -> Result<ArchiveMigrationItem> {
        self.mac(key)?
            .verify_slice(&self.seal)
            .map_err(|_| Error::IntegrityFailed)?;
        validate_metadata(c, key, &self.manifest_digest, self.source())?;
        let locator = self
            .locators
            .get(usize::try_from(ordinal).map_err(|_| Error::InvalidInput)?)
            .ok_or(Error::InvalidInput)?
            .clone();
        let selected = items::select_at(
            &self.value,
            &self.manifest_digest,
            locator,
            self.total_items(),
            Some(&self.turn_owners),
        )?;
        items::ArchiveMigrationItem::from_cached_source(
            key,
            self.manifest_digest.clone(),
            self.source().clone(),
            ordinal,
            selected,
        )
    }
}
fn uuid(value: &Value, key: &str) -> Result<Uuid> {
    let text = value
        .get(key)
        .and_then(Value::as_str)
        .ok_or(Error::IntegrityFailed)?;
    let id = Uuid::parse_str(text).map_err(|_| Error::IntegrityFailed)?;
    if id.is_nil() || id.to_string() != text {
        return Err(Error::IntegrityFailed);
    }
    Ok(id)
}
/// Bounded item order and source-local parent ownership derived together from
/// the same original journal. Ambiguous turn IDs deliberately retain None.
pub(super) struct SourceItemIndex {
    pub(super) locators: Vec<ArchiveMigrationItemLocator>,
    pub(super) turn_owners: BTreeMap<Uuid, Option<Uuid>>,
}
pub(super) fn index(value: &Value) -> Result<SourceItemIndex> {
    let object = value.as_object().ok_or(Error::IntegrityFailed)?;
    if object.keys().any(|key| {
        !matches!(
            key.as_str(),
            "conversations" | "handoffs" | "sourceSettlements" | "failoverPolicies" | "proposals"
        )
    }) {
        return Err(Error::IntegrityFailed);
    }
    let mut locators = vec![];
    let mut turns = BTreeMap::new();
    let mut add = |locator| -> Result<()> {
        if locators.len() >= MAX_LOCATORS {
            return Err(Error::InvalidInput);
        }
        locators.push(locator);
        Ok(())
    };
    for (i, conversation) in object
        .get("conversations")
        .and_then(Value::as_array)
        .ok_or(Error::IntegrityFailed)?
        .iter()
        .enumerate()
    {
        let project = uuid(conversation, "projectId")?;
        uuid(conversation, "id")?;
        add(ArchiveMigrationItemLocator::ConversationHeader {
            conversation_index: i as u64,
        })?;
        for (j, turn) in conversation
            .get("turns")
            .and_then(Value::as_array)
            .ok_or(Error::IntegrityFailed)?
            .iter()
            .enumerate()
        {
            let id = uuid(turn, "id")?;
            uuid(turn, "commandId")?;
            turns
                .entry(id)
                .and_modify(|owner| *owner = None)
                .or_insert(Some(project));
            add(ArchiveMigrationItemLocator::Turn {
                conversation_index: i as u64,
                turn_index: j as u64,
            })?;
        }
        add(ArchiveMigrationItemLocator::ActiveTurn {
            conversation_index: i as u64,
        })?;
    }
    for (field, kind) in [
        ("handoffs", ArchiveDomainKind::Handoff),
        ("sourceSettlements", ArchiveDomainKind::SourceSettlement),
        ("failoverPolicies", ArchiveDomainKind::FailoverPolicy),
        ("proposals", ArchiveDomainKind::ParallelProposal),
    ] {
        if let Some(map) = object.get(field) {
            let mut keys = map
                .as_object()
                .ok_or(Error::IntegrityFailed)?
                .keys()
                .collect::<Vec<_>>();
            keys.sort_unstable();
            for key in keys {
                // Valid keys are bounded before indexing; unproven ownership
                // remains None instead of being supplied by a child record.
                if kind == ArchiveDomainKind::ParallelProposal {
                    records::legacy_proposal_parent(key).map_err(|_| Error::IntegrityFailed)?;
                } else {
                    let id = Uuid::parse_str(key).map_err(|_| Error::IntegrityFailed)?;
                    if id.is_nil() || id.to_string() != *key {
                        return Err(Error::IntegrityFailed);
                    }
                }
                add(ArchiveMigrationItemLocator::Domain {
                    domain: kind,
                    map_key: key.clone(),
                })?;
            }
        }
    }
    if locators.is_empty() {
        locators.push(ArchiveMigrationItemLocator::EmptySource);
    }
    Ok(SourceItemIndex {
        locators,
        turn_owners: turns,
    })
}
fn verify_head_metadata(
    c: &Connection,
    source: Option<&ArchiveSourceReceipt>,
    namespace: SourceNamespace,
) -> Result<()> {
    let latest = latest_source(c, namespace)?;
    let Some(source) = source else {
        return if latest.is_none() {
            Ok(())
        } else {
            Err(Error::IntegrityFailed)
        };
    };
    if latest != Some((source.command_id.clone(), source.revision)) || source.namespace != namespace
    {
        return Err(Error::IntegrityFailed);
    }
    sources::receipt_metadata_in(c, source)?;
    let bytes: u64 = c.query_row(
        "SELECT length(CAST(value_json AS BLOB)) FROM projections WHERE projection_key=?1",
        [namespace.key()],
        |r| r.get(0),
    )?;
    if bytes != source.serialized_bytes {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
pub(super) fn guarded_metadata_freeze(
    c: &Connection,
    key: &[u8; 32],
) -> Result<ArchiveMigrationFreeze> {
    let freeze = metadata_freeze(c, key)?;
    match publication::activation(c) {
        Err(Error::RequestClaimArchiveUnavailable) => {}
        Err(error) => return Err(error),
        Ok(_) => return Err(Error::InvalidInput),
    }
    Ok(freeze)
}
pub(super) fn metadata_freeze(c: &Connection, key: &[u8; 32]) -> Result<ArchiveMigrationFreeze> {
    let freeze = super::read(c, key)?.ok_or(Error::RequestClaimArchiveUnavailable)?;
    verify_head_metadata(
        c,
        freeze.journal_original.as_ref(),
        SourceNamespace::Journal,
    )?;
    verify_head_metadata(
        c,
        freeze.outbox_original.as_ref(),
        SourceNamespace::OutboxStages,
    )?;
    Ok(freeze)
}
fn validate_metadata(
    c: &Connection,
    key: &[u8; 32],
    manifest: &str,
    source: &ArchiveSourceReceipt,
) -> Result<()> {
    let freeze = guarded_metadata_freeze(c, key)?;
    if freeze.manifest.digest()? != manifest {
        return Err(Error::IntegrityFailed);
    }
    let (_, progress) = identities::read_checkpoint(c, key, &freeze)?;
    if !progress.identity_scan_complete {
        return Err(Error::RequestClaimArchiveUnavailable);
    }
    let observed = observations::read(c, key, &freeze, SourceNamespace::Journal, source.revision)?
        .ok_or(Error::IntegrityFailed)?;
    if &observed != source {
        return Err(Error::IntegrityFailed);
    }
    sources::receipt_metadata_in(c, source)
}
pub(super) fn validate_cached_item_metadata(
    c: &Connection,
    key: &[u8; 32],
    item: &ArchiveMigrationItem,
) -> Result<()> {
    validate_metadata(c, key, item.manifest_digest(), item.source())
}
pub(super) fn validate_source_completion(
    c: &Connection,
    key: &[u8; 32],
    item: &ArchiveMigrationItem,
) -> Result<()> {
    validate_cached_item_metadata(c, key, item)?;
    let proof = sources::capture_in(
        c,
        key,
        SourceNamespace::Journal,
        &item.source().command_id,
        item.source().revision,
    )?;
    if proof.receipt() != item.source() {
        return Err(Error::IntegrityFailed);
    }
    let freeze = guarded_metadata_freeze(c, key)?;
    if item.source().revision == freeze.manifest.journal.through_revision {
        verify_head(
            c,
            freeze.journal_original.as_ref(),
            SourceNamespace::Journal,
        )?;
        verify_head(
            c,
            freeze.outbox_original.as_ref(),
            SourceNamespace::OutboxStages,
        )?;
    }
    Ok(())
}
impl Store {
    /// Holds at most one original source (16 MiB) and a bounded locator index in
    /// process memory. This is migration-only, never a live history projection.
    pub fn open_archive_migration_source_owner(
        &self,
        dispatch: &DispatchGuard<'_>,
        journal_revision: u64,
    ) -> Result<ArchiveMigrationSourceOwner> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let freeze = guarded_metadata_freeze(&tx, &self.key)?;
        let (_, progress) = identities::read_checkpoint(&tx, &self.key, &freeze)?;
        if !progress.identity_scan_complete {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        let source = observations::read(
            &tx,
            &self.key,
            &freeze,
            SourceNamespace::Journal,
            journal_revision,
        )?
        .ok_or(Error::RequestClaimArchiveUnavailable)?;
        let proof = sources::capture_in(
            &tx,
            &self.key,
            SourceNamespace::Journal,
            &source.command_id,
            journal_revision,
        )?;
        if proof.receipt() != &source {
            return Err(Error::IntegrityFailed);
        }
        let value = sources::json_in(&tx, &self.key, &proof)?;
        let SourceItemIndex {
            locators,
            turn_owners,
        } = index(&value)?;
        let bytes = serde_json::to_vec(&(&locators, &turn_owners))?;
        if bytes.len() > MAX_INDEX_BYTES {
            return Err(Error::InvalidInput);
        }
        let mut owner = ArchiveMigrationSourceOwner {
            manifest_digest: freeze.manifest.digest()?,
            proof,
            value,
            locators,
            turn_owners,
            index_digest: hex::encode(Sha256::digest(bytes)),
            seal: vec![],
        };
        owner.seal = owner.mac(&self.key)?.finalize().into_bytes().to_vec();
        tx.commit()?;
        Ok(owner)
    }
    pub fn open_archive_migration_item_from_source(
        &self,
        dispatch: &DispatchGuard<'_>,
        owner: &ArchiveMigrationSourceOwner,
        item_ordinal: u64,
    ) -> Result<ArchiveMigrationItem> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let item = owner.item(&tx, &self.key, item_ordinal)?;
        tx.commit()?;
        Ok(item)
    }
}

#[cfg(test)]
#[path = "ordinary_archive_migration_source_owner_tests.rs"]
mod tests;
