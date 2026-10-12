//! Resumable historical content copy. Every item, including a quarantine or
//! empty marker, advances immutable root authority with its bounded receipts.
//! Completion here never initializes activation or creates Fresh authority.
use super::*;
use publication::historical::HistoricalBatch;
#[path = "ordinary_archive_migration_validation.rs"]
mod validation;
pub use validation::*;
#[path = "ordinary_archive_migration_coverage.rs"]
mod coverage;
pub use coverage::*;
#[path = "ordinary_archive_blockers.rs"]
mod blockers;
pub(in crate::ordinary_archive) use blockers::migration_root_state;
pub(crate) use blockers::verify_activation_format;
pub use blockers::*;
#[path = "ordinary_archive_fresh_controls.rs"]
mod fresh_controls;
pub(super) use fresh_controls::{publish_fresh_empty, verify_fresh_empty};
pub(in crate::ordinary_archive) const KEY: &str = "ordinary.archive.v1.migration-bodies";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveBodyMigrationProgress {
    pub manifest_digest: String,
    pub journal_after_revision: u64,
    pub next_item: u64,
    pub visited_items: u64,
    pub copied_records: u64,
    pub quarantined_items: u64,
    /// All source items were visited. Quarantines still need authenticated scope
    /// accounting and native resolution/enforcement before any activation.
    pub source_item_scan_complete: bool,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ArchiveBodyQuarantine {
    NativeValidationRequired,
    OwnerEvidenceRequired,
    ParentRunEvidenceRequired,
    OwnershipUnknown,
    BodyTooLarge,
    LifecycleUnavailable,
}
/// Native mapping output only. Active ownership and proposal-parent fallback
/// deliberately have no publication constructor until native proof is wired.
#[derive(Debug, Serialize)]
#[serde(tag = "recordKind", content = "record", rename_all = "camelCase")]
pub enum ArchiveMappedBodyItem {
    Conversation(Box<IndexedConversationRecord>),
    Turn(Box<IndexedTurnRecord>),
    Domain(Box<ArchiveDomainRecord>),
    Quarantine(ArchiveBodyQuarantine),
    EmptySource,
}
/// One in-memory next-item capability, bound to this exact copy cursor. It is
/// historical only, cannot be cloned/deserialized, and confers no execution.
pub struct ArchiveNextBodyItem {
    item: ArchiveMigrationItem,
    revision: u64,
    publication: Uuid,
    seal: Vec<u8>,
}
impl ArchiveNextBodyItem {
    pub fn item(&self) -> &ArchiveMigrationItem {
        &self.item
    }
    pub fn publication_id(&self) -> Uuid {
        self.publication
    }
    fn mac(&self, key: &[u8; 32]) -> Result<Hmac<Sha256>> {
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
        mac.update(b"CodeSwitchOS/ordinary-archive/next-body-item/v1\0");
        mac.update(&serde_json::to_vec(&(
            self.revision,
            self.publication,
            item_digest(&self.item)?,
        ))?);
        Ok(mac)
    }
}
#[derive(Debug)]
pub struct ArchiveBodyMigrationReceipt {
    pub publication: ArchivePublicationReceipt,
    pub progress: ArchiveBodyMigrationProgress,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BodyCheckpoint {
    format: u32,
    publication_id: Uuid,
    root_revision: u64,
    progress: ArchiveBodyMigrationProgress,
    source: Option<ArchiveSourceReceipt>,
    item_ordinal: u64,
    item_digest: String,
    mapping_digest: String,
    project_id: Option<Uuid>,
    originating_request_id: Option<Uuid>,
    binding_digest: Option<String>,
    quarantine: Option<ArchiveBodyQuarantine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    validation: Option<ArchiveSourceValidationProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    accounting: Option<blockers::Accounting>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resolution: Option<blockers::ResolutionRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    activation: Option<ArchiveActivationAnchor>,
    mac: String,
}
fn checkpoint_mac(key: &[u8; 32], record: &BodyCheckpoint) -> Result<Hmac<Sha256>> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
    mac.update(b"CodeSwitchOS/ordinary-archive/body-checkpoint/v1\0");
    mac.update(&serde_json::to_vec(&(
        record.format,
        record.publication_id,
        record.root_revision,
        &record.progress,
        &record.source,
        record.item_ordinal,
        &record.item_digest,
        &record.mapping_digest,
        record.project_id,
        record.originating_request_id,
        &record.binding_digest,
        record.quarantine,
    ))?);
    if let Some(validation) = &record.validation {
        mac.update(b"\0source-validation/v1\0");
        mac.update(&serde_json::to_vec(validation)?);
    }
    if let Some(accounting) = &record.accounting {
        mac.update(b"\0blocker-accounting/v1\0");
        mac.update(&serde_json::to_vec(accounting)?);
    }
    if let Some(resolution) = &record.resolution {
        mac.update(b"\0ownership-resolution/v1\0");
        mac.update(&serde_json::to_vec(resolution)?);
    }
    if let Some(activation) = &record.activation {
        mac.update(b"\0archive-activation/v1\0");
        mac.update(&serde_json::to_vec(activation)?);
    }
    Ok(mac)
}
fn item_digest(item: &ArchiveMigrationItem) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(&(
        "ordinary-archive-exact-body-item/v1",
        item.manifest_digest(),
        item.source(),
        item.ordinal(),
        item.locator(),
        item.kind(),
        item.total_items(),
        item.canonical_body()
            .map(|b| hex::encode(Sha256::digest(b))),
    ))?)))
}
fn mapping_digest(mapped: &ArchiveMappedBodyItem) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(&(
        "ordinary-archive-mapped-body-item/v1",
        mapped,
    ))?)))
}
fn authenticated_record(
    key: &[u8; 32],
    proof: &AuthenticatedCommandProjection,
) -> Result<BodyCheckpoint> {
    if proof.ownership != application().ownership {
        return Err(Error::IntegrityFailed);
    }
    let record: BodyCheckpoint = serde_json::from_value(proof.projection.clone())?;
    if record.format != INDEXED_RECORD_FORMAT
        || record.publication_id.is_nil()
        || record.root_revision == 0
        || !hash(&record.mac)
        || !hash(&record.item_digest)
        || !hash(&record.mapping_digest)
        || !hash(&record.progress.manifest_digest)
        || record.binding_digest.as_ref().is_some_and(|v| !hash(v))
        || record.project_id.is_some_and(|v| v.is_nil())
        || record.originating_request_id.is_some_and(|v| v.is_nil())
        || (record.binding_digest.is_some()
            && (record.project_id.is_none() || record.quarantine.is_some()))
    {
        return Err(Error::IntegrityFailed);
    }
    if let Some(activation) = &record.activation {
        activation.validate_checkpoint(&record)?;
    }
    if let Some(resolution) = &record.resolution {
        resolution.validate(&record)?;
    } else {
        match (&record.source, &record.validation) {
            (Some(source), None)
                if source.namespace == SourceNamespace::Journal
                    && source.revision > 0
                    && source.authority == ArchiveSourceAuthority::ObservedLegacyReceipt => {}
            (Some(source), Some(_))
                if source.revision > 0
                    && record.project_id.is_none()
                    && record.originating_request_id.is_none()
                    && record.binding_digest.is_none()
                    && record.quarantine.is_none()
                    && source.authority
                        == match source.namespace {
                            SourceNamespace::Journal => {
                                ArchiveSourceAuthority::ObservedLegacyReceipt
                            }
                            SourceNamespace::OutboxStages => {
                                ArchiveSourceAuthority::InventoriedOriginal
                            }
                        } => {}
            (None, Some(validation))
                if validation.validated_sources == 0
                    && validation.sources_complete
                    && record.project_id.is_none()
                    && record.originating_request_id.is_none()
                    && record.binding_digest.is_none()
                    && record.quarantine.is_none() => {}
            _ => return Err(Error::IntegrityFailed),
        }
    }
    if let Some(accounting) = &record.accounting {
        accounting.validate(&record)?;
    }
    checkpoint_mac(key, &record)?
        .verify_slice(&hex::decode(&record.mac).map_err(|_| Error::IntegrityFailed)?)
        .map_err(|_| Error::IntegrityFailed)?;
    Ok(record)
}
fn original(
    c: &Connection,
    key: &[u8; 32],
    publication: Uuid,
) -> Result<Option<(AuthenticatedCommandProjection, BodyCheckpoint)>> {
    let command = publication.to_string();
    let Some(proof) = inventory::authenticated_command_projection_in(c, KEY, &command)? else {
        return Ok(None);
    };
    if !inventory::metadata_only_attribution_in(c, InventoryRecordKind::Command, &command)? {
        return Err(Error::IntegrityFailed);
    }
    let record = authenticated_record(key, &proof)?;
    if record.publication_id != publication {
        return Err(Error::IntegrityFailed);
    }
    Ok(Some((proof, record)))
}
/// Strict original parent branch used by every historical child read. The full
/// binding event remains project content; this parent retains only hashes/IDs.
pub(in crate::ordinary_archive) fn original_binding(
    c: &Connection,
    key: &[u8; 32],
    publication: Uuid,
    project: Uuid,
) -> Result<Option<(AuthenticatedCommandProjection, Option<Uuid>, String)>> {
    let Some((proof, record)) = original(c, key, publication)? else {
        return Ok(None);
    };
    if record.project_id != Some(project) {
        return Err(Error::IntegrityFailed);
    }
    Ok(Some((
        proof,
        record.originating_request_id,
        record.binding_digest.ok_or(Error::IntegrityFailed)?,
    )))
}
fn current(
    c: &Connection,
    key: &[u8; 32],
    freeze: &ArchiveMigrationFreeze,
) -> Result<(
    u64,
    ArchiveBodyMigrationProgress,
    u64,
    ArchiveIdentityMigrationProgress,
)> {
    let (identity_revision, identity, anchor) = identities::body_anchor(c, key, freeze)?;
    if !identity.identity_scan_complete {
        return Err(Error::RequestClaimArchiveUnavailable);
    }
    let proof = inventory::authenticated_latest_projection_in(c, KEY)?;
    let Some(proof) = proof else {
        if anchor.is_some() {
            return Err(Error::IntegrityFailed);
        }
        return Ok((
            0,
            ArchiveBodyMigrationProgress {
                manifest_digest: freeze.manifest.digest()?,
                journal_after_revision: 0,
                next_item: 0,
                visited_items: 0,
                copied_records: 0,
                quarantined_items: 0,
                source_item_scan_complete: freeze.manifest.journal.through_revision == 0,
            },
            identity_revision,
            identity,
        ));
    };
    let publication = Uuid::parse_str(&proof.command_id).map_err(|_| Error::IntegrityFailed)?;
    let (original, record) = original(c, key, publication)?.ok_or(Error::IntegrityFailed)?;
    let (_, root_revision, root_command) =
        blockers::migration_root_state(c, key)?.ok_or(Error::IntegrityFailed)?;
    if original.projection != proof.projection
        || original.result.revision != proof.result.revision
        || record.root_revision != root_revision
        || record.publication_id.to_string() != root_command
        || anchor
            != Some(identities::BodyAnchor {
                revision: proof.result.revision,
                command_id: publication,
            })
    {
        return Err(Error::IntegrityFailed);
    }
    let p = &record.progress;
    if p.manifest_digest != freeze.manifest.digest()?
        || p.journal_after_revision > freeze.manifest.journal.through_revision
        || p.copied_records
            .checked_add(p.quarantined_items)
            .is_none_or(|n| n > p.visited_items)
        || p.source_item_scan_complete
            != (p.journal_after_revision == freeze.manifest.journal.through_revision
                && p.next_item == 0)
        || (p.journal_after_revision == freeze.manifest.journal.through_revision
            && p.next_item != 0)
    {
        return Err(Error::IntegrityFailed);
    }
    Ok((
        proof.result.revision,
        record.progress,
        identity_revision,
        identity,
    ))
}
fn freeze(c: &Connection, key: &[u8; 32]) -> Result<ArchiveMigrationFreeze> {
    identities::guarded_freeze(c, key)
}
fn expected_revision(c: &Connection, key: &[u8; 32], change: &ArchiveRecordChange) -> Result<u64> {
    Ok(
        publication::bound_head_in(c, key, &change.key(), &change.attribution().ownership)?
            .map_or(0, |p| p.result.revision),
    )
}
fn body_matches(blobs: &BlobStore, item: &ArchiveMigrationItem, body: &BlobRef) -> Result<()> {
    if Some(blobs.get(body)?.as_slice()) != item.canonical_body() {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
fn historical_identity(c: &Connection, key: &[u8; 32], identity: &RequestIdentity) -> Result<()> {
    let original = metadata_in(c, key, identity.project_id, identity.request_id)?
        .ok_or(Error::IntegrityFailed)?;
    if original.identity != *identity
        || !matches!(original.provenance, RequestProvenance::FrozenJournal { .. })
        || original.publication_digest.is_some()
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
fn changes(
    c: &Connection,
    key: &[u8; 32],
    blobs: &BlobStore,
    item: &ArchiveMigrationItem,
    mapped: &ArchiveMappedBodyItem,
) -> Result<(Option<Uuid>, Option<Uuid>, Vec<ArchiveRecordChange>)> {
    let mut change = match (item.kind(), mapped) {
        (
            ArchiveMigrationItemKind::ConversationHeader {
                project_id,
                conversation_id,
                first_turn,
                last_turn_ordinal,
                closed_through_ordinal,
                title,
                provider,
                updated_at,
                phase,
            },
            ArchiveMappedBodyItem::Conversation(record),
        ) => {
            record.validate()?;
            if record.project_id != *project_id
                || record.conversation_id != *conversation_id
                || record.first_turn != *first_turn
                || record.last_turn_ordinal != *last_turn_ordinal
                || record.closed_through_ordinal != *closed_through_ordinal
                || record.catalog.title != *title
                || record.catalog.provider != *provider
                || record.catalog.updated_at != *updated_at
                || record.catalog.phase != *phase
                || record.redaction_generation != 1
            {
                return Err(Error::InvalidInput);
            }
            if let Some(first) = first_turn {
                historical_identity(c, key, first)?;
            }
            body_matches(blobs, item, &record.body)?;
            ArchiveRecordChange::Conversation {
                expected_revision: 0,
                record: record.as_ref().clone(),
            }
        }
        (
            ArchiveMigrationItemKind::Turn {
                identity,
                ordinal,
                closed,
            },
            ArchiveMappedBodyItem::Turn(record),
        ) => {
            record.validate()?;
            if record.identity != *identity
                || record.ordinal != *ordinal
                || record.closed != *closed
            {
                return Err(Error::InvalidInput);
            }
            historical_identity(c, key, identity)?;
            body_matches(blobs, item, &record.body)?;
            ArchiveRecordChange::Turn {
                expected_revision: 0,
                record: record.as_ref().clone(),
            }
        }
        (
            ArchiveMigrationItemKind::Domain {
                kind,
                project_id: Some(project),
                record_id: Some(id),
                ..
            },
            ArchiveMappedBodyItem::Domain(record),
        ) => {
            // A source-local proposal hint never proves its native parent run.
            if *kind == ArchiveDomainKind::ParallelProposal {
                return Err(Error::InvalidInput);
            }
            record.validate()?;
            if record.kind != *kind || record.project_id != *project || record.id != *id {
                return Err(Error::InvalidInput);
            }
            body_matches(blobs, item, &record.body)?;
            if record.legacy_source.is_some() {
                return Err(Error::InvalidInput);
            }
            let ArchiveMigrationItemLocator::Domain { map_key, .. } = item.locator() else {
                return Err(Error::IntegrityFailed);
            };
            let mut record = record.as_ref().clone();
            record.legacy_source = Some(ArchiveLegacyDomainSource {
                manifest_digest: item.manifest_digest().to_owned(),
                source: item.source().clone(),
                item_ordinal: item.ordinal(),
                original_key: map_key.clone(),
            });
            ArchiveRecordChange::Domain {
                expected_revision: 0,
                record,
            }
        }
        (ArchiveMigrationItemKind::EmptySource, ArchiveMappedBodyItem::EmptySource) => {
            return Ok((None, None, vec![]))
        }
        (kind, ArchiveMappedBodyItem::Quarantine(reason)) => {
            let allowed = match reason {
                ArchiveBodyQuarantine::NativeValidationRequired
                | ArchiveBodyQuarantine::LifecycleUnavailable => true,
                ArchiveBodyQuarantine::OwnerEvidenceRequired => {
                    matches!(kind, ArchiveMigrationItemKind::ActiveTurn { .. })
                }
                ArchiveBodyQuarantine::ParentRunEvidenceRequired => matches!(
                    kind,
                    ArchiveMigrationItemKind::Domain {
                        kind: ArchiveDomainKind::ParallelProposal,
                        ..
                    }
                ),
                ArchiveBodyQuarantine::OwnershipUnknown => matches!(
                    kind,
                    ArchiveMigrationItemKind::Domain {
                        project_id: None,
                        ..
                    }
                ),
                ArchiveBodyQuarantine::BodyTooLarge => item
                    .canonical_body()
                    .is_some_and(|b| b.len() > MAX_COMMIT_BYTES.saturating_sub(128 * 1024)),
            };
            if !allowed {
                return Err(Error::InvalidInput);
            }
            return Ok((None, None, vec![]));
        }
        _ => return Err(Error::InvalidInput),
    };
    let project = change.project_id();
    let lifecycle_key = format!("project.lifecycle.v1.{project}");
    let lifecycle_revision = inventory::authenticated_latest_projection_in(c, &lifecycle_key)?
        .map_or(0, |p| p.result.revision);
    request_claims::active_lifecycle(
        c,
        &ProjectionGuard {
            key: lifecycle_key,
            expected_revision: lifecycle_revision,
        },
    )?;
    let revision = expected_revision(c, key, &change)?;
    if let Some(proof) =
        publication::bound_head_in(c, key, &change.key(), &change.attribution().ownership)?
    {
        match &change {
            ArchiveRecordChange::Conversation { record, .. } => {
                let prior: IndexedConversationRecord = serde_json::from_value(proof.projection)?;
                if record.last_turn_ordinal < prior.last_turn_ordinal
                    || record.closed_through_ordinal < prior.closed_through_ordinal
                    || (prior.first_turn.is_some() && record.first_turn != prior.first_turn)
                {
                    return Err(Error::IntegrityFailed);
                }
            }
            ArchiveRecordChange::Turn { record, .. } => {
                let prior: IndexedTurnRecord = serde_json::from_value(proof.projection)?;
                if record.identity != prior.identity || record.ordinal != prior.ordinal {
                    return Err(Error::IntegrityFailed);
                }
            }
            _ => {}
        }
    }
    match &mut change {
        ArchiveRecordChange::Conversation {
            expected_revision, ..
        }
        | ArchiveRecordChange::Turn {
            expected_revision, ..
        }
        | ArchiveRecordChange::Domain {
            expected_revision, ..
        }
        | ArchiveRecordChange::ActiveTurn {
            expected_revision, ..
        } => *expected_revision = revision,
    }
    let request = match &change {
        ArchiveRecordChange::Turn { record, .. } => Some(record.identity.request_id),
        _ => None,
    };
    Ok((Some(project), request, vec![change]))
}
impl Store {
    pub fn archive_body_migration_progress(
        &self,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<ArchiveBodyMigrationProgress> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let freeze = freeze(&tx, &self.key)?;
        let (_, progress, _, _) = current(&tx, &self.key, &freeze)?;
        tx.commit()?;
        Ok(progress)
    }
    pub fn prepare_next_archive_body_item(
        &self,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<Option<ArchiveNextBodyItem>> {
        self.prepare_archive_body_item(dispatch, None)
    }
    /// Reuses one authenticated original source in memory; returned handles
    /// remain bound to the current immutable body cursor and process lifetime.
    pub fn prepare_next_archive_body_item_from_source(
        &self,
        dispatch: &DispatchGuard<'_>,
        owner: &ArchiveMigrationSourceOwner,
    ) -> Result<Option<ArchiveNextBodyItem>> {
        self.prepare_archive_body_item(dispatch, Some(owner))
    }
    fn prepare_archive_body_item(
        &self,
        dispatch: &DispatchGuard<'_>,
        owner: Option<&ArchiveMigrationSourceOwner>,
    ) -> Result<Option<ArchiveNextBodyItem>> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let freeze = if owner.is_some() {
            source_owner::guarded_metadata_freeze(&tx, &self.key)?
        } else {
            freeze(&tx, &self.key)?
        };
        let (revision, progress, _, _) = current(&tx, &self.key, &freeze)?;
        if progress.source_item_scan_complete {
            tx.commit()?;
            return Ok(None);
        }
        let item = if let Some(owner) = owner {
            if owner.source().revision != progress.journal_after_revision + 1 {
                return Err(Error::InvalidInput);
            }
            owner.item(&tx, &self.key, progress.next_item)?
        } else {
            items::open_in(
                &tx,
                &self.key,
                progress.journal_after_revision + 1,
                progress.next_item,
            )?
        };
        let mut handle = ArchiveNextBodyItem {
            item,
            revision,
            publication: Uuid::new_v4(),
            seal: vec![],
        };
        handle.seal = handle.mac(&self.key)?.finalize().into_bytes().to_vec();
        tx.commit()?;
        Ok(Some(handle))
    }
    pub fn publish_archive_body_item(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        handle: &ArchiveNextBodyItem,
        mapped: &ArchiveMappedBodyItem,
    ) -> Result<ArchiveBodyMigrationReceipt> {
        self.publish_archive_body_item_observed(dispatch, blobs, handle, mapped, |_| Ok(()))
    }
    fn publish_archive_body_item_observed(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        handle: &ArchiveNextBodyItem,
        mapped: &ArchiveMappedBodyItem,
        mut observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<ArchiveBodyMigrationReceipt> {
        self.dispatch_gate.validate(dispatch)?;
        blobs.validate_application_key(&self.key)?;
        handle
            .mac(&self.key)?
            .verify_slice(&handle.seal)
            .map_err(|_| Error::IntegrityFailed)?;
        let item_digest = item_digest(&handle.item)?;
        let mapping_digest = mapping_digest(mapped)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        observer(observation::CommitBoundary::TransactionOpened)?;
        // Lost ACK remains original historical evidence, even after content or
        // lifecycle changes. A changed retry never starts a second publication.
        if let Some((proof, record)) = original(&tx, &self.key, handle.publication)? {
            if record.item_digest != item_digest || record.mapping_digest != mapping_digest {
                return Err(Error::IdempotencyConflict);
            }
            return Ok(ArchiveBodyMigrationReceipt {
                publication: ArchivePublicationReceipt {
                    publication_id: handle.publication,
                    receipt: CommitResult {
                        duplicate: true,
                        ..proof.result
                    },
                },
                progress: record.progress,
            });
        }
        let freeze = if handle.item.cached() {
            source_owner::guarded_metadata_freeze(&tx, &self.key)?
        } else {
            freeze(&tx, &self.key)?
        };
        let (revision, mut progress, identity_revision, identity) =
            current(&tx, &self.key, &freeze)?;
        if revision != handle.revision
            || progress.source_item_scan_complete
            || handle.item.source().revision != progress.journal_after_revision + 1
            || handle.item.ordinal() != progress.next_item
        {
            return Err(Error::GuardConflict {
                key: KEY.into(),
                expected: handle.revision,
                actual: revision,
            });
        }
        items::validate_in(&tx, &self.key, &handle.item)?;
        if handle.item.cached() && handle.item.ordinal() + 1 == handle.item.total_items() {
            source_owner::validate_source_completion(&tx, &self.key, &handle.item)?;
        }
        let (project, request, changes) = changes(&tx, &self.key, blobs, &handle.item, mapped)?;
        let batch = HistoricalBatch::new(
            &tx,
            &self.key,
            blobs,
            handle.publication,
            project,
            request,
            &changes,
        )?;
        progress.visited_items = progress
            .visited_items
            .checked_add(1)
            .ok_or(Error::InvalidInput)?;
        let quarantine = if let ArchiveMappedBodyItem::Quarantine(reason) = mapped {
            progress.quarantined_items = progress
                .quarantined_items
                .checked_add(1)
                .ok_or(Error::InvalidInput)?;
            Some(*reason)
        } else {
            None
        };
        if !changes.is_empty() {
            progress.copied_records = progress
                .copied_records
                .checked_add(1)
                .ok_or(Error::InvalidInput)?;
        }
        if handle.item.ordinal() + 1 == handle.item.total_items() {
            progress.journal_after_revision += 1;
            progress.next_item = 0;
        } else {
            progress.next_item += 1;
        }
        progress.source_item_scan_complete = progress.journal_after_revision
            == freeze.manifest.journal.through_revision
            && progress.next_item == 0;
        let (_, previous_root, _) =
            request_claims::historical_root_state(&tx, &self.key)?.ok_or(Error::IntegrityFailed)?;
        let root_revision = previous_root.checked_add(1).ok_or(Error::InvalidInput)?;
        let claim = request_claims::prepare_historical_checkpoint(
            &tx,
            &self.key,
            freeze.manifest.epoch,
            handle.publication,
        )?;
        let mut record = BodyCheckpoint {
            format: INDEXED_RECORD_FORMAT,
            publication_id: handle.publication,
            root_revision,
            progress: progress.clone(),
            source: Some(handle.item.source().clone()),
            item_ordinal: handle.item.ordinal(),
            item_digest,
            mapping_digest,
            project_id: project,
            originating_request_id: request,
            binding_digest: batch.digest()?,
            quarantine,
            validation: None,
            accounting: None,
            resolution: None,
            activation: None,
            mac: String::new(),
        };
        record.mac = hex::encode(checkpoint_mac(&self.key, &record)?.finalize().into_bytes());
        let value = serde_json::to_value(record)?;
        let identity_value = identities::body_checkpoint_value(
            &self.key,
            identity,
            root_revision,
            handle.publication,
            revision.checked_add(1).ok_or(Error::InvalidInput)?,
        )?;
        let receipt = batch.apply(
            &tx,
            &self.key,
            handle.publication,
            revision,
            &value,
            identity_revision,
            &identity_value,
            &changes,
            &claim,
            &mut observer,
        )?;
        observer(observation::CommitBoundary::BeforeCommit)?;
        tx.commit()?;
        observer(observation::CommitBoundary::Committed)?;
        Ok(ArchiveBodyMigrationReceipt {
            publication: ArchivePublicationReceipt {
                publication_id: handle.publication,
                receipt,
            },
            progress,
        })
    }
}

#[cfg(test)]
#[path = "ordinary_archive_migration_bodies_tests.rs"]
mod tests;

pub(in crate::ordinary_archive) use blockers::capture_blocker_controls;
