//! Bounded final source coverage. This is evidence of observed/captured source
//! ranges only, never activation, restored non-use, or native owner settlement.
use super::*;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveSourceValidationProgress {
    pub manifest_digest: String,
    pub body_coverage_digest: String,
    pub journal_after_revision: u64,
    pub outbox_after_revision: u64,
    pub validated_sources: u64,
    pub source_chain: String,
    pub validated_journal_items: u64,
    pub unresolved_quarantines: u64,
    /// Final observed-source chain and counts match identity/body coverage.
    /// This alone does not certify activation or native freshness/owner proof.
    pub sources_complete: bool,
}
fn coverage_digest(body: &ArchiveBodyMigrationProgress) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(&(
        "ordinary-archive-body-coverage/v1",
        body,
    ))?)))
}
pub(super) fn read_validation(
    c: &Connection,
    key: &[u8; 32],
    freeze: &ArchiveMigrationFreeze,
    body_revision: u64,
    body: &ArchiveBodyMigrationProgress,
    identity: &ArchiveIdentityMigrationProgress,
) -> Result<ArchiveSourceValidationProgress> {
    if !body.source_item_scan_complete || !identity.identity_scan_complete {
        return Err(Error::RequestClaimArchiveUnavailable);
    }
    let prior = if body_revision == 0 {
        None
    } else {
        let proof =
            inventory::authenticated_latest_projection_in(c, KEY)?.ok_or(Error::IntegrityFailed)?;
        let publication = Uuid::parse_str(&proof.command_id).map_err(|_| Error::IntegrityFailed)?;
        original(c, key, publication)?
            .ok_or(Error::IntegrityFailed)?
            .1
            .validation
    };
    let Some(progress) = prior else {
        return Ok(ArchiveSourceValidationProgress {
            manifest_digest: freeze.manifest.digest()?,
            body_coverage_digest: coverage_digest(body)?,
            journal_after_revision: 0,
            outbox_after_revision: 0,
            validated_sources: 0,
            source_chain: identities::initial(freeze)?.observed_source_chain,
            validated_journal_items: 0,
            unresolved_quarantines: body.quarantined_items,
            sources_complete: false,
        });
    };
    if progress.manifest_digest != freeze.manifest.digest()?
        || progress.body_coverage_digest != coverage_digest(body)?
        || progress.unresolved_quarantines != body.quarantined_items
        || !hash(&progress.source_chain)
        || progress.journal_after_revision > freeze.manifest.journal.through_revision
        || progress.outbox_after_revision > freeze.manifest.outbox_stages.through_revision
        || (progress.outbox_after_revision > 0
            && progress.journal_after_revision != freeze.manifest.journal.through_revision)
        || progress.validated_sources
            != progress
                .journal_after_revision
                .checked_add(progress.outbox_after_revision)
                .ok_or(Error::IntegrityFailed)?
        || progress.validated_journal_items > body.visited_items
    {
        return Err(Error::IntegrityFailed);
    }
    if progress.sources_complete {
        validate_complete(&progress, freeze, body, identity)?;
    } else if progress.journal_after_revision == freeze.manifest.journal.through_revision
        && progress.outbox_after_revision == freeze.manifest.outbox_stages.through_revision
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(progress)
}
fn validate_complete(
    progress: &ArchiveSourceValidationProgress,
    freeze: &ArchiveMigrationFreeze,
    body: &ArchiveBodyMigrationProgress,
    identity: &ArchiveIdentityMigrationProgress,
) -> Result<()> {
    if progress.journal_after_revision != freeze.manifest.journal.through_revision
        || progress.outbox_after_revision != freeze.manifest.outbox_stages.through_revision
        || progress.validated_sources != identity.observed_sources
        || progress.source_chain != identity.observed_source_chain
        || progress.validated_journal_items != body.visited_items
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
impl Store {
    pub fn archive_migration_source_validation_progress(
        &self,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<ArchiveSourceValidationProgress> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let freeze = source_owner::guarded_metadata_freeze(&tx, &self.key)?;
        let (revision, body, _, identity) = current(&tx, &self.key, &freeze)?;
        let progress = read_validation(&tx, &self.key, &freeze, revision, &body, &identity)?;
        tx.commit()?;
        Ok(progress)
    }
    /// Revalidates one exact original source per transaction. Empty ranges get
    /// an explicit persisted marker; absent proof never means validated.
    pub fn step_archive_migration_source_validation(
        &self,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<ArchiveSourceValidationProgress> {
        self.step_archive_migration_source_validation_observed(dispatch, |_| Ok(()))
    }
    fn step_archive_migration_source_validation_observed(
        &self,
        dispatch: &DispatchGuard<'_>,
        mut observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<ArchiveSourceValidationProgress> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        observer(observation::CommitBoundary::TransactionOpened)?;
        let freeze = source_owner::guarded_metadata_freeze(&tx, &self.key)?;
        let (revision, body, identity_revision, identity) = current(&tx, &self.key, &freeze)?;
        let mut progress = read_validation(&tx, &self.key, &freeze, revision, &body, &identity)?;
        if progress.sources_complete {
            return Ok(progress);
        }
        let next = if progress.journal_after_revision < freeze.manifest.journal.through_revision {
            Some((
                SourceNamespace::Journal,
                progress.journal_after_revision + 1,
            ))
        } else if progress.outbox_after_revision < freeze.manifest.outbox_stages.through_revision {
            Some((
                SourceNamespace::OutboxStages,
                progress.outbox_after_revision + 1,
            ))
        } else {
            None
        };
        let source = if let Some((namespace, source_revision)) = next {
            let original_id = identities::original_at(&tx, namespace, source_revision)?;
            let observed = observations::read(&tx, &self.key, &freeze, namespace, source_revision)?
                .ok_or(Error::IntegrityFailed)?;
            if observed.command_id != original_id {
                return Err(Error::IntegrityFailed);
            }
            let proof =
                sources::capture_in(&tx, &self.key, namespace, &original_id, source_revision)?;
            if proof.receipt() != &observed {
                return Err(Error::IntegrityFailed);
            }
            if namespace == SourceNamespace::Journal {
                let value = sources::json_in(&tx, &self.key, &proof)?;
                progress.validated_journal_items = progress
                    .validated_journal_items
                    .checked_add(items::source_item_count(&value)?)
                    .ok_or(Error::InvalidInput)?;
                progress.journal_after_revision = source_revision;
            } else {
                progress.outbox_after_revision = source_revision;
            }
            progress.validated_sources = progress
                .validated_sources
                .checked_add(1)
                .ok_or(Error::InvalidInput)?;
            progress.source_chain = hex::encode(Sha256::digest(serde_json::to_vec(&(
                "ordinary-archive-source-observation-v1",
                &progress.source_chain,
                &observed,
            ))?));
            Some(observed)
        } else {
            None
        };
        progress.sources_complete = progress.journal_after_revision
            == freeze.manifest.journal.through_revision
            && progress.outbox_after_revision == freeze.manifest.outbox_stages.through_revision;
        if progress.sources_complete {
            validate_complete(&progress, &freeze, &body, &identity)?;
            verify_head(
                &tx,
                freeze.journal_original.as_ref(),
                SourceNamespace::Journal,
            )?;
            verify_head(
                &tx,
                freeze.outbox_original.as_ref(),
                SourceNamespace::OutboxStages,
            )?;
        }
        let publication = Uuid::new_v4();
        let (_, previous_root, _) =
            request_claims::historical_root_state(&tx, &self.key)?.ok_or(Error::IntegrityFailed)?;
        let root_revision = previous_root.checked_add(1).ok_or(Error::InvalidInput)?;
        let claim = request_claims::prepare_historical_checkpoint(
            &tx,
            &self.key,
            freeze.manifest.epoch,
            publication,
        )?;
        let item_digest = hex::encode(Sha256::digest(serde_json::to_vec(&(
            "ordinary-archive-source-validation-item/v1",
            &source,
        ))?));
        let mapping_digest = hex::encode(Sha256::digest(serde_json::to_vec(&(
            "ordinary-archive-source-validation-progress/v1",
            &progress,
        ))?));
        let mut record = BodyCheckpoint {
            format: INDEXED_RECORD_FORMAT,
            publication_id: publication,
            root_revision,
            progress: body,
            source,
            item_ordinal: 0,
            item_digest,
            mapping_digest,
            project_id: None,
            originating_request_id: None,
            binding_digest: None,
            quarantine: None,
            validation: Some(progress.clone()),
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
            publication,
            revision.checked_add(1).ok_or(Error::InvalidInput)?,
        )?;
        // No body store or project content is needed for this metadata-only
        // validation step. It still shares the same guarded atomic engine.
        let batch = HistoricalBatch::empty();
        batch.apply(
            &tx,
            &self.key,
            publication,
            revision,
            &value,
            identity_revision,
            &identity_value,
            &[],
            &claim,
            &mut observer,
        )?;
        observer(observation::CommitBoundary::BeforeCommit)?;
        tx.commit()?;
        observer(observation::CommitBoundary::Committed)?;
        Ok(progress)
    }
}

#[cfg(test)]
#[path = "ordinary_archive_migration_validation_tests.rs"]
mod tests;
