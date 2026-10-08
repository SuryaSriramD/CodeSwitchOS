//! Bounded source coverage for native ownership auditing. This proves which
//! original requests were observed, never that their owners are settled.
use super::*;
use std::collections::BTreeMap;
const COVERAGE_METADATA_BYTES: usize = 16 * 1024 * 1024;
const COVERAGE_PAGE_BYTES: usize = 32 * 1024 * 1024;
const COVERAGE_REQUESTS: usize = 65_536;
#[derive(Clone, Serialize)]
struct Binding {
    quarantine: Uuid,
    manifest: String,
    project: Uuid,
    conversation: Uuid,
    root_revision: u64,
    root_command: String,
    journal_through: u64,
    outbox_through: u64,
    expected_sources: u64,
    expected_chain: String,
}
/// Process-local sequential coverage cursor. Restart must reopen and re-audit.
pub struct ArchiveConversationCoverageScan {
    binding: Binding,
    journal_after: u64,
    outbox_after: u64,
    source_chain: String,
    requests: BTreeMap<Uuid, ProtectedRequestRecord>,
    seal: Vec<u8>,
}
impl ArchiveConversationCoverageScan {
    pub fn project_id(&self) -> Uuid {
        self.binding.project
    }
    pub fn conversation_id(&self) -> Uuid {
        self.binding.conversation
    }
    pub fn original_quarantine_publication(&self) -> Uuid {
        self.binding.quarantine
    }
    fn mac(&self, key: &[u8; 32]) -> Result<Hmac<Sha256>> {
        sealed(
            key,
            b"coverage-scan/v1",
            &(
                &self.binding,
                self.journal_after,
                self.outbox_after,
                &self.source_chain,
                &self.requests,
            ),
        )
    }
    fn complete(&self) -> bool {
        self.journal_after == self.binding.journal_through
            && self.outbox_after == self.binding.outbox_through
    }
    fn next(&self) -> Option<(SourceNamespace, u64)> {
        if self.journal_after < self.binding.journal_through {
            Some((SourceNamespace::Journal, self.journal_after + 1))
        } else if self.outbox_after < self.binding.outbox_through {
            Some((SourceNamespace::OutboxStages, self.outbox_after + 1))
        } else {
            None
        }
    }
}
/// One complete original revision, including revisions with no matching items.
/// Items preserve every matching original header/Turn version for native DTO
/// validation. Outbox input identities are never converted into accepted turns.
pub struct ArchiveConversationCoveragePage {
    scan_seal: Vec<u8>,
    source: ArchiveSourceReceipt,
    items: Vec<ArchiveMigrationItem>,
    retained_input: Option<RequestIdentity>,
    seal: Vec<u8>,
}
impl ArchiveConversationCoveragePage {
    pub fn source(&self) -> &ArchiveSourceReceipt {
        &self.source
    }
    pub fn items(&self) -> &[ArchiveMigrationItem] {
        &self.items
    }
    pub fn retained_input(&self) -> Option<&RequestIdentity> {
        self.retained_input.as_ref()
    }
    fn mac(&self, key: &[u8; 32]) -> Result<Hmac<Sha256>> {
        let digests = self
            .items
            .iter()
            .map(item_digest)
            .collect::<Result<Vec<_>>>()?;
        sealed(
            key,
            b"coverage-page/v1",
            &(&self.scan_seal, &self.source, digests, &self.retained_input),
        )
    }
}
/// Complete frozen source accounting only. The native audit must independently
/// enumerate all native reservations, including owners without source mapping.
pub struct ArchiveConversationCoverage {
    binding: Binding,
    requests: Vec<ProtectedRequestRecord>,
    digest: String,
    seal: Vec<u8>,
}
impl ArchiveConversationCoverage {
    pub(super) fn observation_seal(&self) -> &[u8] {
        &self.seal
    }
    pub fn project_id(&self) -> Uuid {
        self.binding.project
    }
    pub fn conversation_id(&self) -> Uuid {
        self.binding.conversation
    }
    pub fn original_quarantine_publication(&self) -> Uuid {
        self.binding.quarantine
    }
    pub fn manifest_digest(&self) -> &str {
        &self.binding.manifest
    }
    pub fn requests(&self) -> &[ProtectedRequestRecord] {
        &self.requests
    }
    pub fn coverage_digest(&self) -> &str {
        &self.digest
    }
    fn mac(&self, key: &[u8; 32]) -> Result<Hmac<Sha256>> {
        sealed(
            key,
            b"conversation-coverage/v1",
            &(&self.binding, &self.requests, &self.digest),
        )
    }
}
fn sealed(key: &[u8; 32], domain: &[u8], value: &impl Serialize) -> Result<Hmac<Sha256>> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > COVERAGE_METADATA_BYTES {
        return Err(Error::InvalidInput);
    }
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
    mac.update(b"CodeSwitchOS/ordinary-archive/");
    mac.update(domain);
    mac.update(&[0]);
    mac.update(&bytes);
    Ok(mac)
}
fn verify_scan(
    c: &Connection,
    key: &[u8; 32],
    scan: &ArchiveConversationCoverageScan,
) -> Result<ArchiveMigrationFreeze> {
    scan.mac(key)?
        .verify_slice(&scan.seal)
        .map_err(|_| Error::IntegrityFailed)?;
    let freeze = verify_binding(c, key, &scan.binding)?;
    if scan.journal_after > scan.binding.journal_through
        || scan.outbox_after > scan.binding.outbox_through
        || (scan.outbox_after > 0 && scan.journal_after != scan.binding.journal_through)
        || scan.requests.len() > COVERAGE_REQUESTS
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(freeze)
}
fn verify_binding(
    c: &Connection,
    key: &[u8; 32],
    binding: &Binding,
) -> Result<ArchiveMigrationFreeze> {
    let freeze = source_owner::guarded_metadata_freeze(c, key)?;
    let (revision, body, _, identity) = current(c, key, &freeze)?;
    let validation = validation::read_validation(c, key, &freeze, revision, &body, &identity)?;
    let root = request_claims::historical_root_state(c, key)?.ok_or(Error::IntegrityFailed)?;
    if !validation.sources_complete
        || freeze.manifest.digest()? != binding.manifest
        || root.1 != binding.root_revision
        || root.2 != binding.root_command
        || freeze.manifest.journal.through_revision != binding.journal_through
        || freeze.manifest.outbox_stages.through_revision != binding.outbox_through
        || identity.observed_sources != binding.expected_sources
        || identity.observed_source_chain != binding.expected_chain
    {
        return Err(Error::IntegrityFailed);
    }
    let (_, original) = original(c, key, binding.quarantine)?.ok_or(Error::IntegrityFailed)?;
    if original.quarantine != Some(ArchiveBodyQuarantine::OwnerEvidenceRequired)
        || original.progress.manifest_digest != binding.manifest
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(freeze)
}
fn page_items(
    key: &[u8; 32],
    manifest: &str,
    source: &ArchiveSourceReceipt,
    value: &Value,
    project: Uuid,
    conversation: Uuid,
) -> Result<Vec<ArchiveMigrationItem>> {
    let source_owner::SourceItemIndex {
        locators,
        turn_owners: owners,
    } = source_owner::index(value)?;
    let total = locators.len() as u64;
    let mut result = vec![];
    let mut bytes = 0usize;
    for (ordinal, locator) in locators.into_iter().enumerate() {
        let index = match &locator {
            ArchiveMigrationItemLocator::ConversationHeader { conversation_index }
            | ArchiveMigrationItemLocator::Turn {
                conversation_index, ..
            } => *conversation_index,
            _ => continue,
        };
        let original = value
            .get("conversations")
            .and_then(Value::as_array)
            .and_then(|v| v.get(index as usize))
            .ok_or(Error::IntegrityFailed)?;
        if original.get("projectId").and_then(Value::as_str) != Some(project.to_string().as_str())
            || original.get("id").and_then(Value::as_str) != Some(conversation.to_string().as_str())
        {
            continue;
        }
        let selected = items::select_at(value, manifest, locator, total, Some(&owners))?;
        bytes = bytes
            .checked_add(selected.canonical_body.as_ref().map_or(0, Vec::len))
            .ok_or(Error::InvalidInput)?;
        if bytes > COVERAGE_PAGE_BYTES {
            return Err(Error::InvalidInput);
        }
        result.push(ArchiveMigrationItem::from_cached_source(
            key,
            manifest.to_owned(),
            source.clone(),
            ordinal as u64,
            selected,
        )?);
    }
    Ok(result)
}
impl Store {
    pub fn begin_archive_conversation_coverage(
        &self,
        dispatch: &DispatchGuard<'_>,
        quarantine: Uuid,
    ) -> Result<ArchiveConversationCoverageScan> {
        self.dispatch_gate.validate(dispatch)?;
        if quarantine.is_nil() {
            return Err(Error::InvalidInput);
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let freeze = source_owner::guarded_metadata_freeze(&tx, &self.key)?;
        let (revision, body, _, identity) = current(&tx, &self.key, &freeze)?;
        if !validation::read_validation(&tx, &self.key, &freeze, revision, &body, &identity)?
            .sources_complete
        {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        let (_, original) = original(&tx, &self.key, quarantine)?.ok_or(Error::IntegrityFailed)?;
        if original.quarantine != Some(ArchiveBodyQuarantine::OwnerEvidenceRequired) {
            return Err(Error::InvalidInput);
        }
        let source = original.source.as_ref().ok_or(Error::IntegrityFailed)?;
        let item = items::open_in(&tx, &self.key, source.revision, original.item_ordinal)?;
        if item.source() != source || item_digest(&item)? != original.item_digest {
            return Err(Error::IntegrityFailed);
        }
        let ArchiveMigrationItemKind::ActiveTurn {
            project_id,
            conversation_id,
        } = item.kind()
        else {
            return Err(Error::IntegrityFailed);
        };
        let root =
            request_claims::historical_root_state(&tx, &self.key)?.ok_or(Error::IntegrityFailed)?;
        let binding = Binding {
            quarantine,
            manifest: freeze.manifest.digest()?,
            project: *project_id,
            conversation: *conversation_id,
            root_revision: root.1,
            root_command: root.2,
            journal_through: freeze.manifest.journal.through_revision,
            outbox_through: freeze.manifest.outbox_stages.through_revision,
            expected_sources: identity.observed_sources,
            expected_chain: identity.observed_source_chain,
        };
        let mut scan = ArchiveConversationCoverageScan {
            binding,
            journal_after: 0,
            outbox_after: 0,
            source_chain: identities::initial(&freeze)?.observed_source_chain,
            requests: BTreeMap::new(),
            seal: vec![],
        };
        scan.seal = scan.mac(&self.key)?.finalize().into_bytes().to_vec();
        tx.commit()?;
        Ok(scan)
    }
    pub fn prepare_archive_conversation_coverage_page(
        &self,
        dispatch: &DispatchGuard<'_>,
        scan: &ArchiveConversationCoverageScan,
    ) -> Result<Option<ArchiveConversationCoveragePage>> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let freeze = verify_scan(&tx, &self.key, scan)?;
        let Some((namespace, revision)) = scan.next() else {
            tx.commit()?;
            return Ok(None);
        };
        let id = identities::original_at(&tx, namespace, revision)?;
        let source = observations::read(&tx, &self.key, &freeze, namespace, revision)?
            .ok_or(Error::IntegrityFailed)?;
        let proof = sources::capture_in(&tx, &self.key, namespace, &id, revision)?;
        if proof.receipt() != &source {
            return Err(Error::IntegrityFailed);
        }
        let value = sources::json_in(&tx, &self.key, &proof)?;
        let (items, retained_input) = if namespace == SourceNamespace::Journal {
            (
                page_items(
                    &self.key,
                    &scan.binding.manifest,
                    &source,
                    &value,
                    scan.binding.project,
                    scan.binding.conversation,
                )?,
                None,
            )
        } else {
            let (candidate, total) =
                identities::identity_at(&value, &source, &scan.binding.manifest, 0)?;
            if total != 1 {
                return Err(Error::IntegrityFailed);
            }
            (
                vec![],
                candidate.filter(|v| {
                    v.project_id == scan.binding.project
                        && v.conversation_id == scan.binding.conversation
                }),
            )
        };
        let mut page = ArchiveConversationCoveragePage {
            scan_seal: scan.seal.clone(),
            source,
            items,
            retained_input,
            seal: vec![],
        };
        page.seal = page.mac(&self.key)?.finalize().into_bytes().to_vec();
        tx.commit()?;
        Ok(Some(page))
    }
    pub fn advance_archive_conversation_coverage(
        &self,
        dispatch: &DispatchGuard<'_>,
        scan: &mut ArchiveConversationCoverageScan,
        page: &ArchiveConversationCoveragePage,
    ) -> Result<()> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let freeze = verify_scan(&tx, &self.key, scan)?;
        page.mac(&self.key)?
            .verify_slice(&page.seal)
            .map_err(|_| Error::IntegrityFailed)?;
        if page.scan_seal != scan.seal
            || scan.next() != Some((page.source.namespace, page.source.revision))
        {
            return Err(Error::IntegrityFailed);
        }
        let observed = observations::read(
            &tx,
            &self.key,
            &freeze,
            page.source.namespace,
            page.source.revision,
        )?
        .ok_or(Error::IntegrityFailed)?;
        let proof = sources::capture_in(
            &tx,
            &self.key,
            page.source.namespace,
            &page.source.command_id,
            page.source.revision,
        )?;
        if observed != page.source || proof.receipt() != &page.source {
            return Err(Error::IntegrityFailed);
        }
        let mut requests = scan.requests.clone();
        let selected = page
            .items
            .iter()
            .filter_map(|item| match item.kind() {
                ArchiveMigrationItemKind::Turn { identity, .. } => Some(identity),
                _ => None,
            })
            .chain(page.retained_input.iter());
        for identity in selected {
            let original = metadata_in(&tx, &self.key, identity.project_id, identity.request_id)?
                .ok_or(Error::IntegrityFailed)?;
            if original.identity != *identity
                || identity.project_id != scan.binding.project
                || identity.conversation_id != scan.binding.conversation
                || original.publication_digest.is_some()
            {
                return Err(Error::IntegrityFailed);
            }
            match &original.provenance {
                RequestProvenance::FrozenJournal {
                    manifest_digest, ..
                } if manifest_digest == &scan.binding.manifest => {}
                RequestProvenance::RetainedInput {
                    manifest_digest, ..
                } if page.source.namespace == SourceNamespace::OutboxStages
                    && manifest_digest == &scan.binding.manifest => {}
                _ => return Err(Error::IntegrityFailed),
            }
            if requests
                .get(&identity.request_id)
                .is_some_and(|prior| prior != &original)
            {
                return Err(Error::IntegrityFailed);
            }
            requests.insert(identity.request_id, original);
            if requests.len() > COVERAGE_REQUESTS {
                return Err(Error::InvalidInput);
            }
        }
        let chain = hex::encode(Sha256::digest(serde_json::to_vec(&(
            "ordinary-archive-source-observation-v1",
            &scan.source_chain,
            &page.source,
        ))?));
        let (journal_after, outbox_after) = match page.source.namespace {
            SourceNamespace::Journal => (page.source.revision, scan.outbox_after),
            SourceNamespace::OutboxStages => (scan.journal_after, page.source.revision),
        };
        let mut next = ArchiveConversationCoverageScan {
            binding: scan.binding.clone(),
            journal_after,
            outbox_after,
            source_chain: chain,
            requests,
            seal: vec![],
        };
        next.seal = next.mac(&self.key)?.finalize().into_bytes().to_vec();
        tx.commit()?;
        *scan = next;
        Ok(())
    }
    pub fn finish_archive_conversation_coverage(
        &self,
        dispatch: &DispatchGuard<'_>,
        scan: ArchiveConversationCoverageScan,
    ) -> Result<ArchiveConversationCoverage> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        verify_scan(&tx, &self.key, &scan)?;
        if !scan.complete()
            || scan.journal_after.checked_add(scan.outbox_after)
                != Some(scan.binding.expected_sources)
            || scan.source_chain != scan.binding.expected_chain
        {
            return Err(Error::IntegrityFailed);
        }
        let requests = scan.requests.into_values().collect::<Vec<_>>();
        let digest = hex::encode(Sha256::digest(serde_json::to_vec(&(
            "ordinary-archive-complete-conversation-coverage/v1",
            &scan.binding,
            &requests,
        ))?));
        let mut result = ArchiveConversationCoverage {
            binding: scan.binding,
            requests,
            digest,
            seal: vec![],
        };
        result.seal = result.mac(&self.key)?.finalize().into_bytes().to_vec();
        tx.commit()?;
        Ok(result)
    }
    pub fn validate_archive_conversation_coverage(
        &self,
        dispatch: &DispatchGuard<'_>,
        coverage: &ArchiveConversationCoverage,
    ) -> Result<()> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        validate_in(&tx, &self.key, coverage)?;
        tx.commit()?;
        Ok(())
    }
}

// Rechecks the sealed complete scan and retained frozen source commitments.
// It does not reread every private legacy body on each publication.
pub(super) fn validate_in(
    c: &Connection,
    key: &[u8; 32],
    coverage: &ArchiveConversationCoverage,
) -> Result<()> {
    coverage
        .mac(key)?
        .verify_slice(&coverage.seal)
        .map_err(|_| Error::IntegrityFailed)?;
    verify_binding(c, key, &coverage.binding).map(|_| ())
}

#[cfg(test)]
#[path = "ordinary_archive_migration_coverage_tests.rs"]
mod tests;
