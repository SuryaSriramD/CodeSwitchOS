//! The closed fresh recipe uses the existing metadata publishers with fixed
//! original identities. Both controls share one outer transaction; this does
//! not write activation, content records or live request authority.
use super::*;
fn validation_record(
    key: &[u8; 32],
    freeze: &ArchiveMigrationFreeze,
    publication: Uuid,
) -> Result<BodyCheckpoint> {
    if freeze.journal_original.is_some()
        || freeze.outbox_original.is_some()
        || freeze.manifest.journal.through_revision != 0
        || freeze.manifest.outbox_stages.through_revision != 0
    {
        return Err(Error::IntegrityFailed);
    }
    let identity = identities::initial(freeze)?;
    let body = ArchiveBodyMigrationProgress {
        manifest_digest: freeze.manifest.digest()?,
        journal_after_revision: 0,
        next_item: 0,
        visited_items: 0,
        copied_records: 0,
        quarantined_items: 0,
        source_item_scan_complete: true,
    };
    let progress = ArchiveSourceValidationProgress {
        manifest_digest: body.manifest_digest.clone(),
        body_coverage_digest: hex::encode(Sha256::digest(serde_json::to_vec(&(
            "ordinary-archive-body-coverage/v1",
            &body,
        ))?)),
        journal_after_revision: 0,
        outbox_after_revision: 0,
        validated_sources: 0,
        source_chain: identity.observed_source_chain,
        validated_journal_items: 0,
        unresolved_quarantines: 0,
        sources_complete: true,
    };
    let source: Option<ArchiveSourceReceipt> = None;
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
        root_revision: 2,
        progress: body,
        source,
        item_ordinal: 0,
        item_digest,
        mapping_digest,
        project_id: None,
        originating_request_id: None,
        binding_digest: None,
        quarantine: None,
        validation: Some(progress),
        accounting: None,
        resolution: None,
        activation: None,
        mac: String::new(),
    };
    record.mac = hex::encode(checkpoint_mac(key, &record)?.finalize().into_bytes());
    Ok(record)
}
pub(in crate::ordinary_archive::migration) fn verify_fresh_empty(
    c: &Connection,
    key: &[u8; 32],
    freeze: &ArchiveMigrationFreeze,
    validation: Uuid,
    accounting: Uuid,
) -> Result<()> {
    let expected_validation = validation_record(key, freeze, validation)?;
    let expected_accounting =
        blockers::fresh_empty_record(validation_record(key, freeze, validation)?, accounting, key)?;
    for (id, revision, expected) in [
        (validation, 1, expected_validation),
        (accounting, 2, expected_accounting),
    ] {
        let (proof, _) = original(c, key, id)?.ok_or(Error::IntegrityFailed)?;
        if proof.result.revision != revision || proof.projection != serde_json::to_value(expected)?
        {
            return Err(Error::IntegrityFailed);
        }
    }
    let (revision, body, identity_revision, identity) = current(c, key, freeze)?;
    if revision != 2
        || identity_revision != 2
        || identity != identities::initial(freeze)?
        || body != validation_record(key, freeze, validation)?.progress
        || request_claims::historical_root_state(c, key)?
            != Some((freeze.manifest.epoch, 3, accounting.to_string()))
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
pub(in crate::ordinary_archive::migration) fn publish_fresh_empty(
    tx: &rusqlite::Transaction<'_>,
    key: &[u8; 32],
    freeze: &ArchiveMigrationFreeze,
    validation: Uuid,
    accounting: Uuid,
    observer: &mut impl FnMut(observation::CommitBoundary) -> Result<()>,
) -> Result<()> {
    if validation.is_nil() || accounting.is_nil() || validation == accounting {
        return Err(Error::InvalidInput);
    }
    let (revision, _, identity_revision, _) = current(tx, key, freeze).inspect_err(|_error| {
        #[cfg(test)]
        eprintln!("fresh metadata initial current: {_error:?}");
    })?;
    if revision != 0 || identity_revision != 0 {
        return Err(Error::IntegrityFailed);
    }
    if !validation::publish_validation_in(tx, key, Some(validation), observer)
        .inspect_err(|_error| {
            #[cfg(test)]
            eprintln!("fresh metadata validation publication: {_error:?}");
        })?
        .0
        .sources_complete
        || !blockers::publish_accounting_in(tx, key, Some(accounting), observer)
            .inspect_err(|_error| {
                #[cfg(test)]
                eprintln!("fresh metadata accounting publication: {_error:?}");
            })?
            .0
            .complete
    {
        return Err(Error::IntegrityFailed);
    }
    verify_fresh_empty(tx, key, freeze, validation, accounting).inspect_err(|_error| {
        #[cfg(test)]
        eprintln!("fresh metadata exact controls: {_error:?}");
    })
}
