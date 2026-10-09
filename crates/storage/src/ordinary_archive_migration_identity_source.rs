//! One bounded journal identity index. Cached identities remain historical only
//! and full original bytes must match before their source checkpoint completes.
use super::*;
const MAX_IDENTITIES: usize = MAX_LEGACY_JOURNAL_SOURCE_BYTES as usize / 64 + 1;
const MAX_INDEX_BYTES: usize = 64 * 1024 * 1024;
pub struct ArchiveIdentitySourceOwner {
    manifest_digest: String,
    proof: ArchiveSourceProof,
    identities: Vec<RequestIdentity>,
    index_digest: String,
    seal: Vec<u8>,
}
impl ArchiveIdentitySourceOwner {
    pub fn source(&self) -> &ArchiveSourceReceipt {
        self.proof.receipt()
    }
    pub fn identity_count(&self) -> u64 {
        self.identities.len() as u64
    }
    pub(super) fn proof(&self) -> &ArchiveSourceProof {
        &self.proof
    }
    fn mac(&self, key: &[u8; 32]) -> Result<Hmac<Sha256>> {
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
        mac.update(b"CodeSwitchOS/ordinary-archive/identity-source-owner/v1\0");
        mac.update(&serde_json::to_vec(&(
            &self.manifest_digest,
            self.source(),
            self.identity_count(),
            &self.index_digest,
        ))?);
        Ok(mac)
    }
    pub(super) fn validate(
        &self,
        c: &Connection,
        key: &[u8; 32],
        freeze: &ArchiveMigrationFreeze,
        progress: &mut ArchiveIdentityMigrationProgress,
    ) -> Result<()> {
        self.mac(key)?
            .verify_slice(&self.seal)
            .map_err(|_| Error::IntegrityFailed)?;
        if self.manifest_digest != freeze.manifest.digest()?
            || self.source().namespace != SourceNamespace::Journal
        {
            return Err(Error::IntegrityFailed);
        }
        accept_source(c, key, freeze, progress, self.source())
    }
    pub(super) fn identity(&self, index: u64) -> Result<(Option<RequestIdentity>, u64)> {
        let total = self.identity_count();
        if index >= total && !(index == 0 && total == 0) {
            return Err(Error::InvalidInput);
        }
        Ok((self.identities.get(index as usize).cloned(), total))
    }
    pub(super) fn validate_completion(
        &self,
        c: &Connection,
        key: &[u8; 32],
        freeze: &ArchiveMigrationFreeze,
    ) -> Result<()> {
        let proof = sources::capture_in(
            c,
            key,
            SourceNamespace::Journal,
            &self.source().command_id,
            self.source().revision,
        )?;
        if proof.receipt() != self.source() {
            return Err(Error::IntegrityFailed);
        }
        if self.source().revision == freeze.manifest.journal.through_revision {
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
        }
        Ok(())
    }
}
#[cfg(test)]
thread_local! {
    static INDEX_BUILDS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}
#[cfg(test)]
pub(super) fn index_builds() -> u64 {
    INDEX_BUILDS.with(std::cell::Cell::get)
}
fn index(value: &Value, manifest: &str) -> Result<Vec<RequestIdentity>> {
    #[cfg(test)]
    INDEX_BUILDS.with(|count| count.set(count.get() + 1));
    let object = value.as_object().ok_or(Error::IntegrityFailed)?;
    if object.keys().any(|key| {
        !matches!(
            key.as_str(),
            "conversations" | "handoffs" | "sourceSettlements" | "failoverPolicies" | "proposals"
        )
    }) {
        return Err(Error::IntegrityFailed);
    }
    let mut identities = vec![];
    for conversation in object
        .get("conversations")
        .and_then(Value::as_array)
        .ok_or(Error::IntegrityFailed)?
    {
        let project = uuid_field(conversation, "projectId")?;
        let conversation_id = uuid_field(conversation, "id")?;
        for turn in conversation
            .get("turns")
            .and_then(Value::as_array)
            .ok_or(Error::IntegrityFailed)?
        {
            if identities.len() >= MAX_IDENTITIES {
                return Err(Error::InvalidInput);
            }
            identities.push(identity(
                manifest,
                project,
                conversation_id,
                uuid_field(turn, "id")?,
                uuid_field(turn, "commandId")?,
            )?);
        }
    }
    Ok(identities)
}
impl Store {
    /// Returns the exact next journal revision's process-local identity index.
    /// None means the journal identity range is complete; retained outbox input
    /// stages still use the normal bounded step API and never become accepted.
    pub fn open_archive_identity_source_owner(
        &self,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<Option<ArchiveIdentitySourceOwner>> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let result = open_in(&tx, &self.key)?;
        tx.commit()?;
        Ok(result)
    }
}

pub(super) fn open_in(
    c: &Connection,
    key: &[u8; 32],
) -> Result<Option<ArchiveIdentitySourceOwner>> {
    let freeze = super::super::source_owner::guarded_metadata_freeze(c, key)?;
    let (_, mut progress) = read_checkpoint(c, key, &freeze)?;
    if progress.journal_after_revision == freeze.manifest.journal.through_revision {
        return Ok(None);
    }
    let proof = next_source(c, key, &freeze, &mut progress)?;
    let value = sources::json_in(c, key, &proof)?;
    let identities = index(&value, &progress.manifest_digest)?;
    let bytes = serde_json::to_vec(&identities)?;
    if bytes.len() > MAX_INDEX_BYTES {
        return Err(Error::InvalidInput);
    }
    let mut owner = ArchiveIdentitySourceOwner {
        manifest_digest: progress.manifest_digest,
        proof,
        identities,
        index_digest: hex::encode(Sha256::digest(bytes)),
        seal: vec![],
    };
    owner.seal = owner.mac(key)?.finalize().into_bytes().to_vec();
    Ok(Some(owner))
}

#[cfg(test)]
#[path = "ordinary_archive_migration_identity_source_tests.rs"]
mod tests;
