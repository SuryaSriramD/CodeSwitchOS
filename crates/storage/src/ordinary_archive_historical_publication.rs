//! Historical body batches share original record/event proofs with live archive
//! records, but never touch the first request receipt or return a Fresh token.
use super::*;
use crate::ordinary_archive::migration::{bodies, identities};
use crate::request_claims::PreparedHistoricalClaim;
pub(in crate::ordinary_archive) struct HistoricalBatch(Option<Batch>);
impl HistoricalBatch {
    pub(in crate::ordinary_archive) fn empty() -> Self {
        Self(None)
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
            return Ok(Self(None));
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
        Ok(Self(Some(batch)))
    }
    pub(in crate::ordinary_archive) fn digest(&self) -> Result<Option<String>> {
        self.0.as_ref().map(Batch::digest).transpose()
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
        if let Some(batch) = &self.0 {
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
        let children = match &self.0 {
            Some(batch) => batch.prepared()?,
            None => vec![],
        };
        let extra = claim
            .additional_commit_bytes()?
            .checked_add(checkpoint.commit_bytes)
            .ok_or(Error::InvalidInput)?;
        if let Some(batch) = &self.0 {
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
        if let Some(batch) = &self.0 {
            index::publish(tx, changes, &batch.binding)?;
        }
        claim.publish(tx, &receipt)?;
        if checkpoint.apply(tx, key, observer)?.duplicate {
            return Err(Error::IntegrityFailed);
        }
        Ok(receipt)
    }
}
