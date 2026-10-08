//! Historical body batches share original record/event proofs with live archive
//! records, but never touch the first request receipt or return a Fresh token.
use super::*;
use crate::ordinary_archive::migration::{bodies, identities};
use crate::request_claims::PreparedHistoricalClaim;
pub(in crate::ordinary_archive) struct HistoricalBatch {
    records: Option<Batch>,
    metadata: Vec<HistoricalMetadata>,
}
/// Own immutable page inputs; the shared commit engine borrows them only while
/// the historical batch is applied. No receipt fingerprint format is changed.
pub(in crate::ordinary_archive) struct HistoricalMetadata {
    pub(in crate::ordinary_archive) key: String,
    pub(in crate::ordinary_archive) command: String,
    pub(in crate::ordinary_archive) value: Value,
    pub(in crate::ordinary_archive) inventory: CommitInventory,
}
impl HistoricalMetadata {
    fn prepared(&self) -> Result<commit_engine::PreparedCommit<'_>> {
        commit_engine::PreparedCommit::new(
            &self.key,
            0,
            &self.command,
            &self.value,
            &[],
            &[],
            &[],
            Some(&self.inventory),
            0,
        )
    }
}
impl HistoricalBatch {
    pub(in crate::ordinary_archive) fn empty() -> Self {
        Self {
            records: None,
            metadata: vec![],
        }
    }
    pub(in crate::ordinary_archive) fn new(
        c: &Connection,
        key: &[u8; 32],
        blobs: &BlobStore,
        publication: Uuid,
        project: Option<Uuid>,
        request: Option<Uuid>,
        changes: &[ArchiveRecordChange],
    ) -> Result<Self> {
        if changes.is_empty() {
            return Ok(Self {
                records: None,
                metadata: vec![],
            });
        }
        let batch = Batch::new(
            c,
            key,
            project.ok_or(Error::InvalidInput)?,
            publication,
            request,
            changes,
        )?;
        batch.authenticate_bodies(blobs)?;
        batch.validate_heads(c, key)?;
        Ok(Self {
            records: Some(batch),
            metadata: vec![],
        })
    }
    /// Native owner resolution publishes only a metadata ActiveTurn record.
    /// Its original identity and owner proof are checked by the resolver.
    pub(in crate::ordinary_archive) fn active(
        c: &Connection,
        key: &[u8; 32],
        publication: Uuid,
        project: Uuid,
        request: Option<Uuid>,
        changes: &[ArchiveRecordChange],
    ) -> Result<Self> {
        if changes.len() != 1 || !matches!(&changes[0], ArchiveRecordChange::ActiveTurn { .. }) {
            return Err(Error::InvalidInput);
        }
        let batch = Batch::new(c, key, project, publication, request, changes)?;
        if !batch.bodies.is_empty() {
            return Err(Error::IntegrityFailed);
        }
        batch.validate_heads(c, key)?;
        Ok(Self {
            records: Some(batch),
            metadata: vec![],
        })
    }
    /// Immutable metadata pages share the root/cursor transaction and total
    /// commit byte budget. They carry no archive body or execution authority.
    pub(in crate::ordinary_archive) fn with_metadata(
        mut self,
        records: Vec<HistoricalMetadata>,
    ) -> Result<Self> {
        if records.len() > 96 {
            return Err(Error::InvalidInput);
        }
        self.metadata = records;
        Ok(self)
    }
    pub(in crate::ordinary_archive) fn digest(&self) -> Result<Option<String>> {
        self.records.as_ref().map(Batch::digest).transpose()
    }
    #[allow(clippy::too_many_arguments)]
    pub(in crate::ordinary_archive) fn apply(
        &self,
        tx: &rusqlite::Transaction<'_>,
        key: &[u8; 32],
        publication: Uuid,
        revision: u64,
        value: &Value,
        identity_revision: u64,
        identity_value: &Value,
        changes: &[ArchiveRecordChange],
        claim: &PreparedHistoricalClaim,
        observer: &mut impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<CommitResult> {
        let owner = InventoryAttribution {
            ownership: InventoryOwnership {
                application: true,
                projects: vec![],
            },
            resources: vec![],
        };
        let mut events = vec![];
        let mut event_owners = vec![];
        if let Some(batch) = &self.records {
            events.push(batch.event.clone());
            event_owners.push(batch.event_attribution.clone());
        }
        events.push(claim.root_event()?);
        event_owners.push(owner.clone());
        let parent_inventory = CommitInventory {
            primary: owner.clone(),
            command: owner.clone(),
            companions: Default::default(),
            events: event_owners,
        };
        let identity_inventory = CommitInventory {
            primary: owner.clone(),
            command: owner,
            companions: Default::default(),
            events: vec![],
        };
        let command = publication.to_string();
        let identity_command = format!("archive-body-identity:{publication}");
        let parent = commit_engine::PreparedCommit::new(
            bodies::KEY,
            revision,
            &command,
            value,
            &events,
            &[],
            &[],
            Some(&parent_inventory),
            0,
        )?;
        let checkpoint = commit_engine::PreparedCommit::new(
            identities::KEY,
            identity_revision,
            &identity_command,
            identity_value,
            &[],
            &[],
            &[],
            Some(&identity_inventory),
            0,
        )?;
        let children = match &self.records {
            Some(batch) => batch.prepared()?,
            None => vec![],
        };
        let metadata = self
            .metadata
            .iter()
            .map(HistoricalMetadata::prepared)
            .collect::<Result<Vec<_>>>()?;
        parent.check_batch_dependencies(
            &children
                .iter()
                .chain(metadata.iter())
                .chain(std::iter::once(&checkpoint))
                .collect::<Vec<_>>(),
        )?;
        let metadata_bytes = metadata.iter().try_fold(0usize, |total, record| {
            total
                .checked_add(record.commit_bytes)
                .ok_or(Error::InvalidInput)
        })?;
        let extra = claim
            .additional_commit_bytes()?
            .checked_add(checkpoint.commit_bytes)
            .and_then(|n| n.checked_add(metadata_bytes))
            .ok_or(Error::InvalidInput)?;
        if let Some(batch) = &self.records {
            batch.check_budget(&parent, &children, extra)?;
        } else if parent
            .commit_bytes
            .checked_add(extra)
            .is_none_or(|n| n > MAX_COMMIT_BYTES)
        {
            return Err(Error::InvalidInput);
        }
        claim.validate(tx, key)?;
        let receipt = parent.apply(tx, key, observer)?;
        if receipt.duplicate {
            return Err(Error::IntegrityFailed);
        }
        for child in children {
            if child.apply(tx, key, observer)?.duplicate {
                return Err(Error::IntegrityFailed);
            }
        }
        if let Some(batch) = &self.records {
            index::publish(tx, changes, &batch.binding)?;
        }
        for metadata in &metadata {
            metadata.apply(tx, key, observer)?;
        }
        claim.publish(tx, &receipt)?;
        if checkpoint.apply(tx, key, observer)?.duplicate {
            return Err(Error::IntegrityFailed);
        }
        Ok(receipt)
    }
}
