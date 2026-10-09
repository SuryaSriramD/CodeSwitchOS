//! Retained metadata-only observations for every original source revision.
//! They preserve exactly which legacy bytes/fingerprint were observed, without
//! asserting that uninventoried legacy commits were authentic before the scan.
use super::*;
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Observation {
    format: u32,
    manifest_digest: String,
    source: ArchiveSourceReceipt,
    mac: String,
}
fn key(
    freeze: &ArchiveMigrationFreeze,
    namespace: SourceNamespace,
    revision: u64,
) -> Result<String> {
    let (label, through) = match namespace {
        SourceNamespace::Journal => ("journal", freeze.manifest.journal.through_revision),
        SourceNamespace::OutboxStages => ("outbox", freeze.manifest.outbox_stages.through_revision),
    };
    if revision == 0 || revision > through {
        return Err(Error::InvalidInput);
    }
    Ok(format!(
        "{NAMESPACE}migration-source.{}.{label}.{revision}",
        freeze.manifest.epoch
    ))
}
fn mac(key_material: &[u8; 32], value: &Observation) -> Result<Hmac<Sha256>> {
    let mut mac =
        <Hmac<Sha256> as Mac>::new_from_slice(key_material).map_err(|_| Error::IntegrityFailed)?;
    mac.update(b"CodeSwitchOS/ordinary-archive/source-observation/v1\0");
    mac.update(&serde_json::to_vec(&(
        value.format,
        &value.manifest_digest,
        &value.source,
    ))?);
    Ok(mac)
}
pub(super) fn read(
    c: &Connection,
    key_material: &[u8; 32],
    freeze: &ArchiveMigrationFreeze,
    namespace: SourceNamespace,
    revision: u64,
) -> Result<Option<ArchiveSourceReceipt>> {
    let key = key(freeze, namespace, revision)?;
    let Some(proof) = inventory::authenticated_latest_projection_in(c, &key)? else {
        return Ok(None);
    };
    if proof.result.revision != 1
        || proof.ownership != application().ownership
        || !inventory::metadata_only_attribution_in(
            c,
            InventoryRecordKind::Command,
            &proof.command_id,
        )?
    {
        return Err(Error::IntegrityFailed);
    }
    let value: Observation = serde_json::from_value(proof.projection)?;
    if value.format != INDEXED_RECORD_FORMAT
        || value.manifest_digest != freeze.manifest.digest()?
        || value.source.namespace != namespace
        || value.source.revision != revision
        || !hash(&value.mac)
    {
        return Err(Error::IntegrityFailed);
    }
    mac(key_material, &value)?
        .verify_slice(&hex::decode(&value.mac).map_err(|_| Error::IntegrityFailed)?)
        .map_err(|_| Error::IntegrityFailed)?;
    Ok(Some(value.source))
}
pub(super) struct PreparedObservation {
    key: String,
    command: String,
    value: Value,
    inventory: CommitInventory,
}
impl PreparedObservation {
    pub(super) fn new(
        c: &Connection,
        key_material: &[u8; 32],
        freeze: &ArchiveMigrationFreeze,
        source: &ArchiveSourceReceipt,
        command: Uuid,
    ) -> Result<Self> {
        if command.is_nil() {
            return Err(Error::InvalidInput);
        }
        let key = key(freeze, source.namespace, source.revision)?;
        if read(c, key_material, freeze, source.namespace, source.revision)?.is_some() {
            return Err(Error::IntegrityFailed);
        }
        let mut record = Observation {
            format: INDEXED_RECORD_FORMAT,
            manifest_digest: freeze.manifest.digest()?,
            source: source.clone(),
            mac: String::new(),
        };
        record.mac = hex::encode(mac(key_material, &record)?.finalize().into_bytes());
        let owner = application();
        Ok(Self {
            key,
            command: command.to_string(),
            value: serde_json::to_value(record)?,
            inventory: CommitInventory {
                primary: owner.clone(),
                command: owner,
                companions: Default::default(),
                events: vec![],
            },
        })
    }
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
    pub(super) fn commit_bytes(&self) -> Result<usize> {
        Ok(self.prepared()?.commit_bytes)
    }
    pub(super) fn apply(
        &self,
        tx: &rusqlite::Transaction<'_>,
        key: &[u8; 32],
        observer: &mut impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<()> {
        if self.prepared()?.apply(tx, key, observer)?.duplicate {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
    pub(super) fn authenticate(&self, c: &Connection, key: &[u8; 32]) -> Result<()> {
        commit_engine::execution_receipts::authenticate_guarded_witness(c, key, &self.prepared()?)
    }
}

pub(super) fn authenticate_original(
    c: &Connection,
    key_material: &[u8; 32],
    freeze: &ArchiveMigrationFreeze,
    source: &ArchiveSourceReceipt,
) -> Result<()> {
    if read(c, key_material, freeze, source.namespace, source.revision)?.as_ref() != Some(source) {
        return Err(Error::IntegrityFailed);
    }
    let name = key(freeze, source.namespace, source.revision)?;
    let proof =
        inventory::authenticated_latest_projection_in(c, &name)?.ok_or(Error::IntegrityFailed)?;
    let owner = application();
    PreparedObservation {
        key: name,
        command: proof.command_id,
        value: proof.projection,
        inventory: CommitInventory {
            primary: owner.clone(),
            command: owner,
            companions: Default::default(),
            events: vec![],
        },
    }
    .authenticate(c, key_material)
}

impl Store {
    /// Reopens exactly a retained observation from the identity pass. A missing
    /// observation is unavailable, never a new source, request, or Fresh permit.
    pub fn open_observed_archive_migration_source(
        &self,
        dispatch: &DispatchGuard<'_>,
        namespace: SourceNamespace,
        revision: u64,
    ) -> Result<ArchiveSourceProof> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let freeze = super::read(&tx, &self.key)?.ok_or(Error::RequestClaimArchiveUnavailable)?;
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
        let source = read(&tx, &self.key, &freeze, namespace, revision)?
            .ok_or(Error::RequestClaimArchiveUnavailable)?;
        let proof = sources::capture_in(&tx, &self.key, namespace, &source.command_id, revision)?;
        if proof.receipt() != &source {
            return Err(Error::IntegrityFailed);
        }
        tx.commit()?;
        Ok(proof)
    }
}
