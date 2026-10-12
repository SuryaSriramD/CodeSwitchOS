//! Narrow metadata bootstrap derived from the actual current-open creation.
//! Historical anchors, restored stores and a partial native task collection
//! cannot issue it. A persisted descriptor permits only its original metadata
//! recovery; it never recreates the creation owner or a provider/writer grant.
use super::*;
use crate::commit_engine::execution_receipts::{self, census_range::fresh_archive};
use crate::CurrentReleaseBase;
use std::time::{Duration, Instant};
const COHORT_KEY: &str = "release.cohort.enrollment.v1";
const COHORT_COMMAND: &str = "release-cohort:enrollment:v1";
const CLOSED_DOMAIN: &str = "CodeSwitchOS/fresh-archive/empty-closed-recipe/v1";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Descriptor {
    format: u32,
    creation_instance: Uuid,
    anchor_digest: String,
    creation_digest: String,
    cohort_request: Uuid,
    original: Uuid,
    epoch: Uuid,
    validation_original: Uuid,
    accounting_original: Uuid,
    activation_original: Uuid,
    directory_binding: String,
    closed_source_digest: String,
    seal: String,
}
impl Descriptor {
    fn mac(&self, key: &[u8; 32], freeze: &ArchiveMigrationFreeze) -> Result<Hmac<Sha256>> {
        let mut value = self.clone();
        value.seal.clear();
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
        mac.update(b"CodeSwitchOS/fresh-archive/bootstrap-descriptor/v1\0");
        mac.update(&serde_json::to_vec(&(value, freeze))?);
        Ok(mac)
    }
    pub(super) fn authenticate(
        &self,
        key: &[u8; 32],
        freeze: &ArchiveMigrationFreeze,
    ) -> Result<()> {
        let originals = [
            self.original,
            self.validation_original,
            self.accounting_original,
            self.activation_original,
        ];
        if self.format != 1
            || self.creation_instance.is_nil()
            || self.cohort_request.is_nil()
            || self.epoch.is_nil()
            || originals
                .iter()
                .any(|id| id.is_nil() || id.get_version_num() != 4)
            || originals
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != originals.len()
            || [
                &self.anchor_digest,
                &self.creation_digest,
                &self.directory_binding,
                &self.closed_source_digest,
                &self.seal,
            ]
            .iter()
            .any(|v| !hash(v))
            || freeze != &self.freeze()?
        {
            return Err(Error::IntegrityFailed);
        }
        self.mac(key, freeze)?
            .verify_slice(&hex::decode(&self.seal).map_err(|_| Error::IntegrityFailed)?)
            .map_err(|_| Error::IntegrityFailed)
    }
    fn freeze(&self) -> Result<ArchiveMigrationFreeze> {
        let manifest = MigrationManifest {
            format: FORMAT,
            epoch: self.epoch,
            restore_policy: RestorePolicy::HistoricalOnlyUntilNativeFreshness,
            journal: frozen(SourceNamespace::Journal, None),
            outbox_stages: frozen(SourceNamespace::OutboxStages, None),
            evidence_backfill_through_journal_revision: 0,
            legacy_import_digest: hex::encode(Sha256::digest(serde_json::to_vec(&(
                CLOSED_DOMAIN,
                &self.anchor_digest,
                &self.creation_digest,
                self.cohort_request,
                &self.closed_source_digest,
            ))?)),
        };
        manifest.validate()?;
        Ok(ArchiveMigrationFreeze {
            manifest,
            journal_original: None,
            outbox_original: None,
        })
    }
}
struct Budget {
    began: Instant,
    bytes: usize,
}
impl Budget {
    fn new() -> Self {
        Self {
            began: Instant::now(),
            bytes: 0,
        }
    }
    fn add(&mut self, bytes: usize) -> Result<()> {
        self.bytes = self.bytes.checked_add(bytes).ok_or(Error::InvalidInput)?;
        if self.bytes > 32 * 1024 * 1024 || self.began.elapsed() > Duration::from_secs(5) {
            return Err(Error::InvalidInput);
        }
        Ok(())
    }
}
/// One-use derivative of this open's actual exclusive creation. No Clone,
/// serializer or path/UUID constructor. Every fixed original is allocated now,
/// before enrollment or any metadata persistence can lose its reply.
#[cfg(unix)]
pub struct FreshArchiveBootstrap {
    instance: Uuid,
    anchor: String,
    creation_digest: String,
    original: Uuid,
    epoch: Uuid,
    validation: Uuid,
    accounting: Uuid,
    activation: Uuid,
    files: crate::blobs::inventory::Inventory,
}
/// A prepared native recipe. This is deliberately not archive readiness or a
/// consumer cutover grant. Production must qualify consumers before persisting
/// its freeze, since an unfinished freeze fences the legacy writer.
#[cfg(unix)]
pub struct PendingFreshArchiveBootstrap {
    instance: Uuid,
    descriptor: Descriptor,
    freeze: ArchiveMigrationFreeze,
    files: crate::blobs::inventory::Inventory,
    attempted: bool,
}
#[cfg(unix)]
impl PendingFreshArchiveBootstrap {
    pub fn original_request_id(&self) -> Uuid {
        self.descriptor.original
    }
}
/// Authenticated original metadata recovery only. It is not a restored live
/// creation observation and has no inference, writer or request-minting API.
#[cfg(unix)]
pub struct FreshArchiveBootstrapRecovery {
    instance: Uuid,
    descriptor: Descriptor,
    freeze: ArchiveMigrationFreeze,
    files: crate::blobs::inventory::Inventory,
    metadata_complete: bool,
    attempted: bool,
}
#[cfg(unix)]
impl FreshArchiveBootstrapRecovery {
    pub fn original_request_id(&self) -> Uuid {
        self.descriptor.original
    }
    pub fn epoch(&self) -> Uuid {
        self.freeze.manifest.epoch
    }
    /// Historical validation/accounting only, never consumer activation.
    pub fn metadata_complete(&self) -> bool {
        self.metadata_complete
    }
    pub fn revalidate(
        &self,
        store: &Store,
        dispatch: &DispatchGuard<'_>,
        base: &CurrentReleaseBase<'_, '_>,
    ) -> Result<()> {
        base.revalidate_with_dispatch(store, dispatch)
            .map_err(|_| Error::IntegrityFailed)?;
        if self.instance != store.archive_instance {
            return Err(Error::IntegrityFailed);
        }
        let mut budget = Budget::new();
        let c = store.lock()?;
        verify_original(&c, &store.key, &self.descriptor, &self.freeze, &mut budget)?;
        self.files.binding()?;
        budget.add(0)?;
        drop(c);
        base.revalidate_with_dispatch(store, dispatch)
            .map_err(|_| Error::IntegrityFailed)
    }
}
fn formats(c: &Connection, budget: &mut Budget) -> Result<()> {
    const EXPECTED: [(&str, i64); 8] = [
        ("canonical_chat_evidence", 1),
        ("compact_activity_receipts", 1),
        ("conversation_admission", 1),
        ("direct_chat_journal", 2),
        ("execution_continuity", 1),
        ("ordinary_archive_records", 2),
        ("project_lifecycle", 1),
        ("request_claim_archive", 1),
    ];
    if c.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? != 9 {
        return Err(Error::IntegrityFailed);
    }
    let mut q =
        c.prepare("SELECT format,version FROM storage_format_versions ORDER BY format LIMIT 9")?;
    let mut rows = q.query([])?;
    for (name, version) in EXPECTED {
        budget.add(512)?;
        let row = rows.next()?.ok_or(Error::IntegrityFailed)?;
        if text(row, 0, 256)? != name || row.get::<_, i64>(1)? != version {
            return Err(Error::IntegrityFailed);
        }
    }
    if rows.next()?.is_some() {
        return Err(Error::IntegrityFailed);
    }
    for name in [
        "ordinary_archive_catalog",
        "ordinary_archive_turns",
        "ordinary_archive_active",
        "request_claim_nodes",
        "data_inventory_references",
    ] {
        budget.add(512)?;
        if c.query_row(&format!("SELECT EXISTS(SELECT 1 FROM {name})"), [], |r| {
            r.get::<_, bool>(0)
        })? {
            return Err(Error::IntegrityFailed);
        }
    }
    Ok(())
}
fn dormant(c: &Connection, budget: &mut Budget) -> Result<()> {
    formats(c, budget)?;
    if c.query_row("SELECT EXISTS(SELECT 1 FROM request_claim_roots)", [], |r| r.get::<_,bool>(0))?
        || c.query_row("SELECT count(*) FROM request_claim_head", [], |r| r.get::<_,u64>(0))? != 1
        || c.query_row("SELECT revision!=0 OR commit_digest IS NOT NULL FROM request_claim_head WHERE singleton=1", [], |r| r.get::<_,bool>(0))?
    { return Err(Error::IntegrityFailed); }
    Ok(())
}
#[cfg(unix)]
pub(crate) fn from_creation(
    store: &Store,
    dispatch: &DispatchGuard<'_>,
    blobs: &BlobStore,
    anchor: &str,
) -> Result<FreshArchiveBootstrap> {
    store.validate_dispatch_guard(dispatch)?;
    let mut budget = Budget::new();
    blobs.validate_fresh_archive_location(store, dispatch)?;
    let mut files = blobs.open_inventory(&store.key)?;
    if files.next(&store.key, &mut |n| budget.add(n))?.is_some() {
        return Err(Error::RequestClaimArchiveUnavailable);
    }
    let c = store.lock()?;
    dormant(&c, &mut budget)?;
    if execution_receipts::fresh_creation_anchor(&c, &store.key)? != anchor {
        return Err(Error::IntegrityFailed);
    }
    let creation_digest = fresh_archive::authenticate(&c, &store.key, &[], &mut |n| budget.add(n))?;
    files.binding()?;
    budget.add(0)?;
    store.validate_dispatch_guard(dispatch)?;
    Ok(FreshArchiveBootstrap {
        instance: store.archive_instance,
        anchor: anchor.to_owned(),
        creation_digest,
        original: Uuid::new_v4(),
        epoch: Uuid::new_v4(),
        validation: Uuid::new_v4(),
        accounting: Uuid::new_v4(),
        activation: Uuid::new_v4(),
        files,
    })
}
#[cfg(unix)]
impl Store {
    /// Uses the same current creation's derivative after the exact enrollment.
    /// This performs reads only; unqualified binaries may retain/drop the owner
    /// without freezing their currently supported legacy writer.
    pub fn prepare_fresh_archive_bootstrap(
        &self,
        dispatch: &DispatchGuard<'_>,
        base: &CurrentReleaseBase<'_, '_>,
        original: FreshArchiveBootstrap,
    ) -> Result<PendingFreshArchiveBootstrap> {
        base.revalidate_with_dispatch(self, dispatch)
            .map_err(|_| Error::IntegrityFailed)?;
        if original.instance != self.archive_instance {
            return Err(Error::IntegrityFailed);
        }
        let mut budget = Budget::new();
        let c = self.lock()?;
        dormant(&c, &mut budget)?;
        charge_cohort(&c, &mut budget)?;
        let (cohort_request, anchor) =
            crate::release_cohort::archive_bootstrap_original(&c, &self.key)?;
        if anchor != original.anchor {
            return Err(Error::IntegrityFailed);
        }
        let closed_source_digest = fresh_archive::authenticate(
            &c,
            &self.key,
            &[(COHORT_KEY, COHORT_COMMAND)],
            &mut |n| budget.add(n),
        )?;
        let mut descriptor = Descriptor {
            format: 1,
            creation_instance: original.instance,
            anchor_digest: anchor,
            creation_digest: original.creation_digest,
            cohort_request,
            original: original.original,
            epoch: original.epoch,
            validation_original: original.validation,
            accounting_original: original.accounting,
            activation_original: original.activation,
            directory_binding: original.files.binding()?,
            closed_source_digest,
            seal: String::new(),
        };
        let freeze = descriptor.freeze()?;
        descriptor.seal = hex::encode(descriptor.mac(&self.key, &freeze)?.finalize().into_bytes());
        descriptor.authenticate(&self.key, &freeze)?;
        budget.add(0)?;
        drop(c);
        base.revalidate_with_dispatch(self, dispatch)
            .map_err(|_| Error::IntegrityFailed)?;
        Ok(PendingFreshArchiveBootstrap {
            instance: self.archive_instance,
            descriptor,
            freeze,
            files: original.files,
            attempted: false,
        })
    }
    /// Metadata-only original intent. A caller must retain actual startup locks
    /// and withhold consumer publication until the eventual atomic activation.
    /// A failed call may inspect this original; it cannot submit a new attempt.
    pub fn persist_fresh_archive_bootstrap(
        &self,
        dispatch: &DispatchGuard<'_>,
        base: &CurrentReleaseBase<'_, '_>,
        pending: &mut PendingFreshArchiveBootstrap,
    ) -> Result<ArchiveMigrationFreeze> {
        self.persist_fresh_archive_bootstrap_observed(dispatch, base, pending, |_| Ok(()))
    }
    fn persist_fresh_archive_bootstrap_observed(
        &self,
        dispatch: &DispatchGuard<'_>,
        base: &CurrentReleaseBase<'_, '_>,
        pending: &mut PendingFreshArchiveBootstrap,
        mut observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<ArchiveMigrationFreeze> {
        if pending.attempted {
            return Err(Error::InvalidInput);
        }
        pending.attempted = true;
        base.revalidate_with_dispatch(self, dispatch)
            .map_err(|_| Error::IntegrityFailed)?;
        if pending.instance != self.archive_instance {
            return Err(Error::IntegrityFailed);
        }
        let mut budget = Budget::new();
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        observer(observation::CommitBoundary::TransactionOpened)?;
        dormant(&tx, &mut budget)?;
        charge_cohort(&tx, &mut budget)?;
        verify_cohort(&tx, &self.key, &pending.descriptor)?;
        let closed = fresh_archive::authenticate(
            &tx,
            &self.key,
            &[(COHORT_KEY, COHORT_COMMAND)],
            &mut |n| budget.add(n),
        )?;
        if closed != pending.descriptor.closed_source_digest
            || pending.files.binding()? != pending.descriptor.directory_binding
        {
            return Err(Error::IntegrityFailed);
        }
        let genesis = request_claims::prepare_historical_genesis(
            &tx,
            &self.key,
            pending.descriptor.epoch,
            pending.descriptor.original,
        )?;
        let recipe = recipe(&self.key, &pending.descriptor, &pending.freeze)?;
        let prepared = recipe.prepared()?;
        let receipt = prepared.apply(&tx, &self.key, &mut observer)?;
        if receipt.duplicate {
            return Err(Error::IntegrityFailed);
        }
        genesis.publish(&tx, &receipt)?;
        pending.files.binding()?;
        budget.add(0)?;
        observer(observation::CommitBoundary::BeforeCommit)?;
        tx.commit()?;
        observer(observation::CommitBoundary::Committed)?;
        drop(c);
        base.revalidate_with_dispatch(self, dispatch)
            .map_err(|_| Error::IntegrityFailed)?;
        Ok(pending.freeze.clone())
    }
    /// No descriptor means unavailable. A saved descriptor is authenticated
    /// against its exact closed original recipe and current native base, never
    /// reconstructed from a missing mutable projection or a historical anchor.
    pub fn inspect_fresh_archive_bootstrap(
        &self,
        dispatch: &DispatchGuard<'_>,
        base: &CurrentReleaseBase<'_, '_>,
        blobs: &BlobStore,
    ) -> Result<Option<FreshArchiveBootstrapRecovery>> {
        base.revalidate_with_dispatch(self, dispatch)
            .map_err(|_| Error::IntegrityFailed)?;
        let mut budget = Budget::new();
        blobs.validate_fresh_archive_location(self, dispatch)?;
        let mut files = blobs.open_inventory(&self.key)?;
        if files.next(&self.key, &mut |n| budget.add(n))?.is_some() {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        let c = self.lock()?;
        charge_freeze(&c, &mut budget)?;
        let Some(proof) = inventory::authenticated_latest_projection_in(&c, STATE_KEY)? else {
            if read(&c, &self.key)?.is_some() {
                return Err(Error::IntegrityFailed);
            }
            return Ok(None);
        };
        let record: FrozenRecord = serde_json::from_value(proof.projection)?;
        let Some(descriptor) = record.fresh_bootstrap else {
            return Ok(None);
        };
        let metadata_complete =
            verify_original(&c, &self.key, &descriptor, &record.freeze, &mut budget)?;
        if files.binding()? != descriptor.directory_binding {
            return Err(Error::IntegrityFailed);
        }
        budget.add(0)?;
        drop(c);
        base.revalidate_with_dispatch(self, dispatch)
            .map_err(|_| Error::IntegrityFailed)?;
        Ok(Some(FreshArchiveBootstrapRecovery {
            instance: self.archive_instance,
            descriptor,
            freeze: record.freeze,
            files,
            metadata_complete,
            attempted: false,
        }))
    }
}
fn charge_cohort(c: &Connection, budget: &mut Budget) -> Result<()> {
    execution_receipts::charge_inventoried_fixed(c, COHORT_KEY, COHORT_COMMAND, &mut |n| {
        budget.add(n)
    })
}
fn charge_freeze(c: &Connection, budget: &mut Budget) -> Result<()> {
    budget.add(512)?;
    let bytes: Option<usize> = c
        .query_row(
            "SELECT length(CAST(value_json AS BLOB)) FROM projections WHERE projection_key=?1",
            [STATE_KEY],
            |r| r.get(0),
        )
        .optional()?;
    if bytes.is_some_and(|n| n > 16384) {
        return Err(Error::InvalidInput);
    }
    budget.add(bytes.unwrap_or(0))?;
    let command: Option<String> = c.query_row("SELECT command_id FROM commands INDEXED BY commands_projection_revision WHERE projection_key=?1 ORDER BY CAST(json_extract(result_json,'$.revision') AS INTEGER) DESC LIMIT 1", [STATE_KEY], |r| text(r, 0, 256)).optional()?;
    if let Some(command) = command {
        execution_receipts::charge_inventoried_fixed(c, STATE_KEY, &command, &mut |n| {
            budget.add(n)
        })?;
    }
    budget.add(0)
}
fn verify_cohort(c: &Connection, key: &[u8; 32], descriptor: &Descriptor) -> Result<()> {
    let (request, anchor) = crate::release_cohort::archive_bootstrap_original(c, key)?;
    if request != descriptor.cohort_request || anchor != descriptor.anchor_digest {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
struct Recipe {
    command: String,
    value: Value,
    events: [NewEvent; 1],
    inventory: CommitInventory,
}
impl Recipe {
    fn prepared(&self) -> Result<commit_engine::PreparedCommit<'_>> {
        let guards = [
            ProjectionGuard {
                key: SourceNamespace::Journal.key().into(),
                expected_revision: 0,
            },
            ProjectionGuard {
                key: SourceNamespace::OutboxStages.key().into(),
                expected_revision: 0,
            },
        ];
        commit_engine::PreparedCommit::new(
            STATE_KEY,
            0,
            &self.command,
            &self.value,
            &self.events,
            &[],
            &guards,
            Some(&self.inventory),
            4096,
        )
    }
}
fn recipe(
    key: &[u8; 32],
    descriptor: &Descriptor,
    freeze: &ArchiveMigrationFreeze,
) -> Result<Recipe> {
    descriptor.authenticate(key, freeze)?;
    let value = serde_json::to_value(FrozenRecord {
        format: INDEXED_RECORD_FORMAT,
        freeze: freeze.clone(),
        mac: hex::encode(mac(key, freeze)?.finalize().into_bytes()),
        fresh_bootstrap: Some(descriptor.clone()),
    })?;
    let events = [request_claims::historical_genesis_event(
        key,
        descriptor.epoch,
        descriptor.original,
    )?];
    let owner = application();
    let inventory = CommitInventory {
        primary: owner.clone(),
        command: owner.clone(),
        companions: Default::default(),
        events: vec![owner],
    };
    Ok(Recipe {
        command: descriptor.original.to_string(),
        value,
        events,
        inventory,
    })
}

fn verify_original(
    c: &Connection,
    key: &[u8; 32],
    descriptor: &Descriptor,
    freeze: &ArchiveMigrationFreeze,
    budget: &mut Budget,
) -> Result<bool> {
    descriptor.authenticate(key, freeze)?;
    formats(c, budget)?;
    charge_cohort(c, budget)?;
    verify_cohort(c, key, descriptor)?;
    charge_freeze(c, budget)?;
    budget.add(8 * 4096)?;
    if read(c, key)?.as_ref() != Some(freeze) {
        return Err(Error::IntegrityFailed);
    }
    let (epoch, revision, root_command) =
        request_claims::historical_root_state(c, key)?.ok_or(Error::IntegrityFailed)?;
    let complete = match (revision, root_command.as_str()) {
        (1, command) if command == descriptor.original.to_string() => false,
        (3, command) if command == descriptor.accounting_original.to_string() => true,
        _ => return Err(Error::IntegrityFailed),
    };
    if epoch != descriptor.epoch
        || c.query_row(
            "SELECT count(*) FROM (SELECT revision FROM request_claim_roots LIMIT 4)",
            [],
            |r| r.get::<_, u64>(0),
        )? != revision
    {
        return Err(Error::IntegrityFailed);
    }
    let recipe = recipe(key, descriptor, freeze)?;
    execution_receipts::authenticate_duplicate(c, key, &recipe.prepared()?)?;
    let original = descriptor.original.to_string();
    let validation = descriptor.validation_original.to_string();
    let validation_identity = format!("archive-body-identity:{validation}");
    let accounting = descriptor.accounting_original.to_string();
    let accounting_identity = format!("archive-body-identity:{accounting}");
    let mut expected = vec![(COHORT_KEY, COHORT_COMMAND), (STATE_KEY, &original)];
    if complete {
        expected.extend([
            (bodies::KEY, validation.as_str()),
            (identities::KEY, validation_identity.as_str()),
            (bodies::KEY, accounting.as_str()),
            (identities::KEY, accounting_identity.as_str()),
        ]);
        // The exact originals below are consumed repeatedly by the normal
        // body/identity readers. Precharge every bounded reader invocation.
        for _ in 0..4 {
            for &(name, command) in &expected[2..] {
                // Validation is an earlier original once accounting is published.
                // Charge that immutable command; exact recipes below still
                // authenticate both controls and the current root/head.
                execution_receipts::original_companion::charge_original(
                    c,
                    name,
                    command,
                    &mut |n| budget.add(n),
                )?;
            }
        }
        bodies::verify_fresh_empty(
            c,
            key,
            freeze,
            descriptor.validation_original,
            descriptor.accounting_original,
        )?;
    }
    fresh_archive::authenticate(c, key, &expected, &mut |n| budget.add(n)).inspect_err(
        |_error| {
            #[cfg(test)]
            eprintln!(
                "fresh metadata closed originals and survivors (complete={complete}): {_error:?}"
            );
        },
    )?;
    budget.add(0)?;
    Ok(complete)
}
#[cfg(unix)]
impl Store {
    /// Recover exactly the two metadata controls allocated before the original
    /// freeze. Both controls, roots and identity checkpoints commit atomically.
    /// This returns no activation/session and cannot allocate fresh requests.
    pub fn complete_fresh_archive_metadata(
        &self,
        dispatch: &DispatchGuard<'_>,
        base: &CurrentReleaseBase<'_, '_>,
        recovery: &mut FreshArchiveBootstrapRecovery,
    ) -> Result<()> {
        self.complete_fresh_archive_metadata_observed(dispatch, base, recovery, |_| Ok(()))
    }
    fn complete_fresh_archive_metadata_observed(
        &self,
        dispatch: &DispatchGuard<'_>,
        base: &CurrentReleaseBase<'_, '_>,
        recovery: &mut FreshArchiveBootstrapRecovery,
        mut observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<()> {
        if recovery.attempted {
            return Err(Error::InvalidInput);
        }
        recovery.attempted = true;
        base.revalidate_with_dispatch(self, dispatch)
            .map_err(|_| Error::IntegrityFailed)?;
        if recovery.instance != self.archive_instance {
            return Err(Error::IntegrityFailed);
        }
        let mut budget = Budget::new();
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        observer(observation::CommitBoundary::TransactionOpened)?;
        let complete = verify_original(
            &tx,
            &self.key,
            &recovery.descriptor,
            &recovery.freeze,
            &mut budget,
        )?;
        if recovery.files.binding()? != recovery.descriptor.directory_binding {
            return Err(Error::IntegrityFailed);
        }
        if !complete {
            bodies::publish_fresh_empty(
                &tx,
                &self.key,
                &recovery.freeze,
                recovery.descriptor.validation_original,
                recovery.descriptor.accounting_original,
                &mut observer,
            )?;
            if !verify_original(
                &tx,
                &self.key,
                &recovery.descriptor,
                &recovery.freeze,
                &mut budget,
            )? {
                return Err(Error::IntegrityFailed);
            }
        }
        recovery.files.binding()?;
        budget.add(0)?;
        observer(observation::CommitBoundary::BeforeCommit)?;
        tx.commit()?;
        observer(observation::CommitBoundary::Committed)?;
        recovery.metadata_complete = true;
        drop(c);
        base.revalidate_with_dispatch(self, dispatch)
            .map_err(|_| Error::IntegrityFailed)
    }
}

#[cfg(all(test, unix))]
#[path = "ordinary_archive_fresh_bootstrap_tests.rs"]
mod tests;
