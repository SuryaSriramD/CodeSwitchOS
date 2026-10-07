//! Segmented migration reads of retained original sources. A newly sealed
//! observation is not retroactive inventory and never grants native freshness.
use super::*;
use hmac::{Hmac, Mac};

pub const ARCHIVE_SOURCE_SEGMENT_BYTES: usize = 512 * 1024;
pub const MAX_LEGACY_JOURNAL_SOURCE_BYTES: u64 = 16 * 1024 * 1024;
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ArchiveSourceAuthority {
    ObservedLegacyReceipt,
    InventoriedOriginal,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveSourceReceipt {
    pub namespace: SourceNamespace,
    pub command_id: String,
    pub revision: u64,
    pub serialized_bytes: u64,
    /// Digest of exact original UTF-8 JSON bytes, before any native DTO mapping.
    pub raw_json_sha256: String,
    pub observed_request_hash: String,
    pub authority: ArchiveSourceAuthority,
}
/// Native in-memory observation, not renderer input, activation, or source-range
/// coverage. Reopening a source after restart must match the saved keyed freeze.
pub struct ArchiveSourceProof {
    receipt: ArchiveSourceReceipt,
    segment_hashes: Vec<String>,
    mac: Vec<u8>,
}
impl ArchiveSourceProof {
    pub fn receipt(&self) -> &ArchiveSourceReceipt {
        &self.receipt
    }
    pub fn segment_count(&self) -> usize {
        self.segment_hashes.len()
    }
}
#[derive(Debug)]
pub struct ArchiveSourceSegment {
    pub index: usize,
    pub offset: u64,
    pub bytes: Vec<u8>,
    pub complete: bool,
}
#[derive(PartialEq, Eq)]
struct Header {
    revision: u64,
    bytes: u64,
    request_hash: String,
}
fn header(c: &Connection, namespace: SourceNamespace, id: &str, revision: u64) -> Result<Header> {
    validate_id(id)?;
    if revision == 0 || revision > i64::MAX as u64 {
        return Err(Error::InvalidInput);
    }
    let (key,request_hash,result,bytes)=c.query_row("SELECT projection_key,request_hash,result_json,length(CAST(projection_json AS BLOB)) FROM commands WHERE command_id=?1",[id],|r|Ok((text(r,0,256)?,text(r,1,64)?,text(r,2,1024)?,r.get::<_,u64>(3)?))).optional()?.ok_or(Error::IntegrityFailed)?;
    let result: CommitResult = serde_json::from_str(&result)?;
    let limit = match namespace {
        SourceNamespace::Journal => MAX_LEGACY_JOURNAL_SOURCE_BYTES,
        SourceNamespace::OutboxStages => 1024 * 1024,
    };
    if key != namespace.key()
        || !hash(&request_hash)
        || result.revision != revision
        || result.duplicate
        || result.first_sequence.is_some()
        || result.last_sequence.is_some()
        || bytes == 0
        || bytes > limit
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(Header {
        revision,
        bytes,
        request_hash,
    })
}
fn segment(c: &Connection, id: &str, index: usize) -> Result<Vec<u8>> {
    let start = index
        .checked_mul(ARCHIVE_SOURCE_SEGMENT_BYTES)
        .and_then(|n| n.checked_add(1))
        .ok_or(Error::InvalidInput)?;
    let bytes: Vec<u8> = c
        .query_row(
            "SELECT substr(CAST(projection_json AS BLOB),?2,?3) FROM commands WHERE command_id=?1",
            params![id, start, ARCHIVE_SOURCE_SEGMENT_BYTES],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Error::IntegrityFailed)?;
    if bytes.is_empty() || bytes.len() > ARCHIVE_SOURCE_SEGMENT_BYTES {
        return Err(Error::IntegrityFailed);
    }
    Ok(bytes)
}
fn source_mac(
    key: &[u8; 32],
    receipt: &ArchiveSourceReceipt,
    hashes: &[String],
) -> Result<Hmac<Sha256>> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
    mac.update(b"CodeSwitchOS/ordinary-archive/observed-source/v1\0");
    mac.update(&serde_json::to_vec(&(receipt, hashes))?);
    Ok(mac)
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
pub(super) fn capture_in(
    c: &Connection,
    key: &[u8; 32],
    namespace: SourceNamespace,
    command_id: &str,
    revision: u64,
) -> Result<ArchiveSourceProof> {
    let header = header(c, namespace, command_id, revision)?;
    let authority = match namespace {
        SourceNamespace::Journal => ArchiveSourceAuthority::ObservedLegacyReceipt,
        SourceNamespace::OutboxStages => {
            let original =
                inventory::authenticated_command_projection_in(c, namespace.key(), command_id)?
                    .ok_or(Error::IntegrityFailed)?;
            if original.result.revision != revision
                || original.ownership
                    != (InventoryOwnership {
                        application: true,
                        projects: vec![],
                    })
            {
                return Err(Error::IntegrityFailed);
            }
            ArchiveSourceAuthority::InventoriedOriginal
        }
    };
    let count = usize::try_from(header.bytes)
        .map_err(|_| Error::IntegrityFailed)?
        .div_ceil(ARCHIVE_SOURCE_SEGMENT_BYTES);
    let mut whole = Sha256::new();
    let mut hashes = Vec::with_capacity(count);
    let mut read = 0u64;
    for index in 0..count {
        let bytes = segment(c, command_id, index)?;
        read += bytes.len() as u64;
        whole.update(&bytes);
        hashes.push(hex::encode(Sha256::digest(&bytes)));
    }
    if read != header.bytes {
        return Err(Error::IntegrityFailed);
    }
    let receipt = ArchiveSourceReceipt {
        namespace,
        command_id: command_id.to_owned(),
        revision,
        serialized_bytes: header.bytes,
        raw_json_sha256: hex::encode(whole.finalize()),
        observed_request_hash: header.request_hash,
        authority,
    };
    let mac = source_mac(key, &receipt, &hashes)?
        .finalize()
        .into_bytes()
        .to_vec();
    Ok(ArchiveSourceProof {
        receipt,
        segment_hashes: hashes,
        mac,
    })
}
/// Checks immutable locator/fingerprint metadata without rereading source bytes.
/// Only a sealed in-memory source owner may use this between full byte checks.
pub(super) fn receipt_metadata_in(c: &Connection, receipt: &ArchiveSourceReceipt) -> Result<()> {
    let actual = header(c, receipt.namespace, &receipt.command_id, receipt.revision)?;
    if actual.bytes != receipt.serialized_bytes
        || actual.request_hash != receipt.observed_request_hash
    {
        return Err(Error::IntegrityFailed);
    }
    let authority = match receipt.namespace {
        SourceNamespace::Journal => ArchiveSourceAuthority::ObservedLegacyReceipt,
        SourceNamespace::OutboxStages => ArchiveSourceAuthority::InventoriedOriginal,
    };
    if receipt.authority != authority {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
/// Reassembles just one bounded original source in the caller's transaction.
/// This is migration input, never a reconstructed active whole-history journal.
pub(super) fn json_in(c: &Connection, key: &[u8; 32], proof: &ArchiveSourceProof) -> Result<Value> {
    source_mac(key, &proof.receipt, &proof.segment_hashes)?
        .verify_slice(&proof.mac)
        .map_err(|_| Error::IntegrityFailed)?;
    let mut bytes = Vec::with_capacity(proof.receipt.serialized_bytes as usize);
    for (index, digest) in proof.segment_hashes.iter().enumerate() {
        let part = segment(c, &proof.receipt.command_id, index)?;
        if hex::encode(Sha256::digest(&part)) != *digest {
            return Err(Error::IntegrityFailed);
        }
        bytes.extend(part);
    }
    if bytes.len() as u64 != proof.receipt.serialized_bytes
        || hex::encode(Sha256::digest(&bytes)) != proof.receipt.raw_json_sha256
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(serde_json::from_slice(&bytes)?)
}

impl Store {
    /// Sources are a fixed native namespace allowlist. This does not establish
    /// freeze watermarks or complete coverage; the migration checkpoint must do
    /// so before accepting any parsed source items or activation readiness.
    pub fn open_archive_migration_source(
        &self,
        dispatch: &DispatchGuard<'_>,
        namespace: SourceNamespace,
        command_id: &str,
        revision: u64,
    ) -> Result<ArchiveSourceProof> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let proof = capture_in(&tx, &self.key, namespace, command_id, revision)?;
        tx.commit()?;
        Ok(proof)
    }

    pub fn read_archive_migration_source_segment(
        &self,
        dispatch: &DispatchGuard<'_>,
        proof: &ArchiveSourceProof,
        index: usize,
    ) -> Result<ArchiveSourceSegment> {
        self.dispatch_gate.validate(dispatch)?;
        if index >= proof.segment_hashes.len()
            || proof.segment_hashes.len()
                > MAX_LEGACY_JOURNAL_SOURCE_BYTES as usize / ARCHIVE_SOURCE_SEGMENT_BYTES
        {
            return Err(Error::InvalidInput);
        }
        source_mac(&self.key, &proof.receipt, &proof.segment_hashes)?
            .verify_slice(&proof.mac)
            .map_err(|_| Error::IntegrityFailed)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let header = header(
            &tx,
            proof.receipt.namespace,
            &proof.receipt.command_id,
            proof.receipt.revision,
        )?;
        if proof.receipt.authority == ArchiveSourceAuthority::InventoriedOriginal {
            let original = inventory::authenticated_command_projection_in(
                &tx,
                proof.receipt.namespace.key(),
                &proof.receipt.command_id,
            )?
            .ok_or(Error::IntegrityFailed)?;
            if original.result.revision != proof.receipt.revision
                || original.ownership
                    != (InventoryOwnership {
                        application: true,
                        projects: vec![],
                    })
            {
                return Err(Error::IntegrityFailed);
            }
        }
        if header.bytes != proof.receipt.serialized_bytes
            || header.request_hash != proof.receipt.observed_request_hash
        {
            return Err(Error::IntegrityFailed);
        }
        let bytes = segment(&tx, &proof.receipt.command_id, index)?;
        if hex::encode(Sha256::digest(&bytes)) != proof.segment_hashes[index] {
            return Err(Error::IntegrityFailed);
        }
        let offset = (index * ARCHIVE_SOURCE_SEGMENT_BYTES) as u64;
        let complete = index + 1 == proof.segment_hashes.len();
        if (complete && offset + bytes.len() as u64 != proof.receipt.serialized_bytes)
            || (!complete && bytes.len() != ARCHIVE_SOURCE_SEGMENT_BYTES)
        {
            return Err(Error::IntegrityFailed);
        }
        tx.commit()?;
        Ok(ArchiveSourceSegment {
            index,
            offset,
            bytes,
            complete,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const KEY: [u8; 32] = [37; 32];
    #[test]
    fn legitimate_large_legacy_source_is_segmented_without_claiming_original_inventory() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("source.db"), &KEY).unwrap();
        store
            .commit(
                SourceNamespace::Journal.key(),
                0,
                "direct-chat-journal:legacy",
                &json!({"conversations":[]}),
                &[],
            )
            .unwrap();
        // Fixture models already retained older bytes; no current write budget
        // is increased to manufacture the larger legacy input.
        let bytes = serde_json::to_vec(
            &json!({"conversations":[],"legacyPadding":"a".repeat(10*1024*1024)}),
        )
        .unwrap();
        {
            let c = store.lock().unwrap();
            let text = std::str::from_utf8(&bytes).unwrap();
            c.execute("UPDATE commands SET projection_json=?1 WHERE command_id='direct-chat-journal:legacy'",[text]).unwrap();
            c.execute(
                "UPDATE projections SET value_json=?1 WHERE projection_key=?2",
                params![text, SourceNamespace::Journal.key()],
            )
            .unwrap();
        }
        let gate = store.dispatch_guard().unwrap();
        let proof = store
            .open_archive_migration_source(
                &gate,
                SourceNamespace::Journal,
                "direct-chat-journal:legacy",
                1,
            )
            .unwrap();
        assert_eq!(
            proof.receipt().authority,
            ArchiveSourceAuthority::ObservedLegacyReceipt
        );
        assert_eq!(proof.receipt().serialized_bytes, bytes.len() as u64);
        assert_eq!(
            proof.receipt().raw_json_sha256,
            hex::encode(Sha256::digest(&bytes))
        );
        let mut actual = Vec::new();
        for index in 0..proof.segment_count() {
            let part = store
                .read_archive_migration_source_segment(&gate, &proof, index)
                .unwrap();
            assert!(part.bytes.len() <= ARCHIVE_SOURCE_SEGMENT_BYTES);
            assert_eq!(part.offset, actual.len() as u64);
            assert_eq!(part.complete, index + 1 == proof.segment_count());
            actual.extend(part.bytes);
        }
        assert_eq!(actual, bytes);
        assert!(matches!(
            store.read_archive_migration_source_segment(&gate, &proof, proof.segment_count()),
            Err(Error::InvalidInput)
        ));
    }
    #[test]
    fn source_segments_reject_changed_bytes_receipts_scope_and_foreign_store_keys() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("source.db"), &KEY).unwrap();
        store
            .commit(
                SourceNamespace::Journal.key(),
                0,
                "direct-chat-journal:legacy",
                &json!({"conversations":[],"body":"original"}),
                &[],
            )
            .unwrap();
        let gate = store.dispatch_guard().unwrap();
        let proof = store
            .open_archive_migration_source(
                &gate,
                SourceNamespace::Journal,
                "direct-chat-journal:legacy",
                1,
            )
            .unwrap();
        assert!(store
            .open_archive_migration_source(
                &gate,
                SourceNamespace::OutboxStages,
                "direct-chat-journal:legacy",
                1
            )
            .is_err());
        assert!(store
            .open_archive_migration_source(
                &gate,
                SourceNamespace::Journal,
                "direct-chat-journal:legacy",
                2
            )
            .is_err());
        {
            let c = store.lock().unwrap();
            c.execute("UPDATE commands SET projection_json=replace(projection_json,'original','modified') WHERE command_id='direct-chat-journal:legacy'",[]).unwrap();
        }
        assert!(matches!(
            store.read_archive_migration_source_segment(&gate, &proof, 0),
            Err(Error::IntegrityFailed)
        ));
        let other = Store::open(dir.path().join("other.db"), &[38; 32]).unwrap();
        let other_gate = other.dispatch_guard().unwrap();
        assert!(matches!(
            other.read_archive_migration_source_segment(&other_gate, &proof, 0),
            Err(Error::IntegrityFailed)
        ));
    }
    #[test]
    fn outbox_source_requires_exact_application_owned_original_inventory() {
        for inventoried in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let store = Store::open(dir.path().join("source.db"), &KEY).unwrap();
            let value = json!({"format":1,"historicalStage":"observation only"});
            if inventoried {
                let owner = InventoryAttribution {
                    ownership: InventoryOwnership {
                        application: true,
                        projects: vec![],
                    },
                    resources: vec![],
                };
                store
                    .commit_with_inventory(
                        SourceNamespace::OutboxStages.key(),
                        0,
                        "stage-original",
                        &value,
                        &[],
                        &[],
                        &[],
                        &CommitInventory {
                            primary: owner.clone(),
                            command: owner,
                            companions: Default::default(),
                            events: vec![],
                        },
                    )
                    .unwrap();
            } else {
                store
                    .commit(
                        SourceNamespace::OutboxStages.key(),
                        0,
                        "stage-original",
                        &value,
                        &[],
                    )
                    .unwrap();
            }
            let gate = store.dispatch_guard().unwrap();
            let result = store.open_archive_migration_source(
                &gate,
                SourceNamespace::OutboxStages,
                "stage-original",
                1,
            );
            if inventoried {
                let proof = result.unwrap();
                assert_eq!(
                    proof.receipt().authority,
                    ArchiveSourceAuthority::InventoriedOriginal
                );
                assert!(!store
                    .read_archive_migration_source_segment(&gate, &proof, 0)
                    .unwrap()
                    .bytes
                    .is_empty());
            } else {
                assert!(matches!(result, Err(Error::IntegrityFailed)));
            }
        }
    }
}
