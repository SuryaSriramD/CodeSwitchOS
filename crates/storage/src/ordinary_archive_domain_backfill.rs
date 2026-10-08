//! Source-owned origin witnesses for already-published domains. This never
//! rewrites a historical body, creates a request claim, or activates format4.
use super::*;
use crate::{AuthenticatedAnchoredProjection, DirectChatWriterKeyObservation};

/// Retains complete storage accounting and native observations from this Store.
/// Native callers must also retain actual Core/BlobStore/application custody.
/// There is no constructor from an ID, serialized decision or saved receipt.
pub struct ArchiveDomainOriginBackfillIntent {
    census: accounting::ArchiveDomainOriginCensus,
    record_index: usize,
    target: ArchiveRequestDomain,
    prepared: PreparedDomainOrigin,
    writers: DirectChatWriterKeyObservation,
    activity: AuthenticatedAnchoredProjection,
}
impl ArchiveDomainOriginBackfillIntent {
    pub fn identity(&self) -> &RequestIdentity {
        &self.prepared.origin.identity
    }
    pub fn kind(&self) -> ArchiveDomainKind {
        self.prepared.origin.kind
    }
    pub fn domain_id(&self) -> Uuid {
        self.prepared.origin.domain_id
    }
    pub fn original_publication_id(&self) -> Uuid {
        self.prepared.origin.first_publication
    }
}
/// Historical origin accounting only. No inference, release or cleanup permit.
#[derive(Debug)]
pub struct ArchiveDomainOriginBackfillReceipt {
    pub identity: RequestIdentity,
    pub kind: ArchiveDomainKind,
    pub domain_id: Uuid,
    pub original_publication_id: Uuid,
    pub receipt: CommitResult,
}
fn native_in(
    c: &Connection,
    key: &[u8; 32],
    intent: &ArchiveDomainOriginBackfillIntent,
) -> Result<()> {
    inventory::validate_direct_chat_writer_keys_in(c, key, &intent.writers)?;
    if intent.activity.primary_key() != "project.activity.commit-head.v1"
        || intent.activity.companion_key() != "project.activity.registry.v1"
    {
        return Err(Error::InvalidInput);
    }
    inventory::validate_anchored_projection_in(c, key, &intent.activity)
}
fn census_in(
    c: &Connection,
    store: &Store,
    blobs: &BlobStore,
    census: &accounting::ArchiveDomainOriginCensus,
) -> Result<()> {
    census.authenticate(store)?;
    let current = accounting::capture(c, &store.key, store.archive_instance, blobs)?;
    if current.digest != census.digest
        || current.epoch != census.epoch
        || current.manifest_digest != census.manifest_digest
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
fn prepare_in(
    c: &Connection,
    key: &[u8; 32],
    census: &accounting::ArchiveDomainOriginCensus,
    entry: &accounting::ArchiveDomainAccountingRecord,
    target: &ArchiveRequestDomain,
) -> Result<PreparedDomainOrigin> {
    let original = entry.original.as_ref().ok_or(Error::IntegrityFailed)?;
    original.validate()?;
    if entry.origin_present
        || metadata_in(
            c,
            key,
            original.identity.project_id,
            original.identity.request_id,
        )?
        .as_ref()
            != Some(original)
    {
        return Err(Error::IntegrityFailed);
    }
    let (kind, id, full) = target.source(&original.identity)?;
    for record in [&entry.first_record, &entry.record] {
        if record.kind != kind
            || record.id != id
            || record.project_id != original.identity.project_id
        {
            return Err(Error::IntegrityFailed);
        }
    }
    match (&original.provenance, &entry.first_record.legacy_source) {
        (RequestProvenance::Live, None) if original.publication_digest.is_some() => {}
        (
            RequestProvenance::FrozenJournal {
                manifest_digest, ..
            },
            Some(source),
        ) if manifest_digest == &census.manifest_digest
            && source.manifest_digest == *manifest_digest => {}
        _ => return Err(Error::IntegrityFailed),
    }
    // Every original version must preserve the exact domain and original parent
    // association. Saved accepted/settled/phase fields have no role here.
    for version in entry.versions() {
        let record = version.record();
        if record.kind != kind
            || record.id != id
            || record.project_id != original.identity.project_id
            || version
                .originating_request_id()
                .is_some_and(|request| request != original.identity.request_id)
            || (version.originating_request_id().is_none() && record.legacy_source.is_none())
        {
            return Err(Error::IntegrityFailed);
        }
        if let Some(source) = &record.legacy_source {
            if source.original_key != full
                || source.manifest_digest != census.manifest_digest
                || entry.first_record.legacy_source.is_none()
            {
                return Err(Error::IntegrityFailed);
            }
        } else if entry.first_record.legacy_source.is_some() {
            return Err(Error::IntegrityFailed);
        }
    }
    if !matches!(
        read_in(c, key, &original.identity, target)?,
        DomainOriginRead::RecoveryRequired { origin: None }
    ) {
        return Err(Error::IntegrityFailed);
    }
    let source = DomainOriginSource {
        format: ORIGIN_FORMAT,
        identity: original.identity.clone(),
        kind,
        domain_id: id,
        original_key: full,
        legacy_source: entry.first_record.legacy_source.clone(),
        backfill: Some(DomainBackfillBaseline {
            command_id: entry.current_command.clone(),
            parent_is_request: entry.current_parent_is_request,
            revision: entry.current_revision,
            publication_id: entry.current_publication,
            publication_digest: entry.current_publication_digest.clone(),
            domain_digest: entry.current_domain_digest.clone(),
            legacy_source: entry.record.legacy_source.clone(),
        }),
    };
    let origin = DomainOriginRecord {
        format: ORIGIN_FORMAT,
        epoch: census.epoch,
        identity: original.identity.clone(),
        kind,
        domain_id: id,
        first_publication: entry.first_publication,
        first_parent_is_request: entry.first_parent_is_request,
        first_domain_command: entry.first_command.clone(),
        publication_digest: entry.first_publication_digest.clone(),
        first_domain_digest: entry.first_domain_digest.clone(),
        source_digest: source_digest(&source)?,
    };
    origin.validate()?;
    validate_parent(c, key, &origin, source.legacy_source.is_some())?;
    validate_backfill_baseline(
        c,
        key,
        &origin,
        source.backfill.as_ref().ok_or(Error::IntegrityFailed)?,
    )?;
    let project = original.identity.project_id;
    let write = |name: String, value: Value, attribution: InventoryAttribution| OwnedOriginWrite {
        key: name,
        value,
        inventory: CommitInventory {
            primary: attribution.clone(),
            command: attribution,
            companions: BTreeMap::new(),
            events: vec![],
        },
    };
    let writes = [
        write(
            origin.source_key(),
            serde_json::to_value(&source)?,
            InventoryAttribution::project(project.to_string()),
        ),
        write(
            origin.key(),
            serde_json::to_value(&origin)?,
            protected(project),
        ),
    ];
    if writes.iter().any(|write| {
        serde_json::to_vec(&write.value).map_or(true, |bytes| bytes.len() > METADATA_BYTES)
    }) {
        return Err(Error::InvalidInput);
    }
    let life = format!("project.lifecycle.v1.{project}");
    let lifecycle = ProjectionGuard {
        expected_revision: inventory::authenticated_latest_projection_in(c, &life)?
            .map_or(0, |proof| proof.result.revision),
        key: life,
    };
    request_claims::active_lifecycle(c, &lifecycle)?;
    Ok(PreparedDomainOrigin {
        origin,
        source,
        writes,
        lifecycle,
    })
}
fn receipt(
    intent: &ArchiveDomainOriginBackfillIntent,
    receipt: CommitResult,
) -> ArchiveDomainOriginBackfillReceipt {
    ArchiveDomainOriginBackfillReceipt {
        identity: intent.identity().clone(),
        kind: intent.kind(),
        domain_id: intent.domain_id(),
        original_publication_id: intent.original_publication_id(),
        receipt,
    }
}
impl Store {
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_archive_domain_origin_backfill(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        census: accounting::ArchiveDomainOriginCensus,
        record_index: usize,
        target: ArchiveRequestDomain,
        writers: DirectChatWriterKeyObservation,
        activity: AuthenticatedAnchoredProjection,
    ) -> Result<ArchiveDomainOriginBackfillIntent> {
        self.dispatch_gate.validate(dispatch)?;
        blobs.validate_application_key(&self.key)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        census_in(&tx, self, blobs, &census)?;
        let entry = census
            .records
            .get(record_index)
            .ok_or(Error::InvalidInput)?;
        let prepared = prepare_in(&tx, &self.key, &census, entry, &target)?;
        let intent = ArchiveDomainOriginBackfillIntent {
            census,
            record_index,
            target,
            prepared,
            writers,
            activity,
        };
        native_in(&tx, &self.key, &intent)?;
        tx.commit()?;
        Ok(intent)
    }
    /// The trusted native callback reruns original association and actual DTO
    /// validation over the rechecked observations. It must make no Store calls.
    /// Current native Core/custody checks also precede this call on duplicates.
    pub fn publish_archive_domain_origin_backfill(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        intent: &ArchiveDomainOriginBackfillIntent,
        validate: impl FnOnce(
            &accounting::ArchiveDomainAccountingRecord,
            &RequestIdentity,
            &ArchiveRequestDomain,
            &DirectChatWriterKeyObservation,
            &AuthenticatedAnchoredProjection,
        ) -> Result<()>,
    ) -> Result<ArchiveDomainOriginBackfillReceipt> {
        self.publish_domain_backfill_observed(dispatch, blobs, intent, validate, |_| Ok(()))
    }
    fn publish_domain_backfill_observed(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        intent: &ArchiveDomainOriginBackfillIntent,
        validate: impl FnOnce(
            &accounting::ArchiveDomainAccountingRecord,
            &RequestIdentity,
            &ArchiveRequestDomain,
            &DirectChatWriterKeyObservation,
            &AuthenticatedAnchoredProjection,
        ) -> Result<()>,
        mut observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<ArchiveDomainOriginBackfillReceipt> {
        self.dispatch_gate.validate(dispatch)?;
        blobs.validate_application_key(&self.key)?;
        intent.census.authenticate(self)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        observer(observation::CommitBoundary::TransactionOpened)?;
        let origin = &intent.prepared.origin;
        if metadata_in(
            &tx,
            &self.key,
            origin.identity.project_id,
            origin.identity.request_id,
        )?
        .is_none_or(|original| original.identity != origin.identity)
        {
            return Err(Error::IntegrityFailed);
        }
        // Fixed protected origin plus original parent are historical authority;
        // private body loss cannot recreate the origin or rerun native validation.
        validate_parent(
            &tx,
            &self.key,
            origin,
            intent.prepared.source.legacy_source.is_some(),
        )?;
        if let Some(original) = intent.prepared.recover_original(&tx)? {
            return Ok(receipt(intent, original));
        }
        census_in(&tx, self, blobs, &intent.census)?;
        native_in(&tx, &self.key, intent)?;
        request_claims::active_lifecycle(&tx, &intent.prepared.lifecycle)?;
        let entry = intent
            .census
            .records
            .get(intent.record_index)
            .ok_or(Error::IntegrityFailed)?;
        let current = prepare_in(&tx, &self.key, &intent.census, entry, &intent.target)?;
        if current.origin != intent.prepared.origin
            || current.source != intent.prepared.source
            || current.lifecycle != intent.prepared.lifecycle
        {
            return Err(Error::IntegrityFailed);
        }
        let writes = intent
            .prepared
            .writes
            .iter()
            .map(OwnedOriginWrite::prepared)
            .collect::<Result<Vec<_>>>()?;
        let bytes = writes.iter().try_fold(0usize, |n, write| {
            n.checked_add(write.commit_bytes).ok_or(Error::InvalidInput)
        })?;
        if bytes > MAX_COMMIT_BYTES {
            return Err(Error::InvalidInput);
        }
        writes[0].check_batch_dependencies(&[&writes[1]])?;
        validate(
            entry,
            intent.identity(),
            &intent.target,
            &intent.writers,
            &intent.activity,
        )?;
        for write in &writes {
            if write.apply(&tx, &self.key, &mut observer)?.duplicate {
                return Err(Error::IntegrityFailed);
            }
        }
        let result = intent
            .prepared
            .recover_original(&tx)?
            .ok_or(Error::IntegrityFailed)?;
        observer(observation::CommitBoundary::BeforeCommit)?;
        tx.commit()?;
        observer(observation::CommitBoundary::Committed)?;
        Ok(receipt(
            intent,
            CommitResult {
                duplicate: false,
                ..result
            },
        ))
    }
}
#[cfg(test)]
#[path = "ordinary_archive_domain_backfill_tests.rs"]
mod tests;

#[path = "ordinary_archive_domain_backfill_driver.rs"]
mod driver;
pub use driver::{
    ArchiveDomainBackfillPhase, ArchiveDomainBackfillProgress, ArchiveDomainBackfillRun,
    ArchiveDomainBackfillStep,
};
