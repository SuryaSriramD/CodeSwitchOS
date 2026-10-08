//! Reopen every frozen original revision once for the compatibility census.
//! This is bounded migration inspection, not the live paged history reader.
use super::*;
#[derive(Serialize)]
pub(in crate::ordinary_archive) struct FrozenDomainItem {
    pub(in crate::ordinary_archive) kind: ArchiveMigrationItemKind,
    pub(in crate::ordinary_archive) locator: ArchiveLegacyDomainSource,
    pub(in crate::ordinary_archive) body: BlobRef,
}
#[derive(Serialize)]
pub(in crate::ordinary_archive) struct FrozenDomainSources {
    pub(in crate::ordinary_archive) freeze: ArchiveMigrationFreeze,
    pub(in crate::ordinary_archive) receipts: Vec<ArchiveSourceReceipt>,
    pub(in crate::ordinary_archive) domains: Vec<FrozenDomainItem>,
    pub(in crate::ordinary_archive) source_chain: String,
}
pub(in crate::ordinary_archive) fn capture(
    c: &Connection,
    key: &[u8; 32],
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<FrozenDomainSources> {
    let freeze = super::read(c, key)?.ok_or(Error::RequestClaimArchiveUnavailable)?;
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
    let (_, progress) = identities::read_checkpoint(c, key, &freeze)?;
    if !progress.identity_scan_complete {
        return Err(Error::RequestClaimArchiveUnavailable);
    }
    let manifest = freeze.manifest.digest()?;
    let mut result = FrozenDomainSources {
        freeze: freeze.clone(),
        receipts: vec![],
        domains: vec![],
        source_chain: identities::initial(&freeze)?.observed_source_chain,
    };
    for (namespace, through) in [
        (
            SourceNamespace::Journal,
            freeze.manifest.journal.through_revision,
        ),
        (
            SourceNamespace::OutboxStages,
            freeze.manifest.outbox_stages.through_revision,
        ),
    ] {
        if through > 4096 {
            return Err(Error::InvalidInput);
        }
        for revision in 1..=through {
            let source = observations::read(c, key, &freeze, namespace, revision)?
                .ok_or(Error::IntegrityFailed)?;
            charge(usize::try_from(source.serialized_bytes).map_err(|_| Error::InvalidInput)?)?;
            let proof = sources::capture_in(c, key, namespace, &source.command_id, revision)?;
            if proof.receipt() != &source {
                return Err(Error::IntegrityFailed);
            }
            let value = sources::json_in(c, key, &proof)?;
            if namespace == SourceNamespace::Journal {
                let index = source_owner::index(&value)?;
                if index.locators.len() > 4096 {
                    return Err(Error::InvalidInput);
                }
                for (ordinal, locator) in index.locators.iter().enumerate() {
                    charge(serde_json::to_vec(locator)?.len())?;
                    if let ArchiveMigrationItemLocator::Domain { map_key, .. } = locator {
                        let selected = items::select_at(
                            &value,
                            &manifest,
                            locator.clone(),
                            index.locators.len() as u64,
                            Some(&index.turn_owners),
                        )?;
                        let body = selected.canonical_body.ok_or(Error::IntegrityFailed)?;
                        charge(body.len())?;
                        result.domains.push(FrozenDomainItem {
                            kind: selected.kind,
                            locator: ArchiveLegacyDomainSource {
                                manifest_digest: manifest.clone(),
                                source: source.clone(),
                                item_ordinal: ordinal as u64,
                                original_key: map_key.clone(),
                            },
                            body: BlobRef {
                                hash: hex::encode(Sha256::digest(&body)),
                                size: body.len() as u64,
                            },
                        });
                    }
                }
            }
            result.source_chain = hex::encode(Sha256::digest(serde_json::to_vec(&(
                "ordinary-archive-source-observation-v1",
                &result.source_chain,
                &source,
            ))?));
            result.receipts.push(source);
        }
    }
    if result.receipts.len() as u64 != progress.observed_sources
        || result.source_chain != progress.observed_source_chain
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(result)
}
