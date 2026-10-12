//! Protected explicit omission accounting. Positive and negative scope reads
//! traverse authenticated ordered pages; SQL discovery absence is insufficient.
use super::*;
#[path = "ordinary_archive_blocker_tree.rs"]
mod tree;
use tree::{EntryValue, NodeRef, Pages, TreeKind};
#[path = "ordinary_archive_owner_resolution.rs"]
mod resolution;
pub(super) use resolution::ResolutionRecord;
#[path = "ordinary_archive_activation.rs"]
mod activation;
pub(in crate::ordinary_archive) use activation::migration_root_state;
pub(crate) use activation::verify_activation_format;
pub use activation::*;
pub use resolution::*;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "scope",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ArchiveBlockerScope {
    Application,
    Project {
        project_id: Uuid,
    },
    Conversation {
        project_id: Uuid,
        conversation_id: Uuid,
    },
}
impl ArchiveBlockerScope {
    fn validate(&self) -> Result<()> {
        match self {
            Self::Application => {}
            Self::Project { project_id } if !project_id.is_nil() => {}
            Self::Conversation {
                project_id,
                conversation_id,
            } if !project_id.is_nil() && !conversation_id.is_nil() => {}
            _ => return Err(Error::IntegrityFailed),
        };
        Ok(())
    }
    fn keys(&self) -> Vec<String> {
        match self {
            Self::Application => vec!["a".into()],
            Self::Project { project_id } => {
                vec![format!("p:{project_id}"), format!("r:{project_id}")]
            }
            Self::Conversation {
                project_id,
                conversation_id,
            } => vec![
                format!("c:{project_id}:{conversation_id}"),
                format!("r:{project_id}"),
            ],
        }
    }
}
fn validate_scope_key(key: &str) -> Result<()> {
    let parts = key.split(':').collect::<Vec<_>>();
    let valid_uuid = |value: &str| {
        Uuid::parse_str(value)
            .ok()
            .is_some_and(|id| !id.is_nil() && id.to_string() == value)
    };
    if !match parts.as_slice() {
        ["a"] => true,
        ["p" | "r", project] => valid_uuid(project),
        ["c", project, conversation] => valid_uuid(project) && valid_uuid(conversation),
        _ => false,
    } {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveQuarantineAccountingRecord {
    pub original_publication: Uuid,
    pub original_revision: u64,
    pub source_digest: String,
    pub item_digest: String,
    pub reason: ArchiveBodyQuarantine,
    pub scope: ArchiveBlockerScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_resolution: Option<ArchiveQuarantineResolutionState>,
}
impl ArchiveQuarantineAccountingRecord {
    fn validate(&self) -> Result<()> {
        if self.original_publication.is_nil()
            || self.original_revision == 0
            || !hash(&self.source_digest)
            || !hash(&self.item_digest)
        {
            return Err(Error::IntegrityFailed);
        }
        if let Some(resolution) = &self.latest_resolution {
            resolution.validate()?;
        }
        self.scope.validate()
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveBlockerAccountingProgress {
    pub manifest_digest: String,
    pub through_publication_revision: u64,
    pub through_publication_command: Uuid,
    pub after_publication_revision: u64,
    pub accounted_quarantines: u64,
    pub expected_quarantines: u64,
    /// All original publications in the frozen range have been accounted for.
    /// Unresolved blockers remain enforced; this never certifies settlement.
    pub complete: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Accounting {
    format: u32,
    progress: ArchiveBlockerAccountingProgress,
    source_coverage_digest: String,
    ledger: Option<NodeRef>,
    scopes: Option<NodeRef>,
}
impl Accounting {
    pub(super) fn validate(&self, record: &BodyCheckpoint) -> Result<()> {
        let p = &self.progress;
        let validation = record.validation.as_ref().ok_or(Error::IntegrityFailed)?;
        if self.format != 1
            || p.manifest_digest != record.progress.manifest_digest
            || !hash(&self.source_coverage_digest)
            || self.source_coverage_digest != validation.body_coverage_digest
            || !validation.sources_complete
            || p.through_publication_command.is_nil()
            || p.through_publication_revision == 0
            || p.after_publication_revision > p.through_publication_revision
            || p.accounted_quarantines > p.expected_quarantines
            || p.expected_quarantines != record.progress.quarantined_items
            || p.complete != (p.after_publication_revision == p.through_publication_revision)
            || (p.complete && p.accounted_quarantines != p.expected_quarantines)
            || ((p.accounted_quarantines == 0) != (self.ledger.is_none() && self.scopes.is_none()))
            || (self.ledger.is_some() != self.scopes.is_some())
        {
            return Err(Error::IntegrityFailed);
        }
        if let Some(root) = &self.ledger {
            root.validate()?;
        }
        if let Some(root) = &self.scopes {
            root.validate()?;
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(
    tag = "operation",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ArchiveBlockerQuery {
    Conversation {
        project_id: Uuid,
        conversation_id: Uuid,
    },
    ProjectCleanup {
        project_id: Uuid,
    },
}
impl ArchiveBlockerQuery {
    fn keys(&self) -> Result<Vec<String>> {
        let mut keys = vec!["a".into()];
        match self {
            Self::Conversation {
                project_id,
                conversation_id,
            } if !project_id.is_nil() && !conversation_id.is_nil() => {
                keys.push(format!("p:{project_id}"));
                keys.push(format!("c:{project_id}:{conversation_id}"));
            }
            Self::ProjectCleanup { project_id } if !project_id.is_nil() => {
                keys.push(format!("r:{project_id}"))
            }
            _ => return Err(Error::InvalidInput),
        };
        Ok(keys)
    }
}
/// One scope observation, not an admission, deletion or freshness capability.
pub struct ArchiveScopedBlockers {
    query: ArchiveBlockerQuery,
    checkpoint_command: Uuid,
    checkpoint_revision: u64,
    manifest: String,
    counts: Vec<(String, u64)>,
    seal: Vec<u8>,
}
impl ArchiveScopedBlockers {
    pub fn manifest_digest(&self) -> &str {
        &self.manifest
    }
    pub fn unresolved_count(&self) -> u64 {
        self.counts.iter().map(|(_, count)| *count).sum()
    }
    pub fn is_blocked(&self) -> bool {
        self.counts.iter().any(|(_, count)| *count > 0)
    }
    fn mac(&self, key: &[u8; 32]) -> Result<Hmac<Sha256>> {
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
        mac.update(b"CodeSwitchOS/ordinary-archive/scoped-blockers/v1\0");
        mac.update(&serde_json::to_vec(&(
            &self.query,
            self.checkpoint_command,
            self.checkpoint_revision,
            &self.manifest,
            &self.counts,
        ))?);
        Ok(mac)
    }
}
fn source_digest(source: &ArchiveSourceReceipt) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(&(
        "ordinary-archive-quarantine-source/v1",
        source,
    ))?)))
}
fn scope(item: &ArchiveMigrationItem, reason: ArchiveBodyQuarantine) -> ArchiveBlockerScope {
    if matches!(item.kind(), ArchiveMigrationItemKind::ActiveTurn { .. })
        || matches!(
            reason,
            ArchiveBodyQuarantine::OwnerEvidenceRequired
                | ArchiveBodyQuarantine::ParentRunEvidenceRequired
                | ArchiveBodyQuarantine::OwnershipUnknown
        )
    {
        return ArchiveBlockerScope::Application;
    }
    match item.kind() {
        ArchiveMigrationItemKind::ConversationHeader {
            project_id,
            conversation_id,
            ..
        }
        | ArchiveMigrationItemKind::ActiveTurn {
            project_id,
            conversation_id,
        } => ArchiveBlockerScope::Conversation {
            project_id: *project_id,
            conversation_id: *conversation_id,
        },
        ArchiveMigrationItemKind::Turn { identity, .. } => ArchiveBlockerScope::Conversation {
            project_id: identity.project_id,
            conversation_id: identity.conversation_id,
        },
        ArchiveMigrationItemKind::Domain {
            project_id: Some(project_id),
            ..
        } => ArchiveBlockerScope::Project {
            project_id: *project_id,
        },
        _ => ArchiveBlockerScope::Application,
    }
}
struct AccountingHead {
    freeze: ArchiveMigrationFreeze,
    revision: u64,
    identity_revision: u64,
    identity: ArchiveIdentityMigrationProgress,
    record: BodyCheckpoint,
}
fn head(c: &Connection, key: &[u8; 32]) -> Result<AccountingHead> {
    let freeze = source_owner::metadata_freeze(c, key)?;
    let (revision, body, identity_revision, identity) = current(c, key, &freeze)?;
    let validation = validation::read_validation(c, key, &freeze, revision, &body, &identity)?;
    if !validation.sources_complete {
        return Err(Error::RequestClaimArchiveUnavailable);
    }
    let latest =
        inventory::authenticated_latest_projection_in(c, KEY)?.ok_or(Error::IntegrityFailed)?;
    let publication = Uuid::parse_str(&latest.command_id).map_err(|_| Error::IntegrityFailed)?;
    let (_, record) = original(c, key, publication)?.ok_or(Error::IntegrityFailed)?;
    if latest.result.revision != revision || record.validation.as_ref() != Some(&validation) {
        return Err(Error::IntegrityFailed);
    }
    if let Some(accounting) = &record.accounting {
        let (proof, watermark) = original(c, key, accounting.progress.through_publication_command)?
            .ok_or(Error::IntegrityFailed)?;
        if proof.result.revision != accounting.progress.through_publication_revision
            || watermark.progress != body
            || watermark.validation.as_ref().is_none_or(|v| {
                !v.sources_complete || v.body_coverage_digest != accounting.source_coverage_digest
            })
        {
            return Err(Error::IntegrityFailed);
        }
    }
    Ok(AccountingHead {
        freeze,
        revision,
        identity_revision,
        identity,
        record,
    })
}
fn bounded_command_id(row: &rusqlite::Row<'_>) -> rusqlite::Result<String> {
    let text = row
        .get_ref(0)?
        .as_str()
        .map_err(|_| rusqlite::Error::InvalidQuery)?;
    if text.len() > 256 {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(text.into())
}
fn original_at(
    c: &Connection,
    key: &[u8; 32],
    revision: u64,
) -> Result<(AuthenticatedCommandProjection, BodyCheckpoint)> {
    let ids=c.prepare("SELECT command_id FROM commands INDEXED BY commands_projection_revision WHERE projection_key=?1 AND CAST(json_extract(result_json,'$.revision') AS INTEGER)=?2 LIMIT 2")?
        .query_map(params![KEY,revision],bounded_command_id)?.collect::<std::result::Result<Vec<_>,_>>()?;
    if ids.len() != 1 {
        return Err(Error::IntegrityFailed);
    }
    let id = Uuid::parse_str(&ids[0]).map_err(|_| Error::IntegrityFailed)?;
    let value = original(c, key, id)?.ok_or(Error::IntegrityFailed)?;
    if value.0.result.revision != revision {
        return Err(Error::IntegrityFailed);
    }
    Ok(value)
}
fn count(pages: &Pages<'_>, root: &Option<NodeRef>, key: &str) -> Result<u64> {
    match pages.get(root, TreeKind::Scopes, key)? {
        None => Ok(0),
        Some(EntryValue::Count(count)) => Ok(count),
        _ => Err(Error::IntegrityFailed),
    }
}
fn observe(
    c: &Connection,
    key: &[u8; 32],
    query: ArchiveBlockerQuery,
) -> Result<ArchiveScopedBlockers> {
    let AccountingHead {
        freeze,
        revision,
        record,
        ..
    } = head(c, key)?;
    let accounting = record
        .accounting
        .as_ref()
        .filter(|value| value.progress.complete)
        .ok_or(Error::RequestClaimArchiveUnavailable)?;
    let pages = Pages::new(
        c,
        freeze.manifest.epoch,
        &accounting.progress.manifest_digest,
    );
    let mut counts = vec![];
    let mut total = 0u64;
    for scope_key in query.keys()? {
        let value = count(&pages, &accounting.scopes, &scope_key)?;
        total = total.checked_add(value).ok_or(Error::IntegrityFailed)?;
        counts.push((scope_key, value));
    }
    let mut value = ArchiveScopedBlockers {
        query,
        checkpoint_command: record.publication_id,
        checkpoint_revision: revision,
        manifest: accounting.progress.manifest_digest.clone(),
        counts,
        seal: vec![],
    };
    value.seal = value.mac(key)?.finalize().into_bytes().to_vec();
    Ok(value)
}
impl Store {
    pub(in crate::ordinary_archive) fn archive_cleanup_blocked_in(
        &self,
        c: &Connection,
        project: Uuid,
    ) -> Result<bool> {
        Ok(observe(
            c,
            &self.key,
            ArchiveBlockerQuery::ProjectCleanup {
                project_id: project,
            },
        )?
        .is_blocked())
    }
    pub(in crate::ordinary_archive) fn archive_scope_blocked_in(
        &self,
        c: &Connection,
        project: Uuid,
        conversation: Uuid,
    ) -> Result<bool> {
        Ok(observe(
            c,
            &self.key,
            ArchiveBlockerQuery::Conversation {
                project_id: project,
                conversation_id: conversation,
            },
        )?
        .is_blocked())
    }
    /// Accounts one exact original body-publication receipt. There is no
    /// activation call: completed accounting can still contain blocked scopes.
    pub fn step_archive_blocker_accounting(
        &self,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<ArchiveBlockerAccountingProgress> {
        self.step_archive_blocker_accounting_observed(dispatch, |_| Ok(()))
    }
    fn step_archive_blocker_accounting_observed(
        &self,
        dispatch: &DispatchGuard<'_>,
        mut observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<ArchiveBlockerAccountingProgress> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        observer(observation::CommitBoundary::TransactionOpened)?;
        let (progress, written) = publish_accounting_in(&tx, &self.key, None, &mut observer)?;
        if !written {
            return Ok(progress);
        }
        observer(observation::CommitBoundary::BeforeCommit)?;
        tx.commit()?;
        observer(observation::CommitBoundary::Committed)?;
        Ok(progress)
    }
    pub fn read_archive_scoped_blockers(
        &self,
        dispatch: &DispatchGuard<'_>,
        query: ArchiveBlockerQuery,
    ) -> Result<ArchiveScopedBlockers> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let value = observe(&tx, &self.key, query)?;
        tx.commit()?;
        Ok(value)
    }
    pub fn validate_archive_scoped_blockers(
        &self,
        dispatch: &DispatchGuard<'_>,
        value: &ArchiveScopedBlockers,
    ) -> Result<()> {
        self.dispatch_gate.validate(dispatch)?;
        value
            .mac(&self.key)?
            .verify_slice(&value.seal)
            .map_err(|_| Error::IntegrityFailed)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let current = observe(&tx, &self.key, value.query.clone())?;
        if current.seal != value.seal {
            return Err(Error::IntegrityFailed);
        }
        tx.commit()?;
        Ok(())
    }
    pub fn read_archive_quarantine_accounting(
        &self,
        dispatch: &DispatchGuard<'_>,
        publication: Uuid,
    ) -> Result<Option<ArchiveQuarantineAccountingRecord>> {
        self.dispatch_gate.validate(dispatch)?;
        if publication.is_nil() {
            return Err(Error::InvalidInput);
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let AccountingHead { freeze, record, .. } = head(&tx, &self.key)?;
        let accounting = record
            .accounting
            .as_ref()
            .filter(|value| value.progress.complete)
            .ok_or(Error::RequestClaimArchiveUnavailable)?;
        let pages = Pages::new(
            &tx,
            freeze.manifest.epoch,
            &accounting.progress.manifest_digest,
        );
        let value = match pages.get(
            &accounting.ledger,
            TreeKind::Quarantines,
            &publication.to_string(),
        )? {
            None => None,
            Some(EntryValue::Quarantine(value)) => {
                let (proof, original) =
                    original(&tx, &self.key, publication)?.ok_or(Error::IntegrityFailed)?;
                if proof.result.revision != value.original_revision
                    || original.quarantine != Some(value.reason)
                    || original.item_digest != value.item_digest
                    || source_digest(original.source.as_ref().ok_or(Error::IntegrityFailed)?)?
                        != value.source_digest
                {
                    return Err(Error::IntegrityFailed);
                }
                validate_ledger_resolution(&tx, &self.key, &value)?;
                Some(value)
            }
            _ => return Err(Error::IntegrityFailed),
        };
        tx.commit()?;
        Ok(value)
    }
}

/// Fixed-original form shares the same accounting recipe and transaction as
/// source validation for the closed fresh bootstrap. It grants no activation.
pub(super) fn publish_accounting_in(
    tx: &rusqlite::Transaction<'_>,
    key: &[u8; 32],
    fixed: Option<Uuid>,
    observer: &mut impl FnMut(observation::CommitBoundary) -> Result<()>,
) -> Result<(ArchiveBlockerAccountingProgress, bool)> {
    let AccountingHead {
        freeze,
        revision,
        identity_revision,
        identity,
        mut record,
    } = head(tx, key)?;
    let mut accounting = record.accounting.clone().unwrap_or(Accounting {
        format: 1,
        progress: ArchiveBlockerAccountingProgress {
            manifest_digest: record.progress.manifest_digest.clone(),
            through_publication_revision: revision,
            through_publication_command: record.publication_id,
            after_publication_revision: 0,
            accounted_quarantines: 0,
            expected_quarantines: record.progress.quarantined_items,
            complete: false,
        },
        source_coverage_digest: record
            .validation
            .as_ref()
            .ok_or(Error::IntegrityFailed)?
            .body_coverage_digest
            .clone(),
        ledger: None,
        scopes: None,
    });
    if accounting.progress.complete {
        return Ok((accounting.progress, false));
    }
    let next = accounting
        .progress
        .after_publication_revision
        .checked_add(1)
        .ok_or(Error::InvalidInput)?;
    let (proof, original) = original_at(tx, key, next)?;
    if original.progress.manifest_digest != accounting.progress.manifest_digest
        || original.accounting.is_some()
    {
        return Err(Error::IntegrityFailed);
    }
    let mut pages = Pages::new(
        tx,
        freeze.manifest.epoch,
        &accounting.progress.manifest_digest,
    );
    if let Some(reason) = original.quarantine {
        let source = original.source.as_ref().ok_or(Error::IntegrityFailed)?;
        let item = items::open_in(tx, key, source.revision, original.item_ordinal)?;
        if item.source() != source || item_digest(&item)? != original.item_digest {
            return Err(Error::IntegrityFailed);
        }
        let value = ArchiveQuarantineAccountingRecord {
            original_publication: original.publication_id,
            original_revision: proof.result.revision,
            source_digest: source_digest(source)?,
            item_digest: original.item_digest,
            reason,
            scope: scope(&item, reason),
            latest_resolution: None,
        };
        let id = value.original_publication.to_string();
        if pages
            .get(&accounting.ledger, TreeKind::Quarantines, &id)?
            .is_some()
        {
            return Err(Error::IntegrityFailed);
        }
        for scope_key in value.scope.keys() {
            let prior = count(&pages, &accounting.scopes, &scope_key)?;
            accounting.scopes = pages.set(
                &accounting.scopes,
                TreeKind::Scopes,
                scope_key,
                EntryValue::Count(prior.checked_add(1).ok_or(Error::InvalidInput)?),
            )?;
        }
        accounting.ledger = pages.set(
            &accounting.ledger,
            TreeKind::Quarantines,
            id,
            EntryValue::Quarantine(value),
        )?;
        accounting.progress.accounted_quarantines = accounting
            .progress
            .accounted_quarantines
            .checked_add(1)
            .ok_or(Error::InvalidInput)?;
    }
    accounting.progress.after_publication_revision = next;
    accounting.progress.complete = next == accounting.progress.through_publication_revision;
    let publication = fixed.unwrap_or_else(Uuid::new_v4);
    let (_, prior_root, _) =
        request_claims::historical_root_state(tx, key)?.ok_or(Error::IntegrityFailed)?;
    let root_revision = prior_root.checked_add(1).ok_or(Error::InvalidInput)?;
    let claim =
        request_claims::prepare_historical_checkpoint(tx, key, freeze.manifest.epoch, publication)?;
    record.publication_id = publication;
    record.root_revision = root_revision;
    record.item_ordinal = 0;
    record.project_id = None;
    record.originating_request_id = None;
    record.binding_digest = None;
    record.quarantine = None;
    record.item_digest = hex::encode(Sha256::digest(serde_json::to_vec(&(
        "ordinary-blocker-accounting-item/v1",
        next,
        &accounting.progress.through_publication_command,
    ))?));
    record.mapping_digest = hex::encode(Sha256::digest(serde_json::to_vec(&(
        "ordinary-blocker-accounting-progress/v1",
        &accounting,
    ))?));
    record.accounting = Some(accounting.clone());
    accounting.validate(&record)?;
    record.mac = hex::encode(checkpoint_mac(key, &record)?.finalize().into_bytes());
    let identity_value = identities::body_checkpoint_value(
        key,
        identity,
        root_revision,
        publication,
        revision.checked_add(1).ok_or(Error::InvalidInput)?,
    )?;
    HistoricalBatch::empty()
        .with_metadata(pages.records()?)?
        .apply(
            tx,
            key,
            publication,
            revision,
            &serde_json::to_value(record)?,
            identity_revision,
            &identity_value,
            &[],
            &claim,
            observer,
        )?;
    Ok((accounting.progress, true))
}

/// Pure exact empty accounting record, shared by cold bootstrap verification.
/// The enclosing native publisher has already proved every source/owner empty.
pub(super) fn fresh_empty_record(
    mut record: BodyCheckpoint,
    publication: Uuid,
    key: &[u8; 32],
) -> Result<BodyCheckpoint> {
    let validation = record.validation.as_ref().ok_or(Error::IntegrityFailed)?;
    let accounting = Accounting {
        format: 1,
        progress: ArchiveBlockerAccountingProgress {
            manifest_digest: record.progress.manifest_digest.clone(),
            through_publication_revision: 1,
            through_publication_command: record.publication_id,
            after_publication_revision: 1,
            accounted_quarantines: 0,
            expected_quarantines: 0,
            complete: true,
        },
        source_coverage_digest: validation.body_coverage_digest.clone(),
        ledger: None,
        scopes: None,
    };
    record.publication_id = publication;
    record.root_revision = 3;
    record.item_digest = hex::encode(Sha256::digest(serde_json::to_vec(&(
        "ordinary-blocker-accounting-item/v1",
        1u64,
        &accounting.progress.through_publication_command,
    ))?));
    record.mapping_digest = hex::encode(Sha256::digest(serde_json::to_vec(&(
        "ordinary-blocker-accounting-progress/v1",
        &accounting,
    ))?));
    record.accounting = Some(accounting.clone());
    accounting.validate(&record)?;
    record.mac = hex::encode(checkpoint_mac(key, &record)?.finalize().into_bytes());
    Ok(record)
}

#[cfg(test)]
#[path = "ordinary_archive_blockers_tests.rs"]
mod tests;

pub(in crate::ordinary_archive) use resolution::capture_blocker_controls;
