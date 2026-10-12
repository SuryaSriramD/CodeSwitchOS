//! Frozen migration observations. Initialization reserves no request and grants
//! no admission; complete mapping/coverage and native cutover remain separate.
use super::*;
use hmac::{Hmac, Mac};
#[path = "ordinary_archive_migration_identities.rs"]
pub(super) mod identities;
pub use identities::*;
#[path = "ordinary_archive_migration_items.rs"]
pub(super) mod items;
#[path = "ordinary_archive_migration_observations.rs"]
mod observations;
pub use items::*;
#[path = "ordinary_archive_migration_bodies.rs"]
pub(super) mod bodies;
pub use bodies::*;
#[path = "ordinary_archive_migration_source_owner.rs"]
pub(super) mod source_owner;
pub use source_owner::*;

#[path = "ordinary_archive_domain_accounting_sources.rs"]
pub(in crate::ordinary_archive) mod domain_accounting_sources;

#[path = "ordinary_archive_fresh_bootstrap.rs"]
mod fresh_bootstrap;
#[cfg(unix)]
pub(crate) use fresh_bootstrap::from_creation as fresh_bootstrap_from_creation;
pub use fresh_bootstrap::*;

const STATE_KEY: &str = "ordinary.archive.v1.migration-current";
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveMigrationFreeze {
    pub manifest: MigrationManifest,
    pub journal_original: Option<ArchiveSourceReceipt>,
    pub outbox_original: Option<ArchiveSourceReceipt>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FrozenRecord {
    format: u32,
    freeze: ArchiveMigrationFreeze,
    mac: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fresh_bootstrap: Option<fresh_bootstrap::Descriptor>,
}
fn application() -> InventoryAttribution {
    InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    }
}
fn mac(key: &[u8; 32], freeze: &ArchiveMigrationFreeze) -> Result<Hmac<Sha256>> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
    mac.update(b"CodeSwitchOS/ordinary-archive/frozen-sources/v1\0");
    mac.update(&serde_json::to_vec(freeze)?);
    Ok(mac)
}
fn read(c: &Connection, key: &[u8; 32]) -> Result<Option<ArchiveMigrationFreeze>> {
    let Some(proof) = inventory::authenticated_latest_projection_in(c, STATE_KEY)? else {
        return if request_claims::historical_root_epoch(c, key)?.is_none() {
            Ok(None)
        } else {
            Err(Error::IntegrityFailed)
        };
    };
    if proof.ownership != application().ownership
        || proof.result.revision != 1
        || !inventory::metadata_only_attribution_in(
            c,
            InventoryRecordKind::Command,
            &proof.command_id,
        )?
    {
        return Err(Error::IntegrityFailed);
    }
    let value: FrozenRecord = serde_json::from_value(proof.projection)?;
    value.freeze.manifest.validate()?;
    if value.format != INDEXED_RECORD_FORMAT || !hash(&value.mac) {
        return Err(Error::IntegrityFailed);
    }
    mac(key, &value.freeze)?
        .verify_slice(&hex::decode(value.mac).map_err(|_| Error::IntegrityFailed)?)
        .map_err(|_| Error::IntegrityFailed)?;
    if let Some(descriptor) = &value.fresh_bootstrap {
        descriptor.authenticate(key, &value.freeze)?;
    }
    if request_claims::historical_root_epoch(c, key)? != Some(value.freeze.manifest.epoch) {
        return Err(Error::IntegrityFailed);
    }
    Ok(Some(value.freeze))
}
/// Common commit-engine fence; no service or generic companion writer can
/// advance a legacy source after the freeze. Unrelated keys pay no read cost.
pub(crate) fn guard_legacy_writes<'a>(
    c: &Connection,
    key: &[u8; 32],
    mut writes: impl Iterator<Item = &'a str>,
) -> Result<()> {
    if !writes.any(|name| {
        name == SourceNamespace::Journal.key() || name == SourceNamespace::OutboxStages.key()
    }) {
        return Ok(());
    }
    // read also authenticates retained root authority when the mutable freeze
    // is absent. Missing or corrupt state never means implicitly unfrozen.
    if read(c, key)?.is_some() {
        return Err(Error::LegacyArchiveSourceFrozen);
    }
    Ok(())
}

fn latest_source(c: &Connection, namespace: SourceNamespace) -> Result<Option<(String, u64)>> {
    let head: Option<u64> = c
        .query_row(
            "SELECT revision FROM projections WHERE projection_key=?1",
            [namespace.key()],
            |r| r.get(0),
        )
        .optional()?;
    let originals = {
        let mut q=c.prepare("SELECT command_id,CAST(json_extract(result_json,'$.revision') AS INTEGER),json_type(result_json,'$.revision') FROM commands INDEXED BY commands_projection_revision WHERE projection_key=?1 ORDER BY CAST(json_extract(result_json,'$.revision') AS INTEGER) DESC LIMIT 2")?;
        let rows = q.query_map([namespace.key()], |r| {
            Ok((
                text(r, 0, 256)?,
                r.get::<_, Option<u64>>(1)?,
                text(r, 2, 16)?,
            ))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    if originals.len() == 2 && originals[0].1 == originals[1].1 {
        return Err(Error::IntegrityFailed);
    }
    let original = originals.into_iter().next();
    match (head, original) {
        (None, None) => {
            let retained:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1)",[namespace.key()],|r|r.get(0))?;
            if retained {
                return Err(Error::IntegrityFailed);
            }
            Ok(None)
        }
        (Some(head), Some((id, Some(revision), kind)))
            if revision > 0 && revision == head && kind == "integer" =>
        {
            Ok(Some((id, revision)))
        }
        _ => Err(Error::IntegrityFailed),
    }
}
fn verify_head(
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
    let bytes: u64 = c.query_row(
        "SELECT length(CAST(value_json AS BLOB)) FROM projections WHERE projection_key=?1",
        [namespace.key()],
        |r| r.get(0),
    )?;
    if bytes != source.serialized_bytes || bytes > MAX_LEGACY_JOURNAL_SOURCE_BYTES {
        return Err(Error::IntegrityFailed);
    }
    let mut digest = Sha256::new();
    let mut offset = 0usize;
    while offset < bytes as usize {
        let part:Vec<u8>=c.query_row("SELECT substr(CAST(value_json AS BLOB),?2,?3) FROM projections WHERE projection_key=?1",params![namespace.key(),offset+1,ARCHIVE_SOURCE_SEGMENT_BYTES],|r|r.get(0))?;
        if part.is_empty() || part.len() > ARCHIVE_SOURCE_SEGMENT_BYTES {
            return Err(Error::IntegrityFailed);
        }
        offset += part.len();
        digest.update(part);
    }
    if offset != bytes as usize || hex::encode(digest.finalize()) != source.raw_json_sha256 {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
fn frozen(namespace: SourceNamespace, source: Option<&ArchiveSourceReceipt>) -> FrozenSource {
    FrozenSource {
        namespace,
        through_revision: source.map_or(0, |s| s.revision),
        last_command_id: source.map(|s| s.command_id.clone()),
        last_projection_digest: source.map(|s| s.raw_json_sha256.clone()),
    }
}
fn text(row: &rusqlite::Row<'_>, column: usize, max: usize) -> rusqlite::Result<String> {
    let value = row
        .get_ref(column)?
        .as_str()
        .map_err(|_| rusqlite::Error::InvalidQuery)?;
    if value.len() > max {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(value.to_owned())
}
impl Store {
    /// The native caller supplies its validated complete legacy-import summary
    /// and independent evidence-backfill boundary. Their declaration is recorded
    /// explicitly; this freeze does not assert item coverage or enable Fresh.
    pub fn begin_archive_migration(
        &self,
        dispatch: &DispatchGuard<'_>,
        legacy_import_digest: &str,
        evidence_backfill_through_journal_revision: u64,
    ) -> Result<ArchiveMigrationFreeze> {
        self.begin_archive_migration_observed(
            dispatch,
            legacy_import_digest,
            evidence_backfill_through_journal_revision,
            |_| Ok(()),
        )
    }
    fn begin_archive_migration_observed(
        &self,
        dispatch: &DispatchGuard<'_>,
        legacy_import_digest: &str,
        evidence_backfill_through_journal_revision: u64,
        mut observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<ArchiveMigrationFreeze> {
        self.dispatch_gate.validate(dispatch)?;
        if !hash(legacy_import_digest) {
            return Err(Error::InvalidInput);
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        observer(observation::CommitBoundary::TransactionOpened)?;
        if let Some(existing) = read(&tx, &self.key)? {
            if existing.manifest.legacy_import_digest != legacy_import_digest
                || existing.manifest.evidence_backfill_through_journal_revision
                    != evidence_backfill_through_journal_revision
            {
                return Err(Error::IdempotencyConflict);
            }
            verify_head(
                &tx,
                existing.journal_original.as_ref(),
                SourceNamespace::Journal,
            )?;
            verify_head(
                &tx,
                existing.outbox_original.as_ref(),
                SourceNamespace::OutboxStages,
            )?;
            tx.commit()?;
            return Ok(existing);
        }
        match publication::activation(&tx) {
            Err(Error::RequestClaimArchiveUnavailable) => {}
            Err(error) => return Err(error),
            Ok(_) => return Err(Error::InvalidInput),
        }
        let mut sources = Vec::new();
        for namespace in [SourceNamespace::Journal, SourceNamespace::OutboxStages] {
            let source = latest_source(&tx, namespace)?
                .map(|(id, revision)| {
                    sources::capture_in(&tx, &self.key, namespace, &id, revision)
                        .map(|proof| proof.receipt().clone())
                })
                .transpose()?;
            sources.push(source);
        }
        let outbox_original = sources.pop().ok_or(Error::IntegrityFailed)?;
        let journal_original = sources.pop().ok_or(Error::IntegrityFailed)?;
        let manifest = MigrationManifest {
            format: FORMAT,
            epoch: Uuid::new_v4(),
            restore_policy: RestorePolicy::HistoricalOnlyUntilNativeFreshness,
            journal: frozen(SourceNamespace::Journal, journal_original.as_ref()),
            outbox_stages: frozen(SourceNamespace::OutboxStages, outbox_original.as_ref()),
            evidence_backfill_through_journal_revision,
            legacy_import_digest: legacy_import_digest.to_owned(),
        };
        manifest.validate()?;
        let freeze = ArchiveMigrationFreeze {
            manifest,
            journal_original,
            outbox_original,
        };
        let record = FrozenRecord {
            format: INDEXED_RECORD_FORMAT,
            mac: hex::encode(mac(&self.key, &freeze)?.finalize().into_bytes()),
            freeze: freeze.clone(),
            fresh_bootstrap: None,
        };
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
        let command = Uuid::new_v4();
        let genesis = request_claims::prepare_historical_genesis(
            &tx,
            &self.key,
            freeze.manifest.epoch,
            command,
        )?;
        let events = [genesis.event()?];
        let owner = application();
        let inventory = CommitInventory {
            primary: owner.clone(),
            command: owner.clone(),
            companions: Default::default(),
            events: vec![owner],
        };
        let value = serde_json::to_value(record)?;
        let command = command.to_string();
        let guards = [
            ProjectionGuard {
                key: SourceNamespace::Journal.key().into(),
                expected_revision: freeze.manifest.journal.through_revision,
            },
            ProjectionGuard {
                key: SourceNamespace::OutboxStages.key().into(),
                expected_revision: freeze.manifest.outbox_stages.through_revision,
            },
        ];
        let prepared = commit_engine::PreparedCommit::new(
            STATE_KEY,
            0,
            &command,
            &value,
            &events,
            &[],
            &guards,
            Some(&inventory),
            4096,
        )?;
        let receipt = prepared.apply(&tx, &self.key, &mut observer)?;
        if receipt.duplicate {
            return Err(Error::IntegrityFailed);
        }
        genesis.publish(&tx, &receipt)?;
        observer(observation::CommitBoundary::BeforeCommit)?;
        tx.commit()?;
        observer(observation::CommitBoundary::Committed)?;
        Ok(freeze)
    }
    pub fn read_archive_migration_freeze(
        &self,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<Option<ArchiveMigrationFreeze>> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let state = read(&tx, &self.key)?;
        if let Some(state) = &state {
            verify_head(
                &tx,
                state.journal_original.as_ref(),
                SourceNamespace::Journal,
            )?;
            verify_head(
                &tx,
                state.outbox_original.as_ref(),
                SourceNamespace::OutboxStages,
            )?;
        }
        tx.commit()?;
        Ok(state)
    }
}

#[cfg(test)]
#[path = "ordinary_archive_migration_fence_tests.rs"]
mod fence_tests;

#[path = "ordinary_archive_census_run.rs"]
mod census;
pub use census::{
    ArchiveSourceCensusPhase, ArchiveSourceCensusProgress, ArchiveSourceCensusRun,
    ArchiveSourceCensusStep,
};
