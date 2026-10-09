//! Authenticated request-bound domain origins. The opaque first-create scope
//! has no production issuer until complete format4 origin accounting is ready.
//! No activation writer, request claim, native effect or writer owner is added.
use super::*;

const ORIGIN_FORMAT: u32 = 1;
fn is_false(value: &bool) -> bool {
    !value
}

/// The caller supplies native parameters; actual original native association and
/// DTO validation remain the coordinator's obligation. IDs are always derived.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArchiveRequestDomain {
    SourceSettlement,
    ParallelProposal { native_request_id: String },
}
pub(super) type DomainOriginLocator = ArchiveRequestDomain;
impl ArchiveRequestDomain {
    fn source(&self, original: &RequestIdentity) -> Result<(ArchiveDomainKind, Uuid, String)> {
        original.validate()?;
        match self {
            Self::SourceSettlement => Ok((
                ArchiveDomainKind::SourceSettlement,
                original.turn_id,
                original.turn_id.to_string(),
            )),
            Self::ParallelProposal { native_request_id } => {
                let full = format!("{}:{native_request_id}", original.turn_id);
                let id = legacy_proposal_domain_id(original.project_id, &full)?;
                Ok((ArchiveDomainKind::ParallelProposal, id, full))
            }
        }
    }
}

/// Raw opaque keys and complete legacy locators remain project-owned content.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DomainOriginSource {
    format: u32,
    identity: RequestIdentity,
    kind: ArchiveDomainKind,
    domain_id: Uuid,
    original_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    legacy_source: Option<ArchiveLegacyDomainSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    backfill: Option<DomainBackfillBaseline>,
}
impl DomainOriginSource {
    fn current_legacy_source(&self) -> &Option<ArchiveLegacyDomainSource> {
        self.backfill
            .as_ref()
            .map_or(&self.legacy_source, |baseline| &baseline.legacy_source)
    }
}

/// The exact already-existing historical child at backfill. Private source
/// ownership permits later redaction; protected origin retains only its digest.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DomainBackfillBaseline {
    command_id: String,
    parent_is_request: bool,
    revision: u64,
    publication_id: Uuid,
    publication_digest: String,
    domain_digest: String,
    legacy_source: Option<ArchiveLegacyDomainSource>,
}
/// Protected, metadata-only occupancy. No body, BlobRef, native suffix or raw
/// legacy source is retained here. It is not an execution or writer capability.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct DomainOriginRecord {
    format: u32,
    epoch: Uuid,
    identity: RequestIdentity,
    kind: ArchiveDomainKind,
    domain_id: Uuid,
    first_publication: Uuid,
    #[serde(default, skip_serializing_if = "is_false")]
    first_parent_is_request: bool,
    first_domain_command: String,
    publication_digest: String,
    first_domain_digest: String,
    source_digest: String,
}
impl DomainOriginRecord {
    fn validate(&self) -> Result<()> {
        self.identity.validate()?;
        if self.format != ORIGIN_FORMAT
            || self.epoch.is_nil()
            || self.domain_id.is_nil()
            || self.first_publication.is_nil()
            || (self.first_parent_is_request && self.first_publication != self.identity.request_id)
            || !matches!(
                self.kind,
                ArchiveDomainKind::SourceSettlement | ArchiveDomainKind::ParallelProposal
            )
            || (self.kind == ArchiveDomainKind::SourceSettlement
                && self.domain_id != self.identity.turn_id)
            || !hash(&self.publication_digest)
            || !hash(&self.first_domain_digest)
            || !hash(&self.source_digest)
        {
            return Err(Error::IntegrityFailed);
        }
        let suffix = self
            .first_domain_command
            .strip_prefix(&format!("ordinary-record:{}:", self.first_publication))
            .ok_or(Error::IntegrityFailed)?;
        let ordinal = suffix
            .parse::<usize>()
            .map_err(|_| Error::IntegrityFailed)?;
        if ordinal >= MAX_PUBLICATION_RECORDS || ordinal.to_string() != suffix {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
    fn key(&self) -> String {
        origin_key(self.identity.project_id, self.kind, self.domain_id)
    }
    fn source_key(&self) -> String {
        source_key(self.identity.project_id, self.kind, self.domain_id)
    }
    fn domain_key(&self) -> String {
        domain_key(self.identity.project_id, self.kind, self.domain_id)
    }
}
fn origin_key(project: Uuid, kind: ArchiveDomainKind, id: Uuid) -> String {
    format!("{NAMESPACE}domain-origin.{}.{project}.{id}", kind.key())
}
fn source_key(project: Uuid, kind: ArchiveDomainKind, id: Uuid) -> String {
    format!("{NAMESPACE}domain-source.{}.{project}.{id}", kind.key())
}
fn domain_key(project: Uuid, kind: ArchiveDomainKind, id: Uuid) -> String {
    format!("{NAMESPACE}{}.{project}.{id}", kind.key())
}
fn digest<T: Serialize>(domain: &str, value: &T) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(
        &canonical_value(&serde_json::json!([domain, value])),
    )?)))
}
fn source_digest(value: &DomainOriginSource) -> Result<String> {
    digest("CodeSwitchOS/ordinary-archive/domain-source/v1", value)
}
fn domain_digest(value: &Value) -> Result<String> {
    digest(
        "CodeSwitchOS/ordinary-archive/domain-first-record/v1",
        value,
    )
}

/// Fixed original authentication happens even when every mutable head is gone.
/// A retained command inventory/commit is never converted into absence.
fn fixed_original(
    c: &Connection,
    name: &str,
    owner: &InventoryOwnership,
) -> Result<Option<AuthenticatedCommandProjection>> {
    let original = inventory::authenticated_command_projection_in(c, name, name)?;
    if let Some(proof) = &original {
        if proof.ownership != *owner
            || proof.result.revision != 1
            || proof.result.first_sequence.is_some()
            || proof.result.last_sequence.is_some()
            || !inventory::metadata_only_attribution_in(c, InventoryRecordKind::Command, name)?
        {
            return Err(Error::IntegrityFailed);
        }
    }
    Ok(original)
}
fn fixed_current(
    c: &Connection,
    name: &str,
    owner: &InventoryOwnership,
) -> Result<Option<AuthenticatedCommandProjection>> {
    let original = fixed_original(c, name, owner)?;
    let current = inventory::authenticated_latest_projection_in(c, name)?;
    match (&original, current) {
        (None, None) => Ok(None),
        (Some(first), Some(latest))
            if latest.command_id == name
                && latest.result == first.result
                && latest.projection == first.projection
                && latest.ownership == *owner
                && inventory::metadata_only_attribution_in(
                    c,
                    InventoryRecordKind::Projection,
                    name,
                )? =>
        {
            Ok(original)
        }
        _ => Err(Error::IntegrityFailed),
    }
}

fn validate_parent(
    c: &Connection,
    key: &[u8; 32],
    origin: &DomainOriginRecord,
    legacy: bool,
) -> Result<()> {
    let digest = if origin.first_parent_is_request {
        let original = metadata_in(
            c,
            key,
            origin.identity.project_id,
            origin.identity.request_id,
        )?
        .ok_or(Error::IntegrityFailed)?;
        if legacy
            || original.identity != origin.identity
            || !matches!(original.provenance, RequestProvenance::Live)
        {
            return Err(Error::IntegrityFailed);
        }
        original.publication_digest.ok_or(Error::IntegrityFailed)?
    } else if legacy {
        let (proof, request, digest) = migration::bodies::original_binding(
            c,
            key,
            origin.first_publication,
            origin.identity.project_id,
        )?
        .ok_or(Error::IntegrityFailed)?;
        if proof.ownership
            != (InventoryOwnership {
                application: true,
                projects: vec![],
            })
            || request.is_some_and(|id| id != origin.identity.request_id)
        {
            return Err(Error::IntegrityFailed);
        }
        digest
    } else {
        let name = publication_key(origin.first_publication);
        let proof = inventory::authenticated_command_projection_in(c, &name, &name)?
            .ok_or(Error::IntegrityFailed)?;
        let update: UpdateRecord = serde_json::from_value(proof.projection)?;
        if proof.ownership != protected(origin.identity.project_id).ownership
            || update.format != INDEXED_RECORD_FORMAT
            || update.native_settlement.is_some()
            || update.publication_id != origin.first_publication
            || update.project_id != origin.identity.project_id
            || update.originating_request_id != origin.identity.request_id
        {
            return Err(Error::IntegrityFailed);
        }
        update.binding_digest
    };
    if digest != origin.publication_digest {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}

/// This is only raw accounting classification. Vacant is not permission to
/// write: the future format4 origin-coverage/activation fence is also mandatory.
pub(super) enum DomainOriginRead {
    Vacant,
    Present {
        origin: Box<DomainOriginRecord>,
        source: Value,
    },
    RecoveryRequired {
        origin: Option<Box<DomainOriginRecord>>,
    },
}
pub(super) fn read_in(
    c: &Connection,
    key: &[u8; 32],
    identity: &RequestIdentity,
    locator: &DomainOriginLocator,
) -> Result<DomainOriginRead> {
    let (kind, id, full) = locator.source(identity)?;
    if metadata_in(c, key, identity.project_id, identity.request_id)?
        .is_none_or(|v| v.identity != *identity)
    {
        return Err(Error::IntegrityFailed);
    }
    let origin_name = origin_key(identity.project_id, kind, id);
    let source_name = source_key(identity.project_id, kind, id);
    let project_owner = InventoryOwnership::project(identity.project_id.to_string());
    let origin = fixed_current(c, &origin_name, &protected(identity.project_id).ownership)?;
    let source = fixed_current(c, &source_name, &project_owner)?;
    let Some(proof) = origin else {
        if source.is_some() {
            return Err(Error::IntegrityFailed);
        }
        return Ok(
            if bound_head_in(
                c,
                key,
                &domain_key(identity.project_id, kind, id),
                &project_owner,
            )?
            .is_some()
            {
                DomainOriginRead::RecoveryRequired { origin: None }
            } else {
                DomainOriginRead::Vacant
            },
        );
    };
    let origin: DomainOriginRecord = serde_json::from_value(proof.projection)?;
    origin.validate()?;
    if origin.identity != *identity || origin.kind != kind || origin.domain_id != id {
        return Err(Error::IdempotencyConflict);
    }
    let Some(source) = source else {
        return Ok(DomainOriginRead::RecoveryRequired {
            origin: Some(Box::new(origin)),
        });
    };
    let source: DomainOriginSource = serde_json::from_value(source.projection)?;
    if source.format != ORIGIN_FORMAT
        || source.identity != *identity
        || source.kind != kind
        || source.domain_id != id
        || source.original_key != full
        || source_digest(&source)? != origin.source_digest
    {
        return Err(Error::IntegrityFailed);
    }
    let Some(head) = bound_head_in(c, key, &origin.domain_key(), &project_owner)? else {
        return Ok(DomainOriginRead::RecoveryRequired {
            origin: Some(Box::new(origin)),
        });
    };
    let domain: ArchiveDomainRecord = serde_json::from_value(head.projection)?;
    domain.validate()?;
    if domain.project_id != identity.project_id
        || domain.kind != kind
        || domain.id != id
        || source.current_legacy_source() != &domain.legacy_source
    {
        return Err(Error::IntegrityFailed);
    }
    validate_parent(c, key, &origin, source.legacy_source.is_some())?;
    let baseline_command = if let Some(baseline) = &source.backfill {
        validate_backfill_baseline(c, key, &origin, baseline)?;
        Some(baseline.command_id.as_str())
    } else {
        None
    };
    // Later native updates must still belong to this exact original request.
    if head.command_id != origin.first_domain_command
        && baseline_command != Some(head.command_id.as_str())
    {
        let publication = head
            .command_id
            .split(':')
            .nth(1)
            .and_then(|v| Uuid::parse_str(v).ok())
            .ok_or(Error::IntegrityFailed)?;
        let name = publication_key(publication);
        let proof = inventory::authenticated_command_projection_in(c, &name, &name)?
            .ok_or(Error::IntegrityFailed)?;
        let update: UpdateRecord = serde_json::from_value(proof.projection)?;
        if update.originating_request_id != identity.request_id
            || update.project_id != identity.project_id
            || update.native_settlement.is_some()
        {
            return Err(Error::IntegrityFailed);
        }
    }
    let first = inventory::authenticated_command_projection_in(
        c,
        &origin.domain_key(),
        &origin.first_domain_command,
    )?
    .ok_or(Error::IntegrityFailed)?;
    if first.result.revision != 1
        || first.ownership != project_owner
        || domain_digest(&first.projection)? != origin.first_domain_digest
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(DomainOriginRead::Present {
        origin: Box::new(origin),
        source: serde_json::to_value(source)?,
    })
}

fn validate_backfill_baseline(
    c: &Connection,
    key: &[u8; 32],
    origin: &DomainOriginRecord,
    baseline: &DomainBackfillBaseline,
) -> Result<()> {
    if baseline.revision == 0
        || baseline.revision > i64::MAX as u64
        || baseline.publication_id.is_nil()
        || !hash(&baseline.publication_digest)
        || !hash(&baseline.domain_digest)
    {
        return Err(Error::IntegrityFailed);
    }
    let mut current_origin = origin.clone();
    current_origin.first_publication = baseline.publication_id;
    current_origin.first_parent_is_request = baseline.parent_is_request;
    current_origin.first_domain_command = baseline.command_id.clone();
    current_origin.publication_digest = baseline.publication_digest.clone();
    current_origin.first_domain_digest = baseline.domain_digest.clone();
    current_origin.validate()?;
    validate_parent(c, key, &current_origin, baseline.legacy_source.is_some())?;
    let proof = inventory::authenticated_command_projection_in(
        c,
        &origin.domain_key(),
        &baseline.command_id,
    )?
    .ok_or(Error::IntegrityFailed)?;
    let record: ArchiveDomainRecord = serde_json::from_value(proof.projection.clone())?;
    record.validate()?;
    if proof.result.revision != baseline.revision
        || proof.ownership != InventoryOwnership::project(origin.identity.project_id.to_string())
        || record.key() != origin.domain_key()
        || record.legacy_source != baseline.legacy_source
        || domain_digest(&proof.projection)? != baseline.domain_digest
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}

struct OwnedOriginWrite {
    key: String,
    value: Value,
    inventory: CommitInventory,
}
impl OwnedOriginWrite {
    fn prepared(&self) -> Result<commit_engine::PreparedCommit<'_>> {
        commit_engine::PreparedCommit::new(
            &self.key,
            0,
            &self.key,
            &self.value,
            &[],
            &[],
            &[],
            Some(&self.inventory),
            0,
        )
    }
}
pub(super) struct PreparedDomainOrigin {
    origin: DomainOriginRecord,
    source: DomainOriginSource,
    writes: [OwnedOriginWrite; 2],
    lifecycle: ProjectionGuard,
}
impl PreparedDomainOrigin {
    /// No borrowed temporary inputs escape. The final publisher includes this
    /// aggregate in the same 8MiB budget as parent, children and referenced bodies.
    pub(super) fn commit_bytes(&self) -> Result<usize> {
        self.writes.iter().try_fold(0usize, |sum, write| {
            sum.checked_add(write.prepared()?.commit_bytes)
                .ok_or(Error::InvalidInput)
        })
    }
    /// Exact lost-ACK receipt only; private source/body deletion cannot make the
    /// original unused or cause a replacement domain/claim to be published.
    pub(super) fn recover_original(&self, c: &Connection) -> Result<Option<CommitResult>> {
        let name = self.origin.key();
        let proof = fixed_original(
            c,
            &name,
            &protected(self.origin.identity.project_id).ownership,
        )?;
        let Some(proof) = proof else {
            if inventory::authenticated_latest_projection_in(c, &name)?.is_some() {
                return Err(Error::IntegrityFailed);
            }
            return Ok(None);
        };
        let original: DomainOriginRecord = serde_json::from_value(proof.projection)?;
        original.validate()?;
        if original != self.origin {
            return Err(Error::IdempotencyConflict);
        }
        Ok(Some(CommitResult {
            duplicate: true,
            ..proof.result
        }))
    }
    /// The caller has just published the first domain child in this transaction.
    /// No transaction creation/commit or external/native action exists here.
    pub(super) fn apply_in(
        &self,
        tx: &rusqlite::Transaction<'_>,
        key: &[u8; 32],
        observer: &mut impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<CommitResult> {
        if let Some(receipt) = self.recover_original(tx)? {
            return Ok(receipt);
        }
        let original = metadata_in(
            tx,
            key,
            self.origin.identity.project_id,
            self.origin.identity.request_id,
        )?
        .ok_or(Error::IntegrityFailed)?;
        if original.identity != self.origin.identity {
            return Err(Error::IntegrityFailed);
        }
        request_claims::active_lifecycle(tx, &self.lifecycle)?;
        let epoch = if self.source.legacy_source.is_some() {
            request_claims::historical_root_epoch(tx, key)?.ok_or(Error::IntegrityFailed)?
        } else {
            activation(tx)?.epoch
        };
        if epoch != self.origin.epoch {
            return Err(Error::IntegrityFailed);
        }
        if fixed_current(
            tx,
            &self.origin.source_key(),
            &InventoryOwnership::project(self.origin.identity.project_id.to_string()),
        )?
        .is_some()
        {
            return Err(Error::IntegrityFailed);
        }
        let head = bound_head_in(
            tx,
            key,
            &self.origin.domain_key(),
            &InventoryOwnership::project(self.origin.identity.project_id.to_string()),
        )?
        .ok_or(Error::IntegrityFailed)?;
        if head.result.revision != 1
            || head.command_id != self.origin.first_domain_command
            || domain_digest(&head.projection)? != self.origin.first_domain_digest
        {
            return Err(Error::IntegrityFailed);
        }
        validate_parent(tx, key, &self.origin, self.source.legacy_source.is_some())?;
        let domain: ArchiveDomainRecord = serde_json::from_value(head.projection)?;
        if domain.legacy_source != self.source.legacy_source {
            return Err(Error::IntegrityFailed);
        }
        let mut receipt = None;
        for write in &self.writes {
            let result = write.prepared()?.apply(tx, key, observer)?;
            if result.duplicate {
                return Err(Error::IntegrityFailed);
            }
            receipt = Some(result);
        }
        receipt.ok_or(Error::IntegrityFailed)
    }
}

/// Native first publication only. Backfill must provide the actual sealed source
/// item below; a serialized legacy locator can never stand in for its proof.
pub(super) fn prepare_native(
    c: &Connection,
    key: &[u8; 32],
    original: &ProtectedRequestRecord,
    locator: &DomainOriginLocator,
    batch: &Batch,
) -> Result<PreparedDomainOrigin> {
    if !matches!(original.provenance, RequestProvenance::Live)
        || original.publication_digest.is_none()
    {
        return Err(Error::IntegrityFailed);
    }
    prepare(c, key, original, locator, batch, None)
}
/// This validates frozen source association, not native writer ownership. The
/// eventual backfill publisher must also require its trusted native parent-run
/// validator; source-local proposal hints alone remain activation blockers.
#[cfg(test)]
pub(super) fn prepare_legacy(
    c: &Connection,
    key: &[u8; 32],
    original: &ProtectedRequestRecord,
    locator: &DomainOriginLocator,
    batch: &Batch,
    item: &ArchiveMigrationItem,
) -> Result<PreparedDomainOrigin> {
    migration::items::validate_in(c, key, item)?;
    let RequestProvenance::FrozenJournal {
        manifest_digest, ..
    } = &original.provenance
    else {
        return Err(Error::IntegrityFailed);
    };
    if manifest_digest != item.manifest_digest() {
        return Err(Error::IntegrityFailed);
    }
    prepare(c, key, original, locator, batch, Some(item))
}
fn prepare(
    c: &Connection,
    key: &[u8; 32],
    original: &ProtectedRequestRecord,
    locator: &DomainOriginLocator,
    batch: &Batch,
    legacy: Option<&ArchiveMigrationItem>,
) -> Result<PreparedDomainOrigin> {
    original.validate()?;
    if metadata_in(
        c,
        key,
        original.identity.project_id,
        original.identity.request_id,
    )?
    .as_ref()
        != Some(original)
    {
        return Err(Error::IntegrityFailed);
    }
    let identity = &original.identity;
    let (kind, id, full) = locator.source(identity)?;
    let name = domain_key(identity.project_id, kind, id);
    if batch.binding.project_id != identity.project_id
        || batch.binding.records.len() != 1
        || batch
            .binding
            .originating_request_id
            .is_some_and(|id| id != identity.request_id)
        || (legacy.is_none() && batch.binding.originating_request_id != Some(identity.request_id))
    {
        return Err(Error::InvalidInput);
    }
    let first = &batch.binding.records[0];
    let domain: ArchiveDomainRecord = serde_json::from_value(first.projection.clone())?;
    domain.validate()?;
    if first.key != name
        || first.expected_revision != 0
        || domain.kind != kind
        || domain.project_id != identity.project_id
        || domain.id != id
        || first.attribution != content(identity.project_id, &domain.body)
        || first.command_id != format!("ordinary-record:{}:0", batch.binding.publication_id)
    {
        return Err(Error::InvalidInput);
    }
    let epoch = if let Some(item) = legacy {
        let ArchiveMigrationItemKind::Domain {
            kind: observed_kind,
            project_id: Some(project),
            record_id: Some(record),
            parent_turn_id: Some(parent),
        } = item.kind()
        else {
            return Err(Error::IntegrityFailed);
        };
        let ArchiveMigrationItemLocator::Domain {
            domain: locator_kind,
            map_key,
        } = item.locator()
        else {
            return Err(Error::IntegrityFailed);
        };
        let body = item.canonical_body().ok_or(Error::IntegrityFailed)?;
        let expected = ArchiveLegacyDomainSource {
            manifest_digest: item.manifest_digest().into(),
            source: item.source().clone(),
            item_ordinal: item.ordinal(),
            original_key: map_key.clone(),
        };
        if *observed_kind != kind
            || *locator_kind != kind
            || *project != identity.project_id
            || *record != id
            || *parent != identity.turn_id
            || map_key != &full
            || domain.body.hash != hex::encode(Sha256::digest(body))
            || domain.body.size != body.len() as u64
            || domain.legacy_source.as_ref() != Some(&expected)
        {
            return Err(Error::IntegrityFailed);
        }
        request_claims::historical_root_epoch(c, key)?.ok_or(Error::IntegrityFailed)?
    } else {
        if domain.legacy_source.is_some() {
            return Err(Error::IntegrityFailed);
        }
        activation(c)?.epoch
    };
    if !matches!(
        read_in(c, key, identity, locator)?,
        DomainOriginRead::Vacant
    ) {
        return Err(Error::IntegrityFailed);
    }
    let source = DomainOriginSource {
        format: ORIGIN_FORMAT,
        identity: identity.clone(),
        kind,
        domain_id: id,
        original_key: full,
        legacy_source: domain.legacy_source.clone(),
        backfill: None,
    };
    let origin = DomainOriginRecord {
        format: ORIGIN_FORMAT,
        epoch,
        identity: identity.clone(),
        kind,
        domain_id: id,
        first_publication: batch.binding.publication_id,
        first_parent_is_request: false,
        first_domain_command: first.command_id.clone(),
        publication_digest: batch.digest()?,
        first_domain_digest: domain_digest(&first.projection)?,
        source_digest: source_digest(&source)?,
    };
    origin.validate()?;
    let write = |name: String, value: Value, attribution: InventoryAttribution| OwnedOriginWrite {
        key: name,
        value,
        inventory: CommitInventory {
            primary: attribution.clone(),
            command: attribution,
            companions: BTreeMap::new(),
            events: vec![],
        },
    };
    let writes = [
        write(
            origin.source_key(),
            serde_json::to_value(&source)?,
            InventoryAttribution::project(identity.project_id.to_string()),
        ),
        write(
            origin.key(),
            serde_json::to_value(&origin)?,
            protected(identity.project_id),
        ),
    ];
    if writes
        .iter()
        .any(|w| serde_json::to_vec(&w.value).map_or(true, |b| b.len() > METADATA_BYTES))
    {
        return Err(Error::InvalidInput);
    }
    let life_key = format!("project.lifecycle.v1.{}", identity.project_id);
    let lifecycle = ProjectionGuard {
        expected_revision: inventory::authenticated_latest_projection_in(c, &life_key)?
            .map_or(0, |v| v.result.revision),
        key: life_key,
    };
    request_claims::active_lifecycle(c, &lifecycle)?;
    Ok(PreparedDomainOrigin {
        origin,
        source,
        writes,
        lifecycle,
    })
}

fn format_four(c: &Connection) -> Result<bool> {
    let format: i64 = c.query_row(
        "SELECT version FROM storage_format_versions WHERE format='direct_chat_journal'",
        [],
        |r| r.get(0),
    )?;
    Ok(format == 4)
}

/// New request publication cannot smuggle an unanchored domain into format4.
/// First-domain authority belongs to its separate opaque origin scope.
pub(super) fn validate_fresh_format_in(
    c: &Connection,
    changes: &[ArchiveRecordChange],
) -> Result<()> {
    if format_four(c)?
        && changes
            .iter()
            .any(|change| matches!(change, ArchiveRecordChange::Domain { .. }))
    {
        return Err(Error::RequestClaimArchiveUnavailable);
    }
    Ok(())
}

/// Receipt-first recovery happens before this new-write check. Old format2/3
/// behavior is unchanged; format4 cannot use a generic missing-domain create.
pub(super) fn validate_update_format_in(
    c: &Connection,
    key: &[u8; 32],
    original: &ProtectedRequestRecord,
    changes: &[ArchiveRecordChange],
) -> Result<()> {
    if !format_four(c)? {
        return validate_live_domain_sources(changes);
    }
    for change in changes {
        let ArchiveRecordChange::Domain {
            expected_revision,
            record,
        } = change
        else {
            continue;
        };
        if *expected_revision == 0 || record.project_id != original.identity.project_id {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        let owner = InventoryOwnership::project(record.project_id.to_string());
        let proof = fixed_current(
            c,
            &source_key(record.project_id, record.kind, record.id),
            &owner,
        )?
        .ok_or(Error::RequestClaimArchiveUnavailable)?;
        let source: DomainOriginSource = serde_json::from_value(proof.projection)?;
        let target = match record.kind {
            ArchiveDomainKind::SourceSettlement => ArchiveRequestDomain::SourceSettlement,
            ArchiveDomainKind::ParallelProposal => {
                let prefix = format!("{}:", original.identity.turn_id);
                ArchiveRequestDomain::ParallelProposal {
                    native_request_id: source
                        .original_key
                        .strip_prefix(&prefix)
                        .ok_or(Error::IntegrityFailed)?
                        .to_owned(),
                }
            }
            _ => return Err(Error::RequestClaimArchiveUnavailable),
        };
        match read_in(c, key, &original.identity, &target)? {
            DomainOriginRead::Present { origin, source } => {
                let source: DomainOriginSource = serde_json::from_value(source)?;
                if origin.domain_id != record.id
                    || origin.kind != record.kind
                    || origin.epoch != activation(c)?.epoch
                    || source.current_legacy_source() != &record.legacy_source
                {
                    return Err(Error::IntegrityFailed);
                }
            }
            DomainOriginRead::RecoveryRequired { origin } => {
                if let Some(origin) = origin {
                    origin.validate()?;
                }
                return Err(Error::RequestClaimArchiveUnavailable);
            }
            DomainOriginRead::Vacant => return Err(Error::RequestClaimArchiveUnavailable),
        }
    }
    Ok(())
}

#[path = "ordinary_archive_domain_accounting.rs"]
mod accounting;
pub use accounting::{
    ArchiveDomainAccountingBlocker, ArchiveDomainAccountingRecord, ArchiveDomainAccountingVersion,
    ArchiveDomainOriginCensus,
};

#[path = "ordinary_archive_domain_publication.rs"]
mod publication;
pub use publication::{ArchiveDomainCreateIntent, ArchiveDomainOriginScope};

#[cfg(test)]
#[path = "ordinary_archive_domain_origins_tests.rs"]
mod tests;

#[path = "ordinary_archive_domain_backfill.rs"]
mod backfill;
pub use backfill::{
    ArchiveDomainBackfillPhase, ArchiveDomainBackfillProgress, ArchiveDomainBackfillRun,
    ArchiveDomainBackfillStep, ArchiveDomainOriginBackfillIntent,
    ArchiveDomainOriginBackfillReceipt,
};

#[path = "ordinary_archive_auxiliary_origins.rs"]
mod auxiliary;
pub use auxiliary::{ArchiveAuxiliaryOriginIntent, ArchiveAuxiliaryOriginReceipt};
