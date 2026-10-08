//! Bounded cutover accounting and process-local request freshness. No migration
//! source, persisted readiness JSON, renderer UUID or old session can mint Fresh.
use super::*;
use crate::{AuthenticatedAnchoredProjection, DirectChatWriterKeyObservation};
const PAGE_ENTRIES: usize = 8;
const CONSUMER_PROTOCOL: u32 = 1;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveActivationAnchor {
    publication: Uuid,
    root_revision: u64,
    body_revision: u64,
    minimum_schema: i64,
    consumer_protocol: u32,
    native_observation_digest: String,
}
impl ArchiveActivationAnchor {
    pub(in crate::ordinary_archive::migration::bodies) fn validate_checkpoint(
        &self,
        record: &BodyCheckpoint,
    ) -> Result<()> {
        if self.publication != record.publication_id
            || self.root_revision != record.root_revision
            || self.body_revision == 0
            || self.minimum_schema != 7
            || self.consumer_protocol != CONSUMER_PROTOCOL
            || !hash(&self.native_observation_digest)
            || record.resolution.is_some()
            || record.project_id.is_some()
            || record.binding_digest.is_some()
            || record.quarantine.is_some()
            || record
                .accounting
                .as_ref()
                .is_none_or(|a| !a.progress.complete)
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
}
#[derive(Clone, Serialize)]
struct ScanBinding {
    instance: Uuid,
    epoch: Uuid,
    manifest: String,
    checkpoint: Uuid,
    checkpoint_revision: u64,
    root_revision: u64,
    ledger: Option<NodeRef>,
    scopes: Option<NodeRef>,
    entries: u64,
    application_blockers: u64,
    native_digest: String,
}
/// Sequential metadata-only scan. It carries no execution/admission capability.
pub struct ArchiveActivationScan {
    binding: ScanBinding,
    after: Option<String>,
    visited: u64,
    stale: u64,
    seal: Vec<u8>,
}
#[derive(Debug)]
pub struct ArchiveActivationScanPage {
    pub inspected: u64,
    pub stale_original_quarantines: Vec<Uuid>,
    pub complete: bool,
}
/// Exact completed scan and current native observation binding; not a saved flag.
pub struct ArchiveActivationReadiness {
    binding: ScanBinding,
    publication: Uuid,
    seal: Vec<u8>,
}
impl ArchiveActivationReadiness {
    pub fn publication_id(&self) -> Uuid {
        self.publication
    }
    pub fn epoch(&self) -> Uuid {
        self.binding.epoch
    }
    pub fn application_blocker_count(&self) -> u64 {
        self.binding.application_blockers
    }
    pub fn native_observation_digest(&self) -> &str {
        &self.binding.native_digest
    }
    pub fn consumer_protocol(&self) -> u32 {
        CONSUMER_PROTOCOL
    }
}
fn sealed(key: &[u8; 32], domain: &[u8], value: &impl Serialize) -> Result<Hmac<Sha256>> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
    mac.update(b"CodeSwitchOS/ordinary-archive/activation/v1\0");
    mac.update(domain);
    mac.update(&[0]);
    mac.update(&serde_json::to_vec(value)?);
    Ok(mac)
}
impl ArchiveActivationScan {
    fn mac(&self, key: &[u8; 32]) -> Result<Hmac<Sha256>> {
        sealed(
            key,
            b"scan",
            &(&self.binding, &self.after, self.visited, self.stale),
        )
    }
}
impl ArchiveActivationReadiness {
    fn mac(&self, key: &[u8; 32]) -> Result<Hmac<Sha256>> {
        sealed(key, b"ready", &(&self.binding, self.publication))
    }
}
fn native(
    c: &Connection,
    key: &[u8; 32],
    writers: &DirectChatWriterKeyObservation,
    activity: Option<&AuthenticatedAnchoredProjection>,
) -> Result<String> {
    inventory::validate_direct_chat_writer_keys_in(c, key, writers)?;
    if let Some(activity) = activity {
        if activity.primary_key() != "project.activity.commit-head.v1"
            || activity.companion_key() != "project.activity.registry.v1"
        {
            return Err(Error::InvalidInput);
        }
        inventory::validate_anchored_projection_in(c, key, activity)?;
    }
    resolution::native_digest(writers, activity)
}
fn no_activation(c: &Connection) -> Result<()> {
    match publication::activation(c) {
        Err(Error::RequestClaimArchiveUnavailable) => Ok(()),
        Err(e) => Err(e),
        Ok(_) => Err(Error::RequestClaimArchiveUnavailable),
    }
}
fn binding(
    c: &Connection,
    key: &[u8; 32],
    instance: Uuid,
    native_digest: String,
) -> Result<ScanBinding> {
    no_activation(c)?;
    let head = head(c, key)?;
    let accounting = head
        .record
        .accounting
        .as_ref()
        .filter(|a| a.progress.complete)
        .ok_or(Error::RequestClaimArchiveUnavailable)?;
    let (_, root_revision, command) =
        request_claims::historical_root_state(c, key)?.ok_or(Error::IntegrityFailed)?;
    if command != head.record.publication_id.to_string()
        || !head.identity.identity_scan_complete
        || !head.record.progress.source_item_scan_complete
    {
        return Err(Error::IntegrityFailed);
    }
    let entries = accounting.ledger.as_ref().map_or(0, |root| root.entries);
    if entries != accounting.progress.accounted_quarantines {
        return Err(Error::IntegrityFailed);
    }
    let pages = Pages::new(
        c,
        head.freeze.manifest.epoch,
        &accounting.progress.manifest_digest,
    );
    Ok(ScanBinding {
        instance,
        epoch: head.freeze.manifest.epoch,
        manifest: accounting.progress.manifest_digest.clone(),
        checkpoint: head.record.publication_id,
        checkpoint_revision: head.revision,
        root_revision,
        ledger: accounting.ledger.clone(),
        scopes: accounting.scopes.clone(),
        entries,
        application_blockers: count(&pages, &accounting.scopes, "a")?,
        native_digest,
    })
}
fn verify_binding(c: &Connection, key: &[u8; 32], expected: &ScanBinding) -> Result<()> {
    let actual = binding(c, key, expected.instance, expected.native_digest.clone())?;
    if serde_json::to_vec(&actual)? != serde_json::to_vec(expected)? {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
fn binding_digest(value: &ScanBinding) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(&(
        "archive-activation-readiness/v1",
        value,
    ))?)))
}
impl Store {
    pub fn begin_archive_activation_scan(
        &self,
        dispatch: &DispatchGuard<'_>,
        writers: &DirectChatWriterKeyObservation,
        activity: Option<&AuthenticatedAnchoredProjection>,
    ) -> Result<ArchiveActivationScan> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let binding = binding(
            &tx,
            &self.key,
            self.archive_instance,
            native(&tx, &self.key, writers, activity)?,
        )?;
        let mut scan = ArchiveActivationScan {
            binding,
            after: None,
            visited: 0,
            stale: 0,
            seal: vec![],
        };
        scan.seal = scan.mac(&self.key)?.finalize().into_bytes().to_vec();
        tx.commit()?;
        Ok(scan)
    }
    /// Every original quarantine receipt is visited; a missing subtree, receipt,
    /// count mismatch or stale native capture cannot become an empty page.
    pub fn step_archive_activation_scan(
        &self,
        dispatch: &DispatchGuard<'_>,
        scan: &mut ArchiveActivationScan,
    ) -> Result<ArchiveActivationScanPage> {
        self.dispatch_gate.validate(dispatch)?;
        if scan.binding.instance != self.archive_instance {
            return Err(Error::IntegrityFailed);
        }
        scan.mac(&self.key)?
            .verify_slice(&scan.seal)
            .map_err(|_| Error::IntegrityFailed)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        verify_binding(&tx, &self.key, &scan.binding)?;
        let pages = Pages::new(&tx, scan.binding.epoch, &scan.binding.manifest);
        let entries = pages.page(
            &scan.binding.ledger,
            TreeKind::Quarantines,
            scan.after.as_deref(),
            PAGE_ENTRIES,
        )?;
        if scan.visited > scan.binding.entries
            || (entries.is_empty() && scan.visited != scan.binding.entries)
        {
            return Err(Error::IntegrityFailed);
        }
        let mut stale = vec![];
        let mut after = scan.after.clone();
        let mut bytes = 0usize;
        for (id, value) in &entries {
            let EntryValue::Quarantine(value) = value else {
                return Err(Error::IntegrityFailed);
            };
            if id != &value.original_publication.to_string() {
                return Err(Error::IntegrityFailed);
            }
            let (proof, original) = original(&tx, &self.key, value.original_publication)?
                .ok_or(Error::IntegrityFailed)?;
            bytes = bytes
                .checked_add(serde_json::to_vec(&proof.projection)?.len())
                .ok_or(Error::InvalidInput)?;
            if bytes > MAX_COMMIT_BYTES
                || proof.result.revision != value.original_revision
                || original.quarantine != Some(value.reason)
                || original.item_digest != value.item_digest
                || source_digest(original.source.as_ref().ok_or(Error::IntegrityFailed)?)?
                    != value.source_digest
            {
                return Err(Error::IntegrityFailed);
            }
            validate_ledger_resolution(&tx, &self.key, value)?;
            if value.latest_resolution.as_ref().is_some_and(|r| {
                !matches!(r.outcome, ArchiveOwnershipOutcome::Unknown)
                    && r.native_observation_digest != scan.binding.native_digest
            }) {
                stale.push(value.original_publication);
            }
            after = Some(id.clone());
        }
        let visited = scan
            .visited
            .checked_add(entries.len() as u64)
            .filter(|n| *n <= scan.binding.entries)
            .ok_or(Error::IntegrityFailed)?;
        let stale_total = scan
            .stale
            .checked_add(stale.len() as u64)
            .ok_or(Error::IntegrityFailed)?;
        let mut next = ArchiveActivationScan {
            binding: scan.binding.clone(),
            after,
            visited,
            stale: stale_total,
            seal: vec![],
        };
        next.seal = next.mac(&self.key)?.finalize().into_bytes().to_vec();
        tx.commit()?;
        *scan = next;
        Ok(ArchiveActivationScanPage {
            inspected: entries.len() as u64,
            stale_original_quarantines: stale,
            complete: visited == scan.binding.entries,
        })
    }
    pub fn finish_archive_activation_scan(
        &self,
        dispatch: &DispatchGuard<'_>,
        scan: ArchiveActivationScan,
        writers: &DirectChatWriterKeyObservation,
        activity: Option<&AuthenticatedAnchoredProjection>,
    ) -> Result<ArchiveActivationReadiness> {
        self.dispatch_gate.validate(dispatch)?;
        if scan.binding.instance != self.archive_instance {
            return Err(Error::IntegrityFailed);
        }
        scan.mac(&self.key)?
            .verify_slice(&scan.seal)
            .map_err(|_| Error::IntegrityFailed)?;
        if scan.visited != scan.binding.entries
            || scan.stale != 0
            || (activity.is_none() && scan.binding.application_blockers == 0)
        {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        verify_binding(&tx, &self.key, &scan.binding)?;
        if native(&tx, &self.key, writers, activity)? != scan.binding.native_digest {
            return Err(Error::IntegrityFailed);
        }
        let mut ready = ArchiveActivationReadiness {
            binding: scan.binding,
            publication: Uuid::new_v4(),
            seal: vec![],
        };
        ready.seal = ready.mac(&self.key)?.finalize().into_bytes().to_vec();
        tx.commit()?;
        Ok(ready)
    }
}

/// Authenticate the activation's retained migration root independently of the
/// advancing live root. Full database/backup rollback remains a freshness boundary.
pub(in crate::ordinary_archive) fn migration_root_state(
    c: &Connection,
    key: &[u8; 32],
) -> Result<Option<(Uuid, u64, String)>> {
    match publication::activation(c) {
        Err(Error::RequestClaimArchiveUnavailable) => request_claims::historical_root_state(c, key),
        Err(error) => Err(error),
        Ok(value) => match &value.migration {
            None => request_claims::historical_root_state(c, key), // dormant test/legacy metadata is not a session
            Some(anchor) => {
                validate_activation(c, key, &value, anchor)?;
                Ok(Some((
                    value.epoch,
                    anchor.root_revision,
                    anchor.publication.to_string(),
                )))
            }
        },
    }
}
fn validate_activation(
    c: &Connection,
    key: &[u8; 32],
    value: &publication::Activation,
    anchor: &ArchiveActivationAnchor,
) -> Result<()> {
    if anchor.publication.is_nil()
        || anchor.root_revision == 0
        || anchor.body_revision == 0
        || anchor.minimum_schema != 7
        || anchor.consumer_protocol != CONSUMER_PROTOCOL
        || !hash(&anchor.native_observation_digest)
    {
        return Err(Error::IntegrityFailed);
    }
    request_claims::authenticate_root_anchor(
        c,
        key,
        value.epoch,
        anchor.root_revision,
        anchor.publication,
    )?;
    let (proof, record) = original(c, key, anchor.publication)?.ok_or(Error::IntegrityFailed)?;
    if proof.result.revision != anchor.body_revision
        || record.root_revision != anchor.root_revision
        || record.activation.as_ref() != Some(anchor)
        || record.progress.manifest_digest != value.manifest_digest
        || record
            .accounting
            .as_ref()
            .is_none_or(|a| !a.progress.complete)
        || hex::encode(Sha256::digest(serde_json::to_vec(&proof.projection)?))
            != value.checkpoint_digest
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
/// Authenticated cutover metadata for choosing source segments. This is not
/// an execution, freshness, or restore permission and has no saved constructor.
pub struct ArchiveActivationObservation {
    epoch: Uuid,
    activation: Uuid,
    outbox_through_revision: u64,
}
impl ArchiveActivationObservation {
    pub fn epoch(&self) -> Uuid {
        self.epoch
    }
    pub fn activation_id(&self) -> Uuid {
        self.activation
    }
    pub fn frozen_outbox_through_revision(&self) -> u64 {
        self.outbox_through_revision
    }
}
fn activation_observation(
    c: &Connection,
    key: &[u8; 32],
) -> Result<Option<ArchiveActivationObservation>> {
    let version: i64 = c.query_row(
        "SELECT version FROM storage_format_versions WHERE format='direct_chat_journal'",
        [],
        |r| r.get(0),
    )?;
    let value = match publication::activation(c) {
        Err(Error::RequestClaimArchiveUnavailable)
            if version == DIRECT_CHAT_JOURNAL_DEFAULT_FORMAT =>
        {
            return Ok(None)
        }
        Err(Error::RequestClaimArchiveUnavailable) => return Err(Error::IntegrityFailed),
        Err(error) => return Err(error),
        Ok(value) => value,
    };
    if version != DIRECT_CHAT_JOURNAL_ACTIVATED_FORMAT {
        return Err(Error::IntegrityFailed);
    }
    let anchor = value.migration.as_ref().ok_or(Error::IntegrityFailed)?;
    validate_activation(c, key, &value, anchor)?;
    let freeze = source_owner::metadata_freeze(c, key)?;
    if freeze.manifest.epoch != value.epoch || freeze.manifest.digest()? != value.manifest_digest {
        return Err(Error::IntegrityFailed);
    }
    Ok(Some(ArchiveActivationObservation {
        epoch: value.epoch,
        activation: anchor.publication,
        outbox_through_revision: freeze.manifest.outbox_stages.through_revision,
    }))
}
/// Called by every keyed open/backup/restore verifier. A format marker may
/// neither invent activation nor downgrade a retained activation to legacy.
pub(crate) fn verify_activation_format(
    c: &Connection,
    key: &[u8; 32],
    activated: bool,
) -> Result<()> {
    if activated {
        activation_observation(c, key)?.ok_or(Error::IntegrityFailed)?;
    } else {
        // Authenticate the independent retained body anchor too. Losing every
        // activation locator plus downgrading this format row cannot make an
        // activated migration root appear to be a legacy-only store.
        match publication::activation(c) {
            Err(Error::RequestClaimArchiveUnavailable) => {}
            Ok(value) if value.migration.is_none() => {}
            _ => return Err(Error::IntegrityFailed),
        }
    }
    Ok(())
}
impl Store {
    /// None proves no recorded activation in this snapshot. Lost/corrupt
    /// retained activation or a mismatched compatibility marker is an error.
    pub fn read_archive_activation_with_dispatch(
        &self,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<Option<ArchiveActivationObservation>> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let result = activation_observation(&tx, &self.key)?;
        tx.commit()?;
        Ok(result)
    }
}
/// Native process-local admission epoch. It never revives after reopen/restore.
pub struct ArchiveNativeSession {
    epoch: Uuid,
    activation: Uuid,
    instance: Uuid,
    seal: Vec<u8>,
}
impl ArchiveNativeSession {
    pub fn epoch(&self) -> Uuid {
        self.epoch
    }
    pub fn activation_id(&self) -> Uuid {
        self.activation
    }
    fn mac(&self, key: &[u8; 32]) -> Result<Hmac<Sha256>> {
        sealed(
            key,
            b"native-session",
            &(
                self.epoch,
                self.activation,
                self.instance,
                CONSUMER_PROTOCOL,
            ),
        )
    }
}
fn session(c: &Connection, store: &Store) -> Result<ArchiveNativeSession> {
    let value = publication::activation(c)?;
    let anchor = value
        .migration
        .as_ref()
        .ok_or(Error::RequestClaimArchiveUnavailable)?;
    validate_activation(c, &store.key, &value, anchor)?;
    activation_observation(c, &store.key)?.ok_or(Error::IntegrityFailed)?;
    let mut result = ArchiveNativeSession {
        epoch: value.epoch,
        activation: anchor.publication,
        instance: store.archive_instance,
        seal: vec![],
    };
    result.seal = result.mac(&store.key)?.finalize().into_bytes().to_vec();
    Ok(result)
}
impl Store {
    /// The native caller must hold its real producer-quiescence/consumer fence
    /// through this call. The callback validates current CoreSession and all
    /// native owners over the exact rechecked captures. A protocol integer or
    /// persisted ready flag is not accepted instead of that native operation.
    #[allow(clippy::too_many_arguments)]
    pub fn activate_ordinary_archive(
        &self,
        dispatch: &DispatchGuard<'_>,
        ready: &ArchiveActivationReadiness,
        writers: &DirectChatWriterKeyObservation,
        activity: Option<&AuthenticatedAnchoredProjection>,
        queries: &[ArchiveActivationOwnerQuery],
        native_cutover: impl FnOnce(
            &ArchiveActivationReadiness,
            &DirectChatWriterKeyObservation,
            Option<&AuthenticatedAnchoredProjection>,
            &ArchiveActivationOwnerCoverage,
        ) -> Result<()>,
    ) -> Result<ArchiveNativeSession> {
        self.activate_ordinary_archive_observed(
            dispatch,
            ready,
            writers,
            activity,
            queries,
            native_cutover,
            |_| Ok(()),
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn activate_ordinary_archive_observed(
        &self,
        dispatch: &DispatchGuard<'_>,
        ready: &ArchiveActivationReadiness,
        writers: &DirectChatWriterKeyObservation,
        activity: Option<&AuthenticatedAnchoredProjection>,
        queries: &[ArchiveActivationOwnerQuery],
        native_cutover: impl FnOnce(
            &ArchiveActivationReadiness,
            &DirectChatWriterKeyObservation,
            Option<&AuthenticatedAnchoredProjection>,
            &ArchiveActivationOwnerCoverage,
        ) -> Result<()>,
        mut observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<ArchiveNativeSession> {
        self.dispatch_gate.validate(dispatch)?;
        if ready.binding.instance != self.archive_instance {
            return Err(Error::IntegrityFailed);
        }
        ready
            .mac(&self.key)?
            .verify_slice(&ready.seal)
            .map_err(|_| Error::IntegrityFailed)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        observer(observation::CommitBoundary::TransactionOpened)?;
        // A lost acknowledgement may return the same process's session only
        // after original activation authentication; no source work is replayed.
        if let Ok(value) = publication::activation(&tx) {
            if value
                .migration
                .as_ref()
                .is_none_or(|a| a.publication != ready.publication)
            {
                return Err(Error::IntegrityFailed);
            }
            let result = session(&tx, self)?;
            tx.commit()?;
            return Ok(result);
        }
        verify_binding(&tx, &self.key, &ready.binding)?;
        if native(&tx, &self.key, writers, activity)? != ready.binding.native_digest {
            return Err(Error::IntegrityFailed);
        }
        let owners = owner_coverage(&tx, &self.key, ready, queries)?;
        native_cutover(ready, writers, activity, &owners)?;
        let AccountingHead {
            freeze,
            revision,
            identity_revision,
            identity,
            mut record,
        } = head(&tx, &self.key)?;
        let root_revision = ready
            .binding
            .root_revision
            .checked_add(1)
            .ok_or(Error::InvalidInput)?;
        let next_body = revision.checked_add(1).ok_or(Error::InvalidInput)?;
        record.publication_id = ready.publication;
        record.root_revision = root_revision;
        record.project_id = None;
        record.originating_request_id = None;
        record.binding_digest = None;
        record.quarantine = None;
        record.resolution = None;
        record.item_ordinal = 0;
        record.item_digest = binding_digest(&ready.binding)?;
        record.mapping_digest = hex::encode(Sha256::digest(serde_json::to_vec(&(
            "archive-native-cutover/v1",
            ready.publication,
            &ready.binding.native_digest,
            CONSUMER_PROTOCOL,
        ))?));
        let anchor = ArchiveActivationAnchor {
            publication: ready.publication,
            root_revision,
            body_revision: next_body,
            minimum_schema: 7,
            consumer_protocol: CONSUMER_PROTOCOL,
            native_observation_digest: ready.binding.native_digest.clone(),
        };
        record.activation = Some(anchor.clone());
        record.mac = hex::encode(checkpoint_mac(&self.key, &record)?.finalize().into_bytes());
        let checkpoint = serde_json::to_value(record)?;
        let value = publication::Activation {
            format: INDEXED_RECORD_FORMAT,
            epoch: freeze.manifest.epoch,
            manifest_digest: ready.binding.manifest.clone(),
            checkpoint_digest: hex::encode(Sha256::digest(serde_json::to_vec(&checkpoint)?)),
            migration: Some(anchor),
        };
        let owner = application();
        let metadata = publication::historical::HistoricalMetadata {
            key: publication::ACTIVATION_KEY.into(),
            command: format!("archive-activation:{}", ready.publication),
            value: serde_json::to_value(value)?,
            inventory: CommitInventory {
                primary: owner.clone(),
                command: owner,
                companions: Default::default(),
                events: vec![],
            },
        };
        let identity_value = identities::body_checkpoint_value(
            &self.key,
            identity,
            root_revision,
            ready.publication,
            next_body,
        )?;
        let claim = request_claims::prepare_historical_checkpoint(
            &tx,
            &self.key,
            freeze.manifest.epoch,
            ready.publication,
        )?;
        HistoricalBatch::empty()
            .with_metadata(vec![metadata])?
            .apply(
                &tx,
                &self.key,
                ready.publication,
                revision,
                &checkpoint,
                identity_revision,
                &identity_value,
                &[],
                &claim,
                &mut observer,
            )?;
        if tx.execute("UPDATE storage_format_versions SET version=?1 WHERE format='direct_chat_journal' AND version=?2", params![DIRECT_CHAT_JOURNAL_ACTIVATED_FORMAT,DIRECT_CHAT_JOURNAL_DEFAULT_FORMAT])? != 1 {
            return Err(Error::IntegrityFailed);
        }
        let result = session(&tx, self)?;
        observer(observation::CommitBoundary::BeforeCommit)?;
        tx.commit()?;
        observer(observation::CommitBoundary::Committed)?;
        Ok(result)
    }
    /// Reopen grants only a new process-local UUID-minting session. Old handles
    /// remain historical; native runtime admission/recovery fences still apply.
    pub fn open_archive_native_session(
        &self,
        dispatch: &DispatchGuard<'_>,
        native_runtime: impl FnOnce() -> Result<()>,
    ) -> Result<ArchiveNativeSession> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let result = session(&tx, self)?;
        native_runtime()?;
        tx.commit()?;
        Ok(result)
    }
}

/// Native selection only; each answer is independently authenticated by Store.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ArchiveActivationOwnerQuery {
    pub project_id: Uuid,
    pub conversation_id: Uuid,
}
pub struct ArchiveActivationConversationCoverage {
    blocked: bool,
    active: Option<ActiveTurnRecord>,
}
impl ArchiveActivationConversationCoverage {
    pub fn is_blocked(&self) -> bool {
        self.blocked
    }
    /// None means no authenticated pointer, never proved settlement.
    pub fn active_record(&self) -> Option<&ActiveTurnRecord> {
        self.active.as_ref()
    }
}
/// Constructed only inside the final transaction; no serialized constructor.
pub struct ArchiveActivationOwnerCoverage {
    values: std::collections::BTreeMap<
        ArchiveActivationOwnerQuery,
        ArchiveActivationConversationCoverage,
    >,
}
impl ArchiveActivationOwnerCoverage {
    pub fn conversation(
        &self,
        project: Uuid,
        conversation: Uuid,
    ) -> Option<&ArchiveActivationConversationCoverage> {
        self.values.get(&ArchiveActivationOwnerQuery {
            project_id: project,
            conversation_id: conversation,
        })
    }
}
fn owner_coverage(
    c: &Connection,
    key: &[u8; 32],
    ready: &ArchiveActivationReadiness,
    queries: &[ArchiveActivationOwnerQuery],
) -> Result<ArchiveActivationOwnerCoverage> {
    if queries.len() > 4096 {
        return Err(Error::InvalidInput);
    }
    let mut values = std::collections::BTreeMap::new();
    let mut bytes = 0usize;
    let start = std::time::Instant::now();
    let pages = Pages::new(c, ready.binding.epoch, &ready.binding.manifest);
    for query in queries {
        if query.project_id.is_nil()
            || query.conversation_id.is_nil()
            || values.contains_key(query)
            || start.elapsed() > std::time::Duration::from_secs(5)
        {
            return Err(Error::InvalidInput);
        }
        let scope = ArchiveBlockerQuery::Conversation {
            project_id: query.project_id,
            conversation_id: query.conversation_id,
        };
        let mut blocked = false;
        for scope_key in scope.keys()? {
            blocked |= count(&pages, &ready.binding.scopes, &scope_key)? > 0;
        }
        let record = ActiveTurnRecord {
            format: INDEXED_RECORD_FORMAT,
            project_id: query.project_id,
            conversation_id: query.conversation_id,
            identity: None,
        };
        let active = match publication::bound_head_in(
            c,
            key,
            &record.key(),
            &InventoryOwnership::project(query.project_id.to_string()),
        )? {
            None => None,
            Some(proof) => {
                bytes = bytes
                    .checked_add(serde_json::to_vec(&proof.projection)?.len())
                    .filter(|n| *n <= 32 * 1024 * 1024)
                    .ok_or(Error::InvalidInput)?;
                let active: ActiveTurnRecord = serde_json::from_value(proof.projection)?;
                active.validate()?;
                if active.project_id != query.project_id
                    || active.conversation_id != query.conversation_id
                {
                    return Err(Error::IntegrityFailed);
                }
                if let Some(identity) = &active.identity {
                    historical_identity(c, key, identity)?;
                }
                Some(active)
            }
        };
        values.insert(
            query.clone(),
            ArchiveActivationConversationCoverage { blocked, active },
        );
    }
    Ok(ArchiveActivationOwnerCoverage { values })
}

/// One native-minted logical request. Consume once; after an uncertain reply,
/// recover by its original UUID instead of minting another attempt.
#[derive(Clone, Copy, Serialize)]
enum ArchiveRequestOrigin {
    ExistingConversation,
    NewConversation,
}
pub struct ArchiveNewRequestIntent {
    origin: ArchiveRequestOrigin,
    instance: Uuid,
    activation: Uuid,
    epoch: Uuid,
    request: Uuid,
    project: Uuid,
    conversation: Uuid,
    turn: Uuid,
    seal: Vec<u8>,
}
impl ArchiveNewRequestIntent {
    pub fn request_id(&self) -> Uuid {
        self.request
    }
    pub fn epoch(&self) -> Uuid {
        self.epoch
    }
    pub fn project_id(&self) -> Uuid {
        self.project
    }
    pub fn conversation_id(&self) -> Uuid {
        self.conversation
    }
    pub fn turn_id(&self) -> Uuid {
        self.turn
    }
    pub(in crate::ordinary_archive) fn is_native_new_conversation(&self) -> bool {
        matches!(self.origin, ArchiveRequestOrigin::NewConversation)
    }
    fn mac(&self, key: &[u8; 32]) -> Result<Hmac<Sha256>> {
        sealed(
            key,
            b"new-native-request",
            &(
                self.origin,
                self.instance,
                self.activation,
                self.epoch,
                self.request,
                self.project,
                self.conversation,
                self.turn,
            ),
        )
    }
}
impl Store {
    pub fn mint_native_archive_request(
        &self,
        dispatch: &DispatchGuard<'_>,
        native: &ArchiveNativeSession,
        project: Uuid,
        conversation: Uuid,
        turn: Uuid,
    ) -> Result<ArchiveNewRequestIntent> {
        self.mint_archive_request(
            dispatch,
            native,
            project,
            conversation,
            turn,
            ArchiveRequestOrigin::ExistingConversation,
        )
    }
    /// Only this native factory creates a new conversation origin. A selected
    /// or renderer-supplied missing conversation never acquires this meaning.
    pub fn mint_native_archive_conversation_request(
        &self,
        dispatch: &DispatchGuard<'_>,
        native: &ArchiveNativeSession,
        project: Uuid,
        turn: Uuid,
    ) -> Result<ArchiveNewRequestIntent> {
        self.mint_archive_request(
            dispatch,
            native,
            project,
            Uuid::new_v4(),
            turn,
            ArchiveRequestOrigin::NewConversation,
        )
    }
    fn mint_archive_request(
        &self,
        dispatch: &DispatchGuard<'_>,
        native: &ArchiveNativeSession,
        project: Uuid,
        conversation: Uuid,
        turn: Uuid,
        origin: ArchiveRequestOrigin,
    ) -> Result<ArchiveNewRequestIntent> {
        self.dispatch_gate.validate(dispatch)?;
        native
            .mac(&self.key)?
            .verify_slice(&native.seal)
            .map_err(|_| Error::IntegrityFailed)?;
        if native.instance != self.archive_instance
            || [project, conversation, turn].iter().any(Uuid::is_nil)
        {
            return Err(Error::IntegrityFailed);
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let current = session(&tx, self)?;
        if current.epoch != native.epoch || current.activation != native.activation {
            return Err(Error::IntegrityFailed);
        }
        resolution::active_lifecycle(&tx, project)?;
        if self.archive_scope_blocked_in(&tx, project, conversation)? {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        let mut intent = ArchiveNewRequestIntent {
            origin,
            instance: self.archive_instance,
            activation: current.activation,
            epoch: current.epoch,
            request: Uuid::new_v4(),
            project,
            conversation,
            turn,
            seal: vec![],
        };
        intent.seal = intent.mac(&self.key)?.finalize().into_bytes().to_vec();
        tx.commit()?;
        Ok(intent)
    }
    pub(in crate::ordinary_archive) fn validate_archive_intent_in(
        &self,
        c: &Connection,
        intent: &ArchiveNewRequestIntent,
    ) -> Result<()> {
        intent
            .mac(&self.key)?
            .verify_slice(&intent.seal)
            .map_err(|_| Error::IntegrityFailed)?;
        let current = session(c, self)?;
        if intent.instance != self.archive_instance
            || intent.activation != current.activation
            || intent.epoch != current.epoch
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
    pub(in crate::ordinary_archive) fn validate_archive_new_intent_in(
        &self,
        c: &Connection,
        intent: &ArchiveNewRequestIntent,
        spec: &RequestClaimSpec,
    ) -> Result<()> {
        self.validate_archive_intent_in(c, intent)?;
        if (
            intent.epoch,
            intent.request,
            intent.project,
            intent.conversation,
            intent.turn,
        ) != (
            spec.epoch,
            spec.request_id,
            spec.project_id,
            spec.conversation_id,
            spec.turn_id,
        ) {
            return Err(Error::IntegrityFailed);
        }
        // Occupied originals retain the existing immutable-only retry path.
        // First publication must independently recheck origin and absence.
        if !matches!(
            request_claims::inspect_request_claim_in(c, &self.key, intent.project, intent.request)?,
            RequestClaimInspection::Occupied { .. }
        ) {
            reads::append::validate_append_origin_in(self, c, intent)?;
        }
        Ok(())
    }
}
